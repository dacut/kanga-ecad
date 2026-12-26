//! Open projects.

use {
    crate::{
        ServerOptions,
        error::ApiError,
        load::{Files, Loaded, compute, load},
    },
    axum::http::StatusCode,
    kanga_kicad_common::Uuid,
    kanga_live::{LiveProject, View},
    kanga_storage::{Storage, check_path, is_project},
    std::{
        collections::{BTreeSet, HashMap},
        sync::{Arc, Mutex, MutexGuard, PoisonError},
    },
    tokio::{
        sync::{Semaphore, watch},
        time::{Instant, sleep},
    },
};

/// The projects that are open. Each has a task that loads it, looks for changes, and closes it.
#[derive(Clone)]
pub(crate) struct Projects(Arc<Shared>);

struct Shared {
    storage: Arc<dyn Storage>,
    options: ServerOptions,

    /// One for each project that can still be loaded at the same time.
    loading: Semaphore,

    open: Mutex<HashMap<String, Listed>>,
}

struct Listed {
    state: watch::Receiver<State>,
    last_joined: Instant,
}

#[derive(Clone)]
enum State {
    Loading,
    Open(Arc<LiveProject>),
    Failed(ApiError),
}

/// An open project, which stays open while this exists.
pub(crate) struct OpenProject {
    state: watch::Receiver<State>,
    latest: Arc<LiveProject>,
}

impl Projects {
    pub(crate) fn new(storage: Arc<dyn Storage>, options: ServerOptions) -> Self {
        let loading = Semaphore::new(options.limits.loading_projects);
        Self(Arc::new(Shared { storage, options, loading, open: Mutex::default() }))
    }

    /// Opens a project, or joins those who have it open.
    pub(crate) async fn open(&self, path: &str) -> Result<OpenProject, ApiError> {
        check_path(path)?;
        if !is_project(path) {
            return Err(ApiError::new(StatusCode::NOT_FOUND, "this is not a project"));
        }

        let mut state = self.join(path)?;
        let closed = |_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "the project was closed");
        let loaded = state.wait_for(|state| !matches!(state, State::Loading)).await;
        let loaded = loaded.map_err(closed)?.clone();
        match loaded {
            State::Open(latest) => Ok(OpenProject { state, latest }),
            State::Failed(error) => Err(error),
            State::Loading => unreachable!("this was waited for"),
        }
    }

    /// Gives the state of a project, after starting its task if there is none.
    fn join(&self, path: &str) -> Result<watch::Receiver<State>, ApiError> {
        let mut open = self.0.open();
        if let Some(listed) = open.get_mut(path) {
            listed.last_joined = Instant::now();
            return Ok(listed.state.clone());
        }
        if open.len() >= self.0.options.limits.open_projects {
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "too many projects are open; try again later",
            ));
        }

        let (sender, receiver) = watch::channel(State::Loading);
        let listed = Listed { state: receiver.clone(), last_joined: Instant::now() };
        open.insert(path.to_owned(), listed);
        let entry = Entry { shared: self.0.clone(), path: path.to_owned(), is_listed: true };
        tokio::spawn(entry.run(sender));
        Ok(receiver)
    }
}

impl Shared {
    fn open(&self) -> MutexGuard<'_, HashMap<String, Listed>> {
        // Nothing can panic halfway through a change.
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The place of a project among those that are open, which it leaves when this is dropped.
struct Entry {
    shared: Arc<Shared>,
    path: String,

    /// Whether it has not left yet. After that, the place can be another's.
    is_listed: bool,
}

impl Drop for Entry {
    fn drop(&mut self) {
        if self.is_listed {
            self.shared.open().remove(&self.path);
        }
    }
}

impl Entry {
    async fn run(mut self, state: watch::Sender<State>) {
        let shared = self.shared.clone();
        let turn = shared.loading.acquire().await;
        let (mut files, loaded) = self.load().await;
        drop(turn);
        let first = loaded
            .and_then(|loaded| Ok((LiveProject::new(new_instance()?, loaded.view), loaded.read)));
        // The files that were read are those of the last revision without an error.
        let (mut live, mut read) = match first {
            Ok((live, read)) => (Arc::new(live), read),
            Err(error) => {
                // Whoever comes after this tries again.
                drop(self);
                state.send_replace(State::Failed(error));
                return;
            }
        };
        state.send_replace(State::Open(live.clone()));

        let options = &shared.options;
        let mut last_used = Instant::now();
        let mut changed = None;
        // Whether to load the project even if the files are the same.
        let mut try_again = false;
        loop {
            sleep(options.poll_interval).await;
            if self.is_used(&state) {
                last_used = Instant::now();
            } else if last_used.elapsed() >= options.idle_time && self.close(&state) {
                return;
            }

            let next = match files.now(&*self.shared.storage).await {
                Ok(now) if now == files && !try_again => {
                    changed = None;
                    continue;
                }
                // Others may still be writing.
                Ok(now) if changed.as_ref() != Some(&now) => {
                    changed = Some(now);
                    continue;
                }
                Ok(_) => {
                    changed = None;
                    // Until it is compared with the last revision, which takes time as well.
                    let _turn = shared.loading.acquire().await;
                    let (now, loaded) = self.load().await;
                    files = now;
                    try_again = loaded.as_ref().is_err_and(ApiError::is_temporary);
                    let view = loaded.and_then(|loaded| check(loaded, &mut read));
                    next_revision(live.clone(), view).await
                }
                Err(error) => {
                    (changed, try_again) = (None, true);
                    live.failed(error.message)
                }
            };
            if let Some(next) = next {
                live = Arc::new(next);
                state.send_replace(State::Open(live.clone()));
            }
        }
    }

    async fn load(&self) -> (Files, Result<Loaded, ApiError>) {
        let Shared { storage, options, .. } = &*self.shared;
        load(&**storage, &self.path, &options.limits).await
    }

    /// Whether anybody has the project open. One receiver is that in the list.
    fn is_used(&self, state: &watch::Sender<State>) -> bool {
        state.receiver_count() > 1
    }

    /// Takes the project from the list, unless somebody has opened it lately.
    fn close(&mut self, state: &watch::Sender<State>) -> bool {
        let mut open = self.shared.open();
        // Nobody can join while the list is locked.
        let was_joined = open
            .get(&self.path)
            .is_some_and(|listed| listed.last_joined.elapsed() < self.shared.options.idle_time);
        if was_joined || self.is_used(state) {
            return false;
        }
        open.remove(&self.path);
        self.is_listed = false;
        true
    }
}

/// Refuses a project with a file that could be read before, but no longer can. Otherwise, its
/// sheets would be empty until somebody repairs it. `read` has the files that could be read, and
/// has those of `loaded` afterwards unless that is refused.
fn check(loaded: Loaded, read: &mut BTreeSet<String>) -> Result<View, ApiError> {
    if let Some((_, problem)) = loaded.broken.iter().find(|(file, _)| read.contains(file)) {
        return Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, problem));
    }
    *read = loaded.read;
    Ok(loaded.view)
}

/// The revision after `live`, if there is something new.
async fn next_revision(
    live: Arc<LiveProject>,
    view: Result<View, ApiError>,
) -> Option<LiveProject> {
    let failed = live.clone();
    let result = match view {
        Ok(view) => compute(move || live.updated(view)).await,
        Err(error) => Err(error),
    };
    result.unwrap_or_else(|error| failed.failed(error.message))
}

fn new_instance() -> Result<Uuid, ApiError> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|error| {
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, format!("no random numbers: {error}"))
    })?;
    // What tells random UUIDs from others.
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    Ok(Uuid(bytes))
}

impl OpenProject {
    /// The revision that was the latest when this was opened or last [refreshed](Self::refresh).
    pub(crate) fn latest(&self) -> &Arc<LiveProject> {
        &self.latest
    }

    /// The latest revision that there is.
    pub(crate) fn refresh(&mut self) -> &Arc<LiveProject> {
        if let State::Open(latest) = &*self.state.borrow_and_update() {
            self.latest = latest.clone();
        }
        &self.latest
    }

    /// Waits for a revision after the last one that this was refreshed to. Gives whether there will
    /// be more.
    pub(crate) async fn changed(&mut self) -> bool {
        self.state.changed().await.is_ok()
    }
}
