//! Loading a project from files someone else reads.

use {
    crate::{
        DesignLimits, FileError, LoadError, LoadOptions, Problem, Project, ProjectFile,
        TopLevelSheet, files,
    },
    kanga_kicad_common::{Budget, OverBudget, Uuid},
    kanga_kicad_schematic::{Schematic, Sheet},
    kanga_kicad_sexpr::ReadError,
    std::{
        collections::{BTreeMap, HashMap, HashSet},
        fmt::{self, Write as _},
        iter,
    },
};

/// The longest path that variables can make if the design is limited, in bytes.
const MAX_EXPANDED_BYTES: usize = 32 << 10;

/// The most memory that a project file takes for each byte of its text, and what is made from it.
/// An object with one short value takes the most.
const PROJECT_FILE_MEMORY: u64 = 128;

/// The most memory that a top-level sheet in the project file takes besides, which is written again
/// if one of them is missing.
const TOP_LEVEL_SHEET_MEMORY: u64 = 2_000;

/// Loads a project without reading files itself: it says which files it wants, and its caller
/// supplies them.
///
/// This suits callers that cannot use a [`FileSource`](crate::FileSource) because reading has to
/// wait, such as a server that reads from object storage. All the [`wanted`](Self::wanted) files
/// can be read at the same time and supplied in any order; the project loaded is the same.
///
/// ```
/// use kanga_kicad_project::{LoadOptions, ProjectLoader};
///
/// let mut loader = ProjectLoader::new("demo.kicad_pro", &LoadOptions::default());
/// assert_eq!(loader.wanted(), ["demo.kicad_pro"]);
///
/// // Which schematics are wanted depends on the project file.
/// loader.supply("demo.kicad_pro", Ok(Some(b"{}".to_vec())));
/// assert_eq!(loader.wanted(), ["demo.kicad_sch"]);
///
/// // There is no such file.
/// loader.supply("demo.kicad_sch", Ok(None));
/// assert!(loader.wanted().is_empty());
///
/// let project = loader.finish().unwrap();
/// assert_eq!(project.problems[0].to_string(), "demo.kicad_sch does not exist");
/// ```
#[derive(Clone, Debug)]
pub struct ProjectLoader {
    options: LoadOptions,

    /// The project file's path, normalized.
    file_path: String,

    /// The project file, once supplied.
    file: Option<Result<SuppliedProjectFile, LoadError>>,

    /// The schematics supplied, by path.
    schematics: BTreeMap<String, Supplied>,

    /// The files wanted, in the order they were found to be.
    wanted: Vec<String>,

    /// Every file that was ever wanted, with its index in `parents`.
    seen: HashMap<String, usize>,

    /// For each file, the one with the first sheet found to use it, or `None` if it is that of a
    /// top-level sheet.
    parents: Vec<Option<usize>>,

    /// What is known of the size of the design, if that is limited.
    size: Option<DesignSize>,
}

/// The size of a design that is limited.
#[derive(Clone, Debug)]
struct DesignSize {
    limits: DesignLimits,

    /// How many bytes each schematic has, and the files of the sheets in it, by path.
    contents: HashMap<String, (u64, Vec<String>)>,

    /// The least that the design has of [`DesignLimits::bytes`], from the files supplied so far.
    least_bytes: u64,

    /// The same for [`DesignLimits::sheets`].
    least_sheets: usize,

    /// How much is left of [`DesignLimits::memory`].
    memory_left: u64,

    /// Whether it is certain that the design is larger than allowed.
    is_exceeded: bool,
}

#[derive(Clone, Debug)]
struct SuppliedProjectFile {
    file: ProjectFile,
    missing: bool,
    variables: BTreeMap<String, String>,
}

/// What came of a schematic.
#[derive(Clone, Debug)]
enum Supplied {
    Missing,
    Unreadable(FileError),
    Invalid(ReadError),
    Read(Box<Schematic>),
}

impl ProjectLoader {
    /// Starts loading the project whose project file is at `project_path`.
    pub fn new(project_path: &str, options: &LoadOptions) -> Self {
        let file_path = files::normalize(project_path);

        Self {
            options: *options,
            wanted: vec![file_path.clone()],
            file_path,
            file: None,
            schematics: BTreeMap::new(),
            seen: HashMap::new(),
            parents: Vec::new(),
            size: options.limits.map(|limits| DesignSize {
                limits,
                contents: HashMap::new(),
                least_bytes: 0,
                least_sheets: 0,
                memory_left: limits.memory,
                is_exceeded: false,
            }),
        }
    }

    /// The files to [`supply`](Self::supply) next, by path as for
    /// [`FileSource`](crate::FileSource). Supplying one can add others. When there are none, the
    /// project can be [`finish`](Self::finish)ed; that includes when loading has failed, or when
    /// the design is already larger than [allowed](LoadOptions::limits).
    pub fn wanted(&self) -> &[String] {
        &self.wanted
    }

    /// Supplies the result of reading the file at `path`, one of those [`wanted`](Self::wanted):
    /// its contents, `Ok(None)` if there is no such file, or why it could not be read. A file
    /// that is not wanted is ignored.
    ///
    /// Schematics are parsed here.
    pub fn supply(&mut self, path: &str, contents: Result<Option<Vec<u8>>, FileError>) {
        let Some(index) = self.wanted.iter().position(|wanted| wanted == path) else { return };
        self.wanted.remove(index);
        let bytes = contents.iter().flatten().map(|contents| contents.len() as u64).sum();

        let text = match contents {
            Ok(Some(contents)) => files::into_text(path, contents).map(Some),
            Ok(None) => Ok(None),
            Err(error) => Err(error),
        };

        if self.file.is_none() {
            self.supply_project_file(bytes, text);
        } else {
            self.supply_schematic(path, bytes, text);
        }
    }

    fn supply_project_file(&mut self, bytes: u64, text: Result<Option<String>, FileError>) {
        self.use_memory(bytes.saturating_mul(PROJECT_FILE_MEMORY));

        let missing = matches!(text, Ok(None));
        let file = match text {
            // This is not looked at again.
            Ok(Some(_)) if self.is_exceeded() => Ok(ProjectFile::default()),
            Ok(Some(text)) => ProjectFile::parse(&text).map_err(LoadError::InvalidProjectFile),
            Ok(None) => Ok(ProjectFile::default()),
            Err(error) => Err(LoadError::Unreadable(error)),
        };

        self.file = Some(file.map(|file| {
            let variables = file.text_variables();
            SuppliedProjectFile { file, missing, variables }
        }));

        // Loading has failed, so nothing more is wanted.
        if matches!(self.file, Some(Err(_))) {
            return;
        }

        let roots = self.recorded_roots();

        if roots.is_empty() {
            self.count_use(1);
            self.want(self.in_project(&self.default_root()), None);
        }

        for root in roots {
            // Each counts, even if they all have the same file.
            let file = self.in_project(&root.filename);
            self.count_use(1);
            self.use_memory(TOP_LEVEL_SHEET_MEMORY + file_memory(&file));

            if self.is_exceeded() {
                break;
            }

            self.want(file, None);
        }
    }

    fn supply_schematic(
        &mut self,
        path: &str,
        bytes: u64,
        text: Result<Option<String>, FileError>,
    ) {
        // It may only have been wanted to stand in for a missing root, which it does not if it
        // cannot be read.
        if text.is_ok() || path != self.in_project(&self.default_root()) {
            // More than what its first use counted as.
            self.count(bytes.saturating_sub(DesignLimits::MIN_USE_BYTES));
        }

        if self.is_exceeded() {
            return;
        }

        let supplied = match text {
            Ok(Some(text)) => {
                let memory_left = self.size.as_ref().map_or(u64::MAX, |size| size.memory_left);

                match Schematic::parse_within(&text, self.options.lenient, memory_left) {
                    Ok((schematic, memory)) => {
                        self.use_memory(memory);
                        Supplied::Read(Box::new(schematic))
                    }
                    Err(ReadError::TooLarge) => {
                        self.exceed();
                        return;
                    }
                    Err(error) => Supplied::Invalid(error),
                }
            }
            Ok(None) => Supplied::Missing,
            Err(error) => Supplied::Unreadable(error),
        };

        match &supplied {
            Supplied::Invalid(error) => self.use_memory(problem_memory(path, error) as u64),
            Supplied::Unreadable(error) => self.use_memory(problem_memory(path, error) as u64),
            Supplied::Missing | Supplied::Read(_) => {}
        }

        if self.is_exceeded() {
            return;
        }

        let files = match &supplied {
            Supplied::Read(schematic) => self.want_children(path, schematic),
            // The default root may stand in for it.
            Supplied::Missing => {
                self.want_default_root(path);
                Vec::new()
            }
            Supplied::Unreadable(_) | Supplied::Invalid(_) => Vec::new(),
        };

        // Every use of a file that could not be read repeats why, which can be about as long.
        if let Some(size) = &mut self.size
            && !matches!(supplied, Supplied::Missing)
        {
            size.contents.insert(path.to_owned(), (bytes, files));
        }

        self.schematics.insert(path.to_owned(), supplied);
    }

    /// Wants the files of the sheets in `schematic`, which is at `path`, until the design is larger
    /// than allowed. Gives all of them if the design is limited.
    fn want_children(&mut self, path: &str, schematic: &Schematic) -> Vec<String> {
        let index = self.seen.get(path).copied();
        let is_limited = self.size.is_some();
        // The files from this one up to that of a top-level sheet. This is a use that the design
        // has for certain, and so are those of the sheets in it, unless they contain themselves.
        let open: HashSet<usize> = if is_limited {
            iter::successors(index, |&index| self.parents[index]).collect()
        } else {
            HashSet::new()
        };
        let max_bytes = if is_limited { MAX_EXPANDED_BYTES } else { usize::MAX };
        let mut files = Vec::new();
        // Only borrowed, but this also changes the rest.
        let project_file = self.file.take();

        if let Some(Ok(SuppliedProjectFile { variables, .. })) = &project_file {
            for child in children(path, schematic, variables, max_bytes) {
                let Some(child) = child else {
                    self.exceed();
                    break;
                };
                self.count((path.len() + child.len()) as u64);
                self.use_memory(file_memory(&child));

                if self.is_exceeded() {
                    break;
                }

                if is_limited {
                    files.push(child.clone());

                    if self.seen.get(&child).is_none_or(|child| !open.contains(child)) {
                        self.count_use(open.len() + 1);
                    }
                }

                // This does nothing if that was too much.
                self.want(child, index);
            }
        }

        self.file = project_file;
        files
    }

    /// Wants the default root if the file at `path`, which is missing, is that of another root.
    fn want_default_root(&mut self, path: &str) {
        let default = self.default_root();
        let is_root = self
            .recorded_roots()
            .iter()
            .any(|root| root.filename != default && self.in_project(&root.filename) == path);

        // The uses are those of the other root, which counted already.
        if is_root {
            self.want(self.in_project(&default), None);
        }
    }

    /// Finishes loading. Fails if the project file could not be read, or if files are still
    /// [`wanted`](Self::wanted), or if the design is larger than [allowed](LoadOptions::limits);
    /// see [`Project::load`] for what becomes of other problems.
    pub fn finish(mut self) -> Result<Project, LoadError> {
        let Some(file) = self.file.take() else { return Err(LoadError::Incomplete(self.wanted)) };
        let SuppliedProjectFile { mut file, missing, variables } = file?;

        if let Some(size) = &self.size
            && size.is_exceeded
        {
            return Err(LoadError::TooLarge(size.limits));
        }

        if !self.wanted.is_empty() {
            return Err(LoadError::Incomplete(self.wanted));
        }

        self.migrate_top_level_sheets(&mut file);

        let top_level: Vec<String> =
            file.top_level_sheets().iter().map(|sheet| self.in_project(&sheet.filename)).collect();

        // From here on, every use of a sheet takes time or memory.
        let bytes_left = match &self.size {
            Some(size) => size.bytes_left(&top_level).ok_or(LoadError::TooLarge(size.limits))?,
            None => u64::MAX,
        };

        let memory = match &self.size {
            Some(size) => Budget::new(size.memory_left),
            None => Budget::unlimited(),
        };
        let limits = self.options.limits.unwrap_or(DesignLimits {
            bytes: u64::MAX,
            sheets: usize::MAX,
            depth: usize::MAX,
            memory: u64::MAX,
        });
        let too_large = |_: OverBudget| LoadError::TooLarge(limits);

        let mut project = Project {
            name: self.name().to_owned(),
            file_path: self.file_path.clone(),
            file,
            top_level: Vec::new(),
            schematics: BTreeMap::new(),
            hierarchy: Vec::new(),
            problems: Vec::new(),
        };

        if missing {
            project
                .problems
                .push(Problem::MissingFile { file: self.file_path, referenced_by: None });
        }

        let mut assembler = Assembler {
            files: self.schematics,
            variables: &variables,
            project: &mut project,
            memory: &memory,
        };

        for file in &top_level {
            assembler.load(file, None, &mut Vec::new()).map_err(too_large)?;
        }

        project.top_level = top_level;
        project.repair_within(bytes_left, &memory).map_err(too_large)?;
        Ok(project)
    }

    /// As KiCad's `PROJECT_FILE::LoadFromFile`: a project file without `top_level_sheets` gets
    /// the default entry for `<name>.kicad_sch`, and an entry whose file does not exist is
    /// pointed at `<name>.kicad_sch` if that does.
    fn migrate_top_level_sheets(&self, file: &mut ProjectFile) {
        let default = self.default_root();
        let mut sheets = file.top_level_sheets();

        if sheets.is_empty() {
            let name = self.name().to_owned();
            file.set_top_level_sheets(&[TopLevelSheet {
                uuid: Uuid::NIL,
                name,
                filename: default,
            }]);
            return;
        }

        // Only a file that is not there counts as missing; one that cannot be read is left to be
        // reported.
        let supplied = |file: &str| self.schematics.get(&self.in_project(file));
        let default_exists =
            matches!(supplied(&default), Some(Supplied::Read(_) | Supplied::Invalid(_)));
        let mut changed = false;

        for sheet in &mut sheets {
            if default_exists
                && sheet.filename != default
                && matches!(supplied(&sheet.filename), Some(Supplied::Missing))
            {
                sheet.filename = default.clone();
                sheet.name = self.name().to_owned();
                changed = true;
            }
        }

        if changed {
            file.set_top_level_sheets(&sheets);
        }
    }

    /// The project's name: the project file's name without its extension, which is matched
    /// ignoring case, as packages and directories accept it.
    fn name(&self) -> &str {
        let file_name = self.file_path.rsplit('/').next().unwrap_or(&self.file_path);

        file_name
            .len()
            .checked_sub(".kicad_pro".len())
            .filter(|&at| {
                file_name.is_char_boundary(at) && file_name[at..].eq_ignore_ascii_case(".kicad_pro")
            })
            .map_or(file_name, |at| &file_name[..at])
    }

    /// The root schematic of a project that does not list any, relative to the project file.
    fn default_root(&self) -> String {
        format!("{}.kicad_sch", self.name())
    }

    /// The root schematics the project file lists.
    fn recorded_roots(&self) -> Vec<TopLevelSheet> {
        match &self.file {
            Some(Ok(file)) => file.file.top_level_sheets(),
            _ => Vec::new(),
        }
    }

    /// Resolves `path`, relative to the project file.
    fn in_project(&self, path: &str) -> String {
        files::resolve(files::parent(&self.file_path), path)
    }

    /// Wants a file, unless it was wanted before or the design is too large. `parent` is the index
    /// of the one with the sheet that uses it.
    fn want(&mut self, path: String, parent: Option<usize>) {
        if self.is_exceeded() || self.seen.contains_key(&path) {
            return;
        }

        self.seen.insert(path.clone(), self.parents.len());
        self.parents.push(parent);
        self.wanted.push(path);
    }

    /// Counts a use of a sheet that the design has for certain, at this depth.
    fn count_use(&mut self, depth: usize) {
        self.count(DesignLimits::MIN_USE_BYTES);

        if let Some(size) = &mut self.size {
            size.least_sheets += 1;

            if depth > size.limits.depth || size.least_sheets > size.limits.sheets {
                self.exceed();
            }
        }
    }

    /// Adds to the least size of the design.
    fn count(&mut self, bytes: u64) {
        if let Some(size) = &mut self.size {
            size.count(bytes);

            if size.is_exceeded {
                self.exceed();
            }
        }
    }

    /// Uses up memory that the files take.
    fn use_memory(&mut self, bytes: u64) {
        if let Some(size) = &mut self.size {
            match size.memory_left.checked_sub(bytes) {
                Some(left) => size.memory_left = left,
                None => self.exceed(),
            }
        }
    }

    fn is_exceeded(&self) -> bool {
        self.size.as_ref().is_some_and(|size| size.is_exceeded)
    }

    /// Stops loading because the design is larger than allowed.
    fn exceed(&mut self) {
        if let Some(size) = &mut self.size {
            size.is_exceeded = true;
        }

        self.wanted.clear();
    }
}

impl DesignSize {
    fn count(&mut self, bytes: u64) {
        self.least_bytes = self.least_bytes.saturating_add(bytes);
        self.is_exceeded |= self.least_bytes > self.limits.bytes;
    }

    /// How many more bytes the design with these top-level sheets could have, or `None` if it is
    /// not within the limits. This stops as soon as it is not, and does not use the stack, however
    /// deep the sheets are.
    fn bytes_left(&self, top_level: &[String]) -> Option<u64> {
        let contents = |file: &str| match self.contents.get(file) {
            Some((bytes, children)) => (*bytes, children.as_slice()),
            None => (0, [].as_slice()),
        };
        let (mut left, mut sheets_left) = (self.limits.bytes, self.limits.sheets);
        // The files from the top-level sheet down, each with the sheets in it that are still to be
        // looked at. The first stands for the project.
        let mut open = vec![("", top_level.iter())];

        while let Some((parent, sheets)) = open.last_mut() {
            let Some(file) = sheets.next() else {
                open.pop();
                continue;
            };
            left = left.checked_sub((parent.len() + file.len()) as u64)?;

            // Sheets that contain themselves are left out of the project.
            if open.iter().skip(1).any(|(ancestor, _)| ancestor == file) {
                continue;
            }

            let (bytes, children) = contents(file);
            left = left.checked_sub(bytes.max(DesignLimits::MIN_USE_BYTES))?;
            sheets_left = sheets_left.checked_sub(1)?;

            if open.len() > self.limits.depth {
                return None;
            }

            open.push((file, children.iter()));
        }

        Some(left)
    }
}

/// The most memory that the path of a file takes that a sheet has, in all of the lists that it is
/// in.
fn file_memory(path: &str) -> u64 {
    1_000 + 8 * path.len() as u64
}

/// How much memory a problem with a file takes, given what it is.
fn problem_memory(file: &str, error: &impl fmt::Display) -> usize {
    /// Counts what is written.
    struct Length(usize);

    impl fmt::Write for Length {
        fn write_str(&mut self, text: &str) -> fmt::Result {
            self.0 += text.len();
            Ok(())
        }
    }

    let mut length = Length(0);
    // What is counted so far is enough if this fails.
    let _ = write!(length, "{error}");
    4 * size_of::<Problem>() + file.len() + 2 * length.0
}

/// The files of the sheets in `schematic`, which is at `file`, with `None` for those that variables
/// make longer than `max_bytes`.
fn children(
    file: &str,
    schematic: &Schematic,
    variables: &BTreeMap<String, String>,
    max_bytes: usize,
) -> impl Iterator<Item = Option<String>> {
    schematic.sheets().filter_map(Sheet::file_name).map(move |child| {
        let child = files::expand_variables(child, variables, max_bytes)?;
        Some(files::resolve(files::parent(file), &child))
    })
}

/// Puts the schematics supplied into a project, following sheets depth first, so that the result
/// does not depend on the order they were supplied in.
struct Assembler<'a> {
    files: BTreeMap<String, Supplied>,
    variables: &'a BTreeMap<String, String>,
    project: &'a mut Project,

    /// What is left for problems, which there can be for every use of a file.
    memory: &'a Budget,
}

impl Assembler<'_> {
    fn load(
        &mut self,
        file: &str,
        referenced_by: Option<&str>,
        ancestors: &mut Vec<String>,
    ) -> Result<(), OverBudget> {
        if !self.project.schematics.contains_key(file) {
            let owned = file.to_owned();

            // Problems stay, to be reported for each sheet that uses the file.
            match self.files.get(file) {
                Some(Supplied::Read(_)) => {}
                Some(Supplied::Unreadable(error)) => {
                    self.memory.spend(problem_memory(file, error))?;
                }
                Some(Supplied::Invalid(error)) => self.memory.spend(problem_memory(file, error))?,
                Some(Supplied::Missing) | None => {
                    self.memory.spend(problem_memory(file, &referenced_by.unwrap_or_default()))?;
                }
            }

            let problem = match self.files.get(file) {
                Some(Supplied::Read(_)) => None,
                Some(Supplied::Unreadable(error)) => {
                    Some(Problem::Unreadable { file: owned, error: error.clone() })
                }
                Some(Supplied::Invalid(error)) => {
                    Some(Problem::Invalid { file: owned, error: error.clone() })
                }
                Some(Supplied::Missing) | None => Some(Problem::MissingFile {
                    file: owned,
                    referenced_by: referenced_by.map(str::to_owned),
                }),
            };

            if let Some(problem) = problem {
                self.project.problems.push(problem);
                return Ok(());
            }

            if let Some(Supplied::Read(schematic)) = self.files.remove(file) {
                self.project.schematics.insert(file.to_owned(), *schematic);
            }
        } else if !ancestors.is_empty() {
            // Already loaded through another sheet; its subsheets have been followed.
            return Ok(());
        }

        let Some(schematic) = self.project.schematics.get(file) else { return Ok(()) };
        let children: Vec<String> =
            children(file, schematic, self.variables, usize::MAX).flatten().collect();

        ancestors.push(file.to_owned());

        for child in children {
            if ancestors.contains(&child) {
                self.memory.spend(problem_memory(file, &child))?;
                self.project
                    .problems
                    .push(Problem::Recursion { file: child, referenced_by: file.to_owned() });
            } else {
                self.load(&child, Some(file), ancestors)?;
            }
        }

        ancestors.pop();
        Ok(())
    }
}
