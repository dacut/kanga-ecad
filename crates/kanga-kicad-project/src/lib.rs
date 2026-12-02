//! KiCad projects: the project file (`.kicad_pro`) and the hierarchy of schematic sheets.
//!
//! ```
//! use kanga_kicad_project::{LoadOptions, MemoryFiles, Project};
//!
//! let files: MemoryFiles = [
//!     ("demo.kicad_pro", r#"{"meta": {"filename": "demo.kicad_pro", "version": 3}}"#),
//!     (
//!         "demo.kicad_sch",
//!         r#"(kicad_sch (version 20261123) (generator "eeschema")
//!             (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e") (paper "A4") (lib_symbols)
//!             (sheet_instances (path "/" (page "1"))))"#,
//!     ),
//! ]
//! .into_iter()
//! .collect();
//!
//! let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
//! assert!(project.problems.is_empty());
//! assert_eq!(project.hierarchy.len(), 1);
//! assert_eq!(project.hierarchy[0].page, "1");
//! ```
//!
//! Loading follows KiCad's `SCH_IO_KICAD_SEXPR::loadHierarchy`: subsheet file names are
//! relative to the sheet that contains them, a file used by several sheets is loaded once, and
//! a sheet that would contain itself is reported and not followed. The repairs KiCad makes when
//! it opens a project are then applied ([`Project::repair`]). [`Project::normalize`] applies the
//! parts of KiCad's save that need the whole hierarchy; loading, normalizing, and writing a
//! project gives what opening and saving it in KiCad would.

mod files;
mod hierarchy;
mod normalize;
mod project_file;
mod repair;

use {
    kanga_kicad_common::Uuid,
    kanga_kicad_schematic::{InstancePath, Item, Schematic, Sheet},
    kanga_kicad_sexpr::{EncodeError, ReadError},
    std::{collections::BTreeMap, error::Error, fmt},
};

pub use {
    files::{DirectoryFiles, FileError, FileSource, FileStore, MemoryFiles},
    hierarchy::{SheetPath, compare_page_numbers, strip_virtual_root},
    project_file::{ProjectFile, TopLevelSheet},
};

/// How to load a project.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct LoadOptions {
    /// Read schematics with [`Schematic::parse_lenient`], keeping items that cannot be read
    /// instead of reporting the whole sheet as invalid.
    pub lenient: bool,
}

impl LoadOptions {
    /// Returns these options with lenient reading set.
    pub const fn lenient(mut self, lenient: bool) -> Self {
        self.lenient = lenient;
        self
    }
}

/// A problem found while loading, which did not stop the rest of the project from loading.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Problem {
    /// A file does not exist. `referenced_by` is the schematic whose sheet names it, if any.
    MissingFile {
        /// The missing file.
        file: String,

        /// The schematic that refers to it.
        referenced_by: Option<String>,
    },

    /// A sheet refers to a file that is one of its own ancestors, which KiCad refuses to load.
    Recursion {
        /// The file.
        file: String,

        /// The schematic whose sheet refers to it.
        referenced_by: String,
    },

    /// A file could not be read.
    Unreadable {
        /// The file.
        file: String,

        /// Why.
        error: FileError,
    },

    /// A schematic could not be parsed.
    Invalid {
        /// The file.
        file: String,

        /// Why.
        error: ReadError,
    },
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingFile { file, referenced_by: Some(by) } => {
                write!(f, "{file} (used by {by}) does not exist")
            }
            Self::MissingFile { file, referenced_by: None } => write!(f, "{file} does not exist"),
            Self::Recursion { file, referenced_by } => {
                write!(f, "{file} (used by {referenced_by}) is already one of its ancestors")
            }
            Self::Unreadable { file, error } => write!(f, "{file}: {error}"),
            Self::Invalid { file, error } => write!(f, "{file}: {error}"),
        }
    }
}

/// An error that prevents a project from loading at all.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum LoadError {
    /// The project file could not be read.
    Unreadable(FileError),

    /// The project file is not valid JSON.
    InvalidProjectFile(kanga_kicad_json::ParseError),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(e) => write!(f, "cannot read the project file: {e}"),
            Self::InvalidProjectFile(e) => write!(f, "invalid project file: {e}"),
        }
    }
}

impl Error for LoadError {}

/// An error saving a project.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum SaveError {
    /// A schematic could not be formatted.
    Encode {
        /// The schematic.
        file: String,

        /// Why.
        error: EncodeError,
    },

    /// A file could not be written.
    Write(FileError),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Encode { file, error } => write!(f, "cannot format {file}: {error}"),
            Self::Write(e) => write!(f, "cannot write: {e}"),
        }
    }
}

impl Error for SaveError {}

/// A KiCad project: its project file and its schematics, with the sheet hierarchy they form.
#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    /// The project's name: the project file's name without `.kicad_pro`.
    pub name: String,

    /// The project file's path, as given to [`load`](Self::load).
    pub file_path: String,

    /// The project file. If the project has none, this is empty.
    pub file: ProjectFile,

    /// The root schematics, in order, by path relative to the file source.
    pub top_level: Vec<String>,

    /// The schematics, by path relative to the file source.
    pub schematics: BTreeMap<String, Schematic>,

    /// Every use of every sheet, in KiCad's page order.
    pub hierarchy: Vec<SheetPath>,

    /// What went wrong while loading.
    pub problems: Vec<Problem>,
}

impl Project {
    /// Loads the project whose project file is at `project_path` in `files`, and the hierarchy
    /// of schematics it describes.
    ///
    /// The root schematics are those listed in the project file's `top_level_sheets`, or else
    /// `<name>.kicad_sch` beside the project file. A missing project file is reported as a
    /// [`Problem`] and treated as empty. KiCad's repairs on opening a project are applied (see
    /// [`repair`](Self::repair)).
    pub fn load(
        files: &dyn FileSource,
        project_path: &str,
        options: &LoadOptions,
    ) -> Result<Self, LoadError> {
        let project_path = files::normalize(project_path);
        let file_name = project_path.rsplit('/').next().unwrap_or(&project_path);
        // The extension is matched ignoring case, as packages and directories accept it.
        let name = file_name
            .len()
            .checked_sub(".kicad_pro".len())
            .filter(|&at| {
                file_name.is_char_boundary(at) && file_name[at..].eq_ignore_ascii_case(".kicad_pro")
            })
            .map_or(file_name, |at| &file_name[..at])
            .to_owned();
        let directory = files::parent(&project_path).to_owned();

        let mut project = Self {
            name,
            file_path: project_path.clone(),
            file: ProjectFile::default(),
            top_level: Vec::new(),
            schematics: BTreeMap::new(),
            hierarchy: Vec::new(),
            problems: Vec::new(),
        };

        match files.read(&project_path).map_err(LoadError::Unreadable)? {
            Some(text) => {
                project.file = ProjectFile::parse(&text).map_err(LoadError::InvalidProjectFile)?
            }
            None => project
                .problems
                .push(Problem::MissingFile { file: project_path, referenced_by: None }),
        }

        project.migrate_top_level_sheets(files);

        let top_level: Vec<String> = project
            .file
            .top_level_sheets()
            .iter()
            .map(|sheet| files::resolve(&directory, &sheet.filename))
            .collect();

        let variables = project.file.text_variables();
        let mut loader = Loader { files, options, variables: &variables, project: &mut project };

        for file in &top_level {
            loader.load(file, None, &mut Vec::new());
        }

        project.top_level = top_level;
        project.repair();
        Ok(project)
    }

    /// As KiCad's `PROJECT_FILE::LoadFromFile`: a project file without `top_level_sheets` gets
    /// the default entry for `<name>.kicad_sch`, and an entry whose file does not exist is
    /// pointed at `<name>.kicad_sch` if that does.
    fn migrate_top_level_sheets(&mut self, files: &dyn FileSource) {
        let directory = files::parent(&self.file_path).to_owned();
        let default_file = format!("{}.kicad_sch", self.name);
        // Only a file that is not there counts as missing; one that cannot be read is left for
        // loading to report.
        let read = |file: &str| files.read(&files::resolve(&directory, file));
        let missing = |file: &str| matches!(read(file), Ok(None));
        let exists = |file: &str| matches!(read(file), Ok(Some(_)));
        let mut sheets = self.file.top_level_sheets();

        if sheets.is_empty() {
            let sheet =
                TopLevelSheet { uuid: Uuid::NIL, name: self.name.clone(), filename: default_file };
            self.file.set_top_level_sheets(&[sheet]);
            return;
        }

        let mut changed = false;

        for sheet in &mut sheets {
            if sheet.filename != default_file && missing(&sheet.filename) && exists(&default_file) {
                sheet.filename = default_file.clone();
                sheet.name = self.name.clone();
                changed = true;
            }
        }

        if changed {
            self.file.set_top_level_sheets(&sheets);
        }
    }

    /// The top-level sheets that loaded: each root schematic's file (relative to the file
    /// source), UUID, and name.
    ///
    /// The UUID is the one recorded in the project file's `top_level_sheets`, or, where that is
    /// nil, the schematic's own.
    pub fn top_level_sheets(&self) -> Vec<TopLevelSheet> {
        let recorded = self.file.top_level_sheets();
        (0..self.top_level.len()).filter_map(|i| self.top_level_sheet(i, &recorded)).collect()
    }

    /// The `i`th entry of [`top_level`](Self::top_level) as in
    /// [`top_level_sheets`](Self::top_level_sheets), if its schematic loaded. `recorded` is the
    /// project file's `top_level_sheets`.
    fn top_level_sheet(&self, i: usize, recorded: &[TopLevelSheet]) -> Option<TopLevelSheet> {
        let file = self.top_level.get(i)?;
        let schematic = self.schematics.get(file)?;
        let entry = recorded.get(i);
        let uuid = entry.map(|e| e.uuid).filter(|uuid| !uuid.is_nil()).unwrap_or(schematic.uuid);
        let name = entry.map_or_else(|| self.name.clone(), |e| e.name.clone());
        Some(TopLevelSheet { uuid, name, filename: file.clone() })
    }

    /// The UUIDs of the top-level sheets, which instance paths of this project start with.
    pub fn top_level_uuids(&self) -> Vec<Uuid> {
        self.top_level_sheets().into_iter().map(|sheet| sheet.uuid).collect()
    }

    /// The first use of `file` in page order (KiCad's "ordinal" path), whose instance data
    /// KiCad writes as the sheet's own (such as each symbol's `Reference`).
    pub fn ordinal_path(&self, file: &str) -> Option<&SheetPath> {
        self.hierarchy.iter().find(|path| path.file == file)
    }

    /// Rebuilds [`hierarchy`](Self::hierarchy) from the schematics, as KiCad's
    /// `BuildSheetListSortedByPageNumbers` does. Call this after adding, removing, or
    /// renumbering sheets.
    ///
    /// A sheet whose file is missing is still a use of a sheet (with nothing inside it), as in
    /// KiCad; one whose file is one of its own ancestors is left out.
    pub fn rebuild_hierarchy(&mut self) {
        // KiCad keeps the top-level sheets on a virtual root and visits them as it does any
        // sheets: all are at the origin, so in UUID order.
        let mut roots = self.top_level_sheets();
        roots.sort_by_key(|root| root.uuid);

        let variables = self.file.text_variables();
        let mut hierarchy = Vec::new();

        for root in roots {
            let Some(schematic) = self.schematics.get(&root.filename) else { continue };

            // The root's page is in its own `sheet_instances`, under the empty path.
            let page = schematic
                .sheet_instances
                .iter()
                .flatten()
                .find(|instance| instance.path.is_empty())
                .map(|instance| instance.page.clone())
                .unwrap_or_default();

            let path = SheetPath {
                path: InstancePath(vec![root.uuid]),
                file: root.filename.clone(),
                name: root.name,
                page,
                virtual_page: hierarchy.len() + 1,
            };
            self.collect_paths(path, &variables, &mut hierarchy, &mut vec![root.filename]);
        }

        hierarchy.sort_by(hierarchy::compare_sheet_paths);
        self.hierarchy = hierarchy;
    }

    /// Adds `path` and, depth first, the sheets inside it (KiCad's `BuildSheetList`).
    fn collect_paths(
        &self,
        path: SheetPath,
        variables: &BTreeMap<String, String>,
        out: &mut Vec<SheetPath>,
        ancestors: &mut Vec<String>,
    ) {
        let file = path.file.clone();
        let parent = path.path.clone();
        out.push(path);

        let Some(schematic) = self.schematics.get(&file) else { return };

        for sheet in sorted_sheets(schematic) {
            let Some(child_file) = sheet.file_name() else { continue };
            let child_file = files::resolve(
                files::parent(&file),
                &files::expand_variables(child_file, variables),
            );

            if ancestors.contains(&child_file) {
                continue;
            }

            let mut child_path = parent.clone();
            child_path.0.push(sheet.uuid);

            let page = sheet
                .instances
                .iter()
                .flat_map(|project| &project.paths)
                .find(|instance| hierarchy::strip_virtual_root(&instance.path) == parent)
                .map(|instance| instance.page.clone())
                .unwrap_or_default();

            let child = SheetPath {
                path: child_path,
                file: child_file.clone(),
                name: sheet.name().unwrap_or_default().to_owned(),
                page,
                virtual_page: out.len() + 1,
            };

            ancestors.push(child_file);
            self.collect_paths(child, variables, out, ancestors);
            ancestors.pop();
        }
    }

    /// Whether `path` belongs to this project: it starts at one of the top-level sheets
    /// (KiCad's `IsInstancePathInProject`). A leading nil UUID, standing for KiCad's virtual
    /// root, is ignored.
    pub fn is_path_in_project(&self, path: &InstancePath) -> bool {
        let path = hierarchy::strip_virtual_root(path);
        path.0.first().is_some_and(|first| self.top_level_uuids().contains(first))
    }

    /// Whether `path` is a use of a sheet in the hierarchy. A leading nil UUID is ignored.
    pub fn is_path_in_hierarchy(&self, path: &InstancePath) -> bool {
        let path = hierarchy::strip_virtual_root(path);
        self.hierarchy.iter().any(|sheet| sheet.path == path)
    }

    /// The project file and every schematic, formatted as KiCad writes them, by path.
    ///
    /// Call [`normalize`](Self::normalize) first to apply KiCad's project-wide save rules.
    pub fn to_kicad_files(&self) -> Result<Vec<(String, String)>, EncodeError> {
        self.formatted_files().map_err(|(_, error)| error)
    }

    /// Writes the project file and every schematic to `store`, as KiCad writes them. Nothing is
    /// written unless every file can be formatted.
    ///
    /// Call [`normalize`](Self::normalize) first to apply KiCad's project-wide save rules.
    pub fn save(&self, store: &mut dyn FileStore) -> Result<(), SaveError> {
        let files =
            self.formatted_files().map_err(|(file, error)| SaveError::Encode { file, error })?;

        for (path, contents) in &files {
            store.write(path, contents).map_err(SaveError::Write)?;
        }

        Ok(())
    }

    fn formatted_files(&self) -> Result<Vec<(String, String)>, (String, EncodeError)> {
        let mut out = vec![(self.file_path.clone(), self.file.to_kicad_string())];

        for (path, schematic) in &self.schematics {
            let text = schematic.to_kicad_string().map_err(|error| (path.clone(), error))?;
            out.push((path.clone(), text));
        }

        Ok(out)
    }
}

/// A schematic's sheets in the order KiCad visits them (`SCH_SCREEN::GetSheets`): by X, then Y,
/// then UUID.
fn sorted_sheets(schematic: &Schematic) -> Vec<&Sheet> {
    let mut sheets: Vec<&Sheet> = schematic
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Sheet(sheet) => Some(sheet),
            _ => None,
        })
        .collect();

    sheets.sort_by(|a, b| {
        a.position
            .x
            .cmp(&b.position.x)
            .then(a.position.y.cmp(&b.position.y))
            .then(a.uuid.cmp(&b.uuid))
    });
    sheets
}

/// Loads schematics, following sheets.
struct Loader<'a> {
    files: &'a dyn FileSource,
    options: &'a LoadOptions,
    variables: &'a BTreeMap<String, String>,
    project: &'a mut Project,
}

impl Loader<'_> {
    fn load(&mut self, file: &str, referenced_by: Option<&str>, ancestors: &mut Vec<String>) {
        if !self.project.schematics.contains_key(file) {
            let text = match self.files.read(file) {
                Ok(Some(text)) => text,
                Ok(None) => {
                    let problem = Problem::MissingFile {
                        file: file.to_owned(),
                        referenced_by: referenced_by.map(str::to_owned),
                    };
                    self.project.problems.push(problem);
                    return;
                }
                Err(error) => {
                    self.project
                        .problems
                        .push(Problem::Unreadable { file: file.to_owned(), error });
                    return;
                }
            };

            let parsed = if self.options.lenient {
                Schematic::parse_lenient(&text)
            } else {
                Schematic::parse(&text)
            };

            match parsed {
                Ok(schematic) => {
                    self.project.schematics.insert(file.to_owned(), schematic);
                }
                Err(error) => {
                    self.project.problems.push(Problem::Invalid { file: file.to_owned(), error });
                    return;
                }
            }
        } else if !ancestors.is_empty() {
            // Already loaded through another sheet; its subsheets have been followed.
            return;
        }

        let Some(schematic) = self.project.schematics.get(file) else { return };
        let children: Vec<String> = schematic
            .sheets()
            .filter_map(Sheet::file_name)
            .map(|child| {
                files::resolve(files::parent(file), &files::expand_variables(child, self.variables))
            })
            .collect();

        ancestors.push(file.to_owned());

        for child in children {
            if ancestors.contains(&child) {
                self.project
                    .problems
                    .push(Problem::Recursion { file: child, referenced_by: file.to_owned() });
            } else {
                self.load(&child, Some(file), ancestors);
            }
        }

        ancestors.pop();
    }
}

#[cfg(test)]
mod tests;
