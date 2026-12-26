//! Loading projects from a storage.

use {
    crate::{Limits, error::ApiError},
    axum::http::StatusCode,
    kanga_kicad_design::DesignOptions,
    kanga_kicad_project::{FileError, FileErrorKind, LoadOptions, Problem, ProjectLoader},
    kanga_live::View,
    kanga_storage::{Storage, Version, too_large},
    std::collections::{BTreeMap, BTreeSet},
    tokio::task::spawn_blocking,
};

/// The files of a project as they were at some time: the version of each, `None` for one that did
/// not exist, or why it could not be read.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Files(BTreeMap<String, Result<Option<Version>, FileErrorKind>>);

impl Files {
    /// The same files as they are now.
    pub(crate) async fn now(&self, storage: &dyn Storage) -> Result<Self, ApiError> {
        let mut files = BTreeMap::new();
        for path in self.0.keys() {
            files.insert(path.clone(), version(storage, path).await?);
        }
        Ok(Self(files))
    }

    /// Whether these are the same in `others`, which can have more.
    pub(crate) fn are_among(&self, others: &Self) -> bool {
        self.0.iter().all(|(path, file)| others.0.get(path) == Some(file))
    }
}

/// What a file is like now (see [`Files`]). It is an error if that cannot be told.
async fn version(
    storage: &dyn Storage,
    path: &str,
) -> Result<Result<Option<Version>, FileErrorKind>, FileError> {
    match storage.version(path).await {
        Err(error) if error.kind == FileErrorKind::Unavailable => Err(error),
        version => Ok(version.map_err(|error| error.kind)),
    }
}

/// A project that was read and drawn.
pub(crate) struct Loaded {
    pub(crate) view: View,

    /// The schematics that could be read.
    pub(crate) read: BTreeSet<String>,

    /// The schematics that are there but could not be read, and why.
    pub(crate) broken: BTreeMap<String, String>,
}

/// Reads a project and draws it. Gives the files that this depended on, even if it failed.
pub(crate) async fn load(
    storage: &dyn Storage,
    path: &str,
    limits: &Limits,
) -> (Files, Result<Loaded, ApiError>) {
    let mut files = Files::default();
    let loaded = load_files(storage, path, limits, &mut files).await;
    (files, loaded)
}

async fn load_files(
    storage: &dyn Storage,
    path: &str,
    limits: &Limits,
    files: &mut Files,
) -> Result<Loaded, ApiError> {
    // A sheet that is not quite right should not keep the others from being seen.
    let options = LoadOptions::default().lenient(true).limits(limits.design);
    let mut loader = ProjectLoader::new(path, &options);
    let mut bytes_left = limits.project_bytes;

    while !loader.wanted().is_empty() {
        let mut supplies = Vec::new();
        for wanted in loader.wanted().to_vec() {
            if files.0.len() >= limits.project_files {
                let message = format!("the project has more than {} files", limits.project_files);
                return Err(ApiError::new(StatusCode::PAYLOAD_TOO_LARGE, message));
            }

            let mut read = storage.read(&wanted, bytes_left).await;
            if read.is_err() {
                // The version of a file that cannot be read may still be known. It has to be from
                // before the file is read, so that a change after that is noticed.
                files.0.insert(wanted.clone(), version(storage, &wanted).await?);
                read = storage.read(&wanted, bytes_left).await;
            }
            if let Ok(file) = &read {
                let version = file.as_ref().map(|file| file.version.clone());
                files.0.insert(wanted.clone(), Ok(version));
            }
            let contents = match read {
                Ok(file) => file.map(|file| file.contents),
                Err(error) => match error.kind {
                    // This says nothing about the project.
                    FileErrorKind::Unavailable => return Err(error.into()),
                    FileErrorKind::TooLarge => {
                        return Err(too_large(path, limits.project_bytes).into());
                    }
                    _ => {
                        supplies.push((wanted, Err(error)));
                        continue;
                    }
                },
            };
            if contents.is_none() && wanted == path {
                return Err(ApiError::new(StatusCode::NOT_FOUND, "there is no such project"));
            }
            bytes_left -= contents.as_ref().map_or(0, Vec::len);
            supplies.push((wanted, Ok(contents)));
        }
        loader = compute(move || supply(loader, supplies)).await?;
    }

    let design_options = DesignOptions::default().max_bytes(limits.drawing_bytes);
    compute(move || {
        let project = loader.finish()?;
        // There is a problem for each use of a file, but they are the same.
        let mut broken = BTreeMap::new();
        for problem in &project.problems {
            if let Problem::Unreadable { file, .. } | Problem::Invalid { file, .. } = problem
                && !broken.contains_key(file)
            {
                broken.insert(file.clone(), problem.to_string());
            }
        }
        Ok(Loaded {
            view: View::new(&project, &design_options)?,
            read: project.schematics.keys().cloned().collect(),
            broken,
        })
    })
    .await?
}

type Contents = Result<Option<Vec<u8>>, FileError>;

fn supply(mut loader: ProjectLoader, supplies: Vec<(String, Contents)>) -> ProjectLoader {
    for (path, contents) in supplies {
        loader.supply(&path, contents);
    }
    loader
}

/// Runs what takes long, but does not wait for anything, where it does not hold up others.
pub(crate) async fn compute<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ApiError> {
    spawn_blocking(work).await.map_err(|_| {
        ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "the server failed to do this")
    })
}
