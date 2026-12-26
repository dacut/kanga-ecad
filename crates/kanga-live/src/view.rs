use {
    kanga_kicad_common::{Budget, InvalidItem, OverBudget},
    kanga_kicad_connectivity::Connectivity,
    kanga_kicad_design::{Design, DesignOptions, Nets},
    kanga_kicad_project::{Problem, Project},
    kanga_kicad_scene_schematic::{SheetOptions, SheetScenes},
    kanga_kicad_schematic::SHEET_NAME_FIELD,
    kanga_kicad_symbol::InvalidSymbol,
    std::{
        borrow::Cow,
        collections::HashSet,
        fmt::{self, Write as _},
        sync::Arc,
    },
};

/// The most problems that are described. A broken file can have one for each of its items.
const MAX_PROBLEMS: usize = 100;

/// How long UUIDs are as text.
const UUID_LENGTH: usize = 36;

/// What there is to see of a project.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    /// The project's name.
    pub(crate) name: String,

    /// What went wrong while the project was loaded, as text.
    pub(crate) problems: Vec<String>,

    /// The uses of sheets, in the order of their pages, with their encoded scenes.
    pub(crate) sheets: Vec<(SheetInfo, Arc<[u8]>)>,
}

/// One use of a sheet. If a design uses a file several times, each use is a sheet of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct SheetInfo {
    /// What tells the sheet from others of the project: the file of the top-level sheet that it is
    /// in, and then the UUIDs of the sheets from there to this one. It stays the same if sheets are
    /// added, removed, renamed, or put in another order.
    pub id: String,

    /// The name to show. If the sheet has none, this is the name of its file, as in KiCad.
    pub name: String,

    /// The page number, which can be any text.
    pub page: String,

    /// The path of the file, relative to the root of the storage.
    pub file: String,

    /// The ID of the sheet that this one is in, or `None` for a top-level sheet.
    pub parent: Option<String>,

    /// The width and height of the page in millimeters, or `None` if the file could not be read.
    /// The scene is empty then.
    pub size_mm: Option<[f64; 2]>,
}

impl View {
    /// Draws all sheets of a project. This fails if it takes more memory than
    /// [allowed](DesignOptions::max_bytes).
    pub fn new(project: &Project, options: &DesignOptions) -> Result<Self, OverBudget> {
        let design = Design::new(project, options);
        let connectivity = Connectivity::new(&design);
        let budget = design.budget();
        budget.check()?;
        let sheet_options = SheetOptions::from_project_file(&project.file, design.budget());
        let text = design.text(Nets::Known(&connectivity));

        let scenes = SheetScenes::new(&design, &connectivity, &sheet_options);
        let ids = sheet_ids(&design)?;

        budget.spend_each(design.sheets.len(), size_of::<(SheetInfo, Arc<[u8]>)>())?;
        let mut sheets = Vec::with_capacity(design.sheets.len());
        for (index, sheet) in design.sheets.iter().enumerate() {
            // Top-level sheets have no fields.
            let path = sheet.path;
            let mut name = match sheet.sheet {
                Some(_) => Cow::Owned(text.shown_sheet_field(index, SHEET_NAME_FIELD)),
                None => Cow::Borrowed(path.name.as_str()),
            };
            if name.is_empty() {
                name = Cow::Borrowed(file_stem(&path.file));
            }
            // Each use of a file has a copy of this. The IDs are charged already.
            let text = [name.len(), path.page.len(), path.file.len()];
            budget.spend_all(text)?;
            let info = SheetInfo {
                id: ids[index].clone(),
                name: name.into_owned(),
                page: path.page.clone(),
                file: path.file.clone(),
                parent: sheet.parent.map(|parent| ids[parent].clone()),
                size_mm: sheet.schematic.map(|schematic| schematic.paper.size_mm()),
            };
            let scene = scenes.scene(index);
            budget.check()?;

            // This is encoded first, and then copied to be shared.
            let length = scene.encoded_len();
            let _loan = budget.lend(length)?;
            budget.spend(length)?;
            sheets.push((info, scene.encode().into()));
        }
        budget.spend(project.name.len())?;
        Ok(Self { name: project.name.clone(), problems: problems(project, budget)?, sheets })
    }
}

/// The IDs of the sheets (see [`SheetInfo::id`]).
///
/// Top-level sheets can have the same UUID, as copies of a file do, so their files tell them apart.
fn sheet_ids(design: &Design<'_>) -> Result<Vec<String>, OverBudget> {
    // Sheets come after those they are in.
    let mut order: Vec<usize> = (0..design.sheets.len()).collect();
    order.sort_by_key(|&index| design.sheets[index].path.virtual_page);

    let mut ids = vec![String::new(); design.sheets.len()];
    let mut used = HashSet::new();
    for index in order {
        let sheet = &design.sheets[index];
        let parent = sheet.parent.zip(sheet.path.path.0.last());
        // This is in two lists here, in what is known of the sheet, and in that of each sheet in it.
        let bytes = match parent {
            Some((parent, _)) => ids[parent].len().saturating_add(UUID_LENGTH + 1),
            None => sheet.path.file.len(),
        };
        design.budget().spend_each(4, bytes)?;
        let id = match parent {
            Some((parent, uuid)) => format!("{}/{uuid}", ids[parent]),
            None => sheet.path.file.clone(),
        };
        // A project can also have the same file several times.
        let mut unique = id.clone();
        let mut count = 1;
        while !used.insert(unique.clone()) {
            count += 1;
            unique = format!("{id}#{count}");
        }
        ids[index] = unique;
    }
    Ok(ids)
}

/// Something that went wrong while the project was loaded, shown as the text for it.
enum LoadProblem<'a> {
    Project(&'a Problem),

    /// What could not be read in a file that was otherwise read.
    Symbol(&'a str, &'a InvalidSymbol),
    Item(&'a str, &'a InvalidItem),
}

impl fmt::Display for LoadProblem<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (file, location) = match self {
            Self::Project(problem) => return problem.fmt(f),
            Self::Symbol(file, symbol) => (file, symbol.location),
            Self::Item(file, item) => (file, item.location),
        };
        f.write_str(file)?;
        if let Some(location) = location {
            write!(f, ":{location}")?;
        }
        match self {
            Self::Symbol(_, symbol) => {
                let name = symbol.name.as_deref().unwrap_or("without a name");
                write!(f, ": the library symbol {name} could not be read: {}", symbol.error)
            }
            Self::Item(_, item) => write!(f, ": an item could not be read: {}", item.error),
            Self::Project(_) => Ok(()),
        }
    }
}

/// Counts the bytes of the text that is written to it.
struct Length(usize);

impl fmt::Write for Length {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.0 = self.0.saturating_add(text.len());
        Ok(())
    }
}

/// What went wrong while the project was loaded, including what could not be read in files that
/// were otherwise read.
fn problems(project: &Project, budget: &Budget) -> Result<Vec<String>, OverBudget> {
    let in_files = project.schematics.iter().flat_map(|(file, schematic)| {
        let symbols = schematic.invalid_lib_symbols.iter();
        let symbols = symbols.map(move |symbol| LoadProblem::Symbol(file, symbol));
        symbols.chain(schematic.invalid_items().map(move |item| LoadProblem::Item(file, item)))
    });

    let mut all = project.problems.iter().map(LoadProblem::Project).chain(in_files);
    let mut problems = Vec::new();
    for problem in all.by_ref().take(MAX_PROBLEMS) {
        // Each can have the text of what could not be read in it.
        let mut length = Length(0);
        let _ = write!(length, "{problem}");
        budget.spend_all([size_of::<String>(), length.0])?;
        let mut text = String::with_capacity(length.0);
        let _ = write!(text, "{problem}");
        problems.push(text);
    }
    let more = all.count();
    if more > 0 {
        problems.push(format!("and {more} more"));
    }
    Ok(problems)
}

/// The name of a file without directories and extension.
fn file_stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}
