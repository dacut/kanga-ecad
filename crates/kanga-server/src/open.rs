//! Open projects.

use {
    crate::{
        ServerOptions,
        api::project_info,
        error::ApiError,
        load::{Files, Loaded, compute, load},
    },
    axum::{body::Bytes, http::StatusCode},
    kanga_kicad_common::Uuid,
    kanga_live::LiveProject,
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
    Open(Arc<Revision>),
    Failed(ApiError),
}

/// A revision of an open project.
pub(crate) struct Revision {
    pub(crate) live: LiveProject,

    /// The [`ProjectInfo`](kanga_protocol::ProjectInfo) as JSON, which is the same for all who ask.
    pub(crate) info: Bytes,
}

impl Revision {
    /// Fails if there is more to say about the project than `max_bytes`.
    fn new(live: LiveProject, max_bytes: usize) -> Result<Self, ApiError> {
        Ok(Self { info: project_info(&live, max_bytes)?, live })
    }
}

/// An open project, which stays open while this exists.
pub(crate) struct OpenProject(watch::Receiver<State>);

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
        if let State::Failed(error) = &*loaded.map_err(closed)? {
            return Err(error.clone());
        }
        Ok(OpenProject(state))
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
        let first = match loaded {
            Ok(loaded) => first_revision(loaded, shared.options.limits.info_bytes).await,
            Err(error) => Err(error),
        };
        // That takes time and memory as well.
        drop(turn);
        // The files that were read are those of the last revision without an error.
        let (mut latest, mut read) = match first {
            Ok((latest, read)) => (Arc::new(latest), read),
            Err(error) => {
                // Whoever comes after this tries again.
                drop(self);
                state.send_replace(State::Failed(error));
                return;
            }
        };
        state.send_replace(State::Open(latest.clone()));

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
                Ok(now) => {
                    // Until it is compared with the last revision, which takes time as well.
                    let _turn = shared.loading.acquire().await;
                    // That can take long, and somebody may be writing again by now. If the files
                    // cannot be looked at, loading them says why.
                    if let Ok(later) = files.now(&*self.shared.storage).await
                        && later != now
                    {
                        changed = Some(later);
                        continue;
                    }
                    let loaded;
                    (files, loaded) = self.load().await;
                    try_again = loaded.as_ref().is_err_and(ApiError::is_temporary);
                    // The project can have files now that it did not have before, which others may
                    // still be writing. This is loaded again once all are as they were read.
                    if !try_again && !files.are_among(&now) {
                        (changed, try_again) = (Some(files.clone()), true);
                        continue;
                    }
                    changed = None;
                    let next = match loaded {
                        Ok(loaded) => {
                            let max_info = options.limits.info_bytes;
                            next_revision(latest.clone(), loaded, &read, max_info).await
                        }
                        Err(error) => Err(error),
                    };
                    match next {
                        Ok((next, now_read)) => {
                            read = now_read;
                            next
                        }
                        Err(error) => failed_revision(latest.clone(), error).await,
                    }
                }
                Err(error) => {
                    // This can be so for all projects at once, and each makes a new description.
                    let _turn = shared.loading.acquire().await;
                    (changed, try_again) = (None, true);
                    failed_revision(latest.clone(), error).await
                }
            };
            if let Some(next) = next {
                latest = Arc::new(next);
                state.send_replace(State::Open(latest.clone()));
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

/// The first revision of a project, and the schematics that could be read.
async fn first_revision(
    loaded: Loaded,
    max_info: usize,
) -> Result<(Revision, BTreeSet<String>), ApiError> {
    let instance = new_instance()?;
    let revision =
        compute(move || Revision::new(LiveProject::new(instance, loaded.view), max_info));
    Ok((revision.await??, loaded.read))
}

/// The revision after `latest`, if there is something new, and the schematics that could be read.
///
/// Refuses a project with a file that could be read before, as `read` says, but no longer can.
/// Otherwise, its sheets would be empty until somebody repairs it. As long as projects are refused,
/// viewers see what is in `latest`, so `read` has to stay as it is.
async fn next_revision(
    latest: Arc<Revision>,
    loaded: Loaded,
    read: &BTreeSet<String>,
    max_info: usize,
) -> Result<(Option<Revision>, BTreeSet<String>), ApiError> {
    if let Some((_, problem)) = loaded.broken.iter().find(|(file, _)| read.contains(*file)) {
        return Err(ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, problem));
    }
    let next = move || {
        let next = latest.live.updated(loaded.view);
        next.map(|next| Revision::new(next, max_info)).transpose()
    };
    Ok((compute(next).await??, loaded.read))
}

/// The revision after `latest` that says why the project could not be loaded again, unless that
/// says so already.
async fn failed_revision(latest: Arc<Revision>, error: ApiError) -> Option<Revision> {
    // This is only longer than that of the last revision by the error, which is short.
    let next = move || Revision::new(latest.live.failed(error.message)?, usize::MAX).ok();
    compute(next).await.ok().flatten()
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
    /// The latest revision that there is. It takes memory for as long as it is kept, so nobody
    /// should while waiting for something.
    pub(crate) fn latest(&mut self) -> Arc<Revision> {
        match &*self.0.borrow_and_update() {
            State::Open(latest) => latest.clone(),
            State::Loading | State::Failed(_) => unreachable!("a project that was open stays so"),
        }
    }

    /// Waits for a revision after the last one that this gave. Gives whether there will be more.
    pub(crate) async fn changed(&mut self) -> bool {
        self.0.changed().await.is_ok()
    }
}
