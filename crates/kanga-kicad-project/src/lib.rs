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
mod loader;
mod normalize;
mod project_file;
mod repair;

use {
    kanga_kicad_common::{Budget, OverBudget, Uuid},
    kanga_kicad_schematic::{InstancePath, Item, Schematic, Sheet},
    kanga_kicad_sexpr::{EncodeError, ReadError},
    std::{collections::BTreeMap, error::Error, fmt},
};

pub use {
    files::{DirectoryFiles, FileError, FileErrorKind, FileSource, FileStore, MemoryFiles},
    hierarchy::{SheetPath, compare_page_numbers, strip_virtual_root},
    loader::ProjectLoader,
    project_file::{ProjectFile, TopLevelSheet},
};

/// How to load a project.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct LoadOptions {
    /// Read schematics with [`Schematic::parse_lenient`], keeping items that cannot be read
    /// instead of reporting the whole sheet as invalid.
    pub lenient: bool,

    /// How large the design can be, or `None` for no limit. Use this for projects from strangers.
    pub limits: Option<DesignLimits>,
}

/// How large a design can be. A few small files can make a huge design: if each has two sheets that
/// use the next, there are twice as many sheets on every level.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DesignLimits {
    /// The most bytes that the schematics can have in all, counting each as often as it is used,
    /// and each use as at least [`MIN_USE_BYTES`](Self::MIN_USE_BYTES) plus the lengths of the
    /// file's path and of that of the schematic with the sheet. Text variables that make a path
    /// longer than 32 KiB, which no system allows, are too much as well.
    ///
    /// What [`Project::repair`] copies to the uses of sheets has to fit in what is left.
    pub bytes: u64,

    /// The most sheets, counting each as often as it is used. Finding what belongs to one takes
    /// longer the more there are.
    pub sheets: usize,

    /// How deep sheets can be in others. A top-level sheet has a depth of 1.
    ///
    /// This also keeps loading from running out of stack, which would end the program. Up to 300 is
    /// safe on threads with 2 MiB of stack, which is what Rust gives them.
    pub depth: usize,

    /// The most memory that the project can take, in bytes, roughly. This includes what it takes to
    /// read its files, whose text can be hundreds of times smaller, and to repair it. KiCad's own
    /// demos count as 20 to 40 times the size of their files.
    pub memory: u64,
}

impl DesignLimits {
    /// What a use of a schematic counts as at least, even if its file is missing.
    pub const MIN_USE_BYTES: u64 = 1_000;
}

impl LoadOptions {
    /// Returns these options with lenient reading set.
    pub const fn lenient(mut self, lenient: bool) -> Self {
        self.lenient = lenient;
        self
    }

    /// Returns these options with limits on the size of the design.
    pub const fn limits(mut self, limits: DesignLimits) -> Self {
        self.limits = Some(limits);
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
            // The error names the file.
            Self::Unreadable { error, .. } => error.fmt(f),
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

    /// A [`ProjectLoader`] was finished without these files it wanted.
    Incomplete(Vec<String>),

    /// The design is larger than its [limits](LoadOptions::limits) allow.
    TooLarge(DesignLimits),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreadable(e) => write!(f, "cannot read the project file: {e}"),
            Self::InvalidProjectFile(e) => write!(f, "invalid project file: {e}"),
            Self::Incomplete(files) => write!(f, "files not supplied: {}", files.join(", ")),
            Self::TooLarge(DesignLimits { bytes, sheets, depth, memory }) => write!(
                f,
                "the design has more than {bytes} bytes or {sheets} sheets, counting each use, or \
                 more than {depth} levels of sheets, or takes more than {memory} bytes of memory"
            ),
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
    ///
    /// Each file is read once. To read files some other way (without blocking, or several at a
    /// time), use [`ProjectLoader`].
    pub fn load(
        files: &dyn FileSource,
        project_path: &str,
        options: &LoadOptions,
    ) -> Result<Self, LoadError> {
        let mut loader = ProjectLoader::new(project_path, options);

        // One at a time, since each can be the last that is wanted.
        while let Some(path) = loader.wanted().first().cloned() {
            loader.supply(&path, files.read(&path));
        }

        loader.finish()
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
        // This cannot be exceeded.
        let _ = self.rebuild_hierarchy_within(&Budget::unlimited());
    }

    /// Does what [`rebuild_hierarchy`](Self::rebuild_hierarchy) does, but stops if there is not
    /// enough `memory`.
    fn rebuild_hierarchy_within(&mut self, memory: &Budget) -> Result<(), OverBudget> {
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
            let ancestors = &mut vec![root.filename];
            self.collect_paths(path, &variables, &mut hierarchy, ancestors, memory)?;
        }

        hierarchy.sort_by(hierarchy::compare_sheet_paths);
        self.hierarchy = hierarchy;
        Ok(())
    }

    /// Adds `path` and, depth first, the sheets inside it (KiCad's `BuildSheetList`).
    fn collect_paths(
        &self,
        path: SheetPath,
        variables: &BTreeMap<String, String>,
        out: &mut Vec<SheetPath>,
        ancestors: &mut Vec<String>,
        memory: &Budget,
    ) -> Result<(), OverBudget> {
        memory.spend(path.memory())?;
        let file = path.file.clone();
        let parent = path.path.clone();
        out.push(path);

        let Some(schematic) = self.schematics.get(&file) else { return Ok(()) };

        for sheet in sorted_sheets(schematic) {
            let Some(child_file) = sheet.file_name() else { continue };
            let Some(child_file) = files::expand_variables(child_file, variables, usize::MAX)
            else {
                continue;
            };
            let child_file = files::resolve(files::parent(&file), &child_file);

            if ancestors.contains(&child_file) {
                continue;
            }

            let mut child_path = parent.clone();
            child_path.0.push(sheet.uuid);

            let page = sheet
                .instances
                .iter()
                .flat_map(|project| &project.paths)
                .find(|instance| hierarchy::strip_virtual_root(&instance.path) == parent.0)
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
            self.collect_paths(child, variables, out, ancestors, memory)?;
            ancestors.pop();
        }

        Ok(())
    }

    /// Whether `path` belongs to this project: it starts at one of the top-level sheets
    /// (KiCad's `IsInstancePathInProject`). A leading nil UUID, standing for KiCad's virtual
    /// root, is ignored.
    pub fn is_path_in_project(&self, path: &InstancePath) -> bool {
        let path = hierarchy::strip_virtual_root(path);
        path.first().is_some_and(|first| self.top_level_uuids().contains(first))
    }

    /// Whether `path` is a use of a sheet in the hierarchy. A leading nil UUID is ignored.
    pub fn is_path_in_hierarchy(&self, path: &InstancePath) -> bool {
        let path = hierarchy::strip_virtual_root(path);
        self.hierarchy.iter().any(|sheet| sheet.path.0 == path)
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
            store.write(path, contents.as_bytes()).map_err(SaveError::Write)?;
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

#[cfg(test)]
mod tests;
