//! Looking for projects.

use {
    crate::{api::project_entries, error::ApiError},
    axum::{body::Bytes, http::StatusCode},
    kanga_storage::Storage,
    std::sync::Arc,
    tokio::{sync::Mutex, time::Instant},
};

/// Looks for the projects in a storage. This can take long, so it is done once at a time, for all
/// who asked before it started.
#[derive(Clone)]
pub(crate) struct Listing {
    storage: Arc<dyn Storage>,
    last: Arc<Mutex<Option<Found>>>,
}

struct Found {
    /// When looking for them started.
    started: Instant,
    projects: Result<Bytes, ApiError>,
}

impl Listing {
    pub(crate) fn new(storage: Arc<dyn Storage>) -> Self {
        Self { storage, last: Arc::default() }
    }

    /// The [projects](project_entries), as they are now or later.
    pub(crate) async fn projects(&self) -> Result<Bytes, ApiError> {
        let asked = Instant::now();
        let mut last = self.last.clone().lock_owned().await;
        if let Some(found) = &*last
            && found.started > asked
        {
            return found.projects.clone();
        }

        let storage = self.storage.clone();
        // In a task of its own, this goes on if whoever asked gives up. The storage may not be able
        // to stop, and others would then start while it is still at it.
        let search = tokio::spawn(async move {
            let started = Instant::now();
            let projects = storage.projects().await.map(project_entries).map_err(ApiError::from);
            *last = Some(Found { started, projects: projects.clone() });
            projects
        });
        search.await.unwrap_or_else(|_| {
            let message = "the server failed to look for projects";
            Err(ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, message))
        })
    }
}
