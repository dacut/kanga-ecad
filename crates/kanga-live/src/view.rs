use {
    kanga_kicad_connectivity::Connectivity,
    kanga_kicad_design::{Design, DesignOptions, Nets},
    kanga_kicad_project::Project,
    kanga_kicad_scene_schematic::{SheetOptions, sheet_scene},
    kanga_kicad_schematic::SHEET_NAME_FIELD,
    std::{collections::HashMap, sync::Arc},
};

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
    /// What tells the sheet from others of the project. It stays the same while the project
    /// changes.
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
    /// Draws all sheets of a project.
    pub fn new(project: &Project, options: &DesignOptions) -> Self {
        let design = Design::new(project, options);
        let connectivity = Connectivity::new(&design);
        let sheet_options = SheetOptions::from_project_file(&project.file);
        let text = design.text(Nets::Known(&connectivity));

        // UUIDs are unique in a sheet, but nothing keeps two top-level sheets from having the same.
        let mut uses = HashMap::new();
        let ids: Vec<String> = design
            .sheets
            .iter()
            .map(|sheet| {
                let path = sheet.path.path.to_string();
                let count = uses.entry(path.clone()).or_insert(0);
                *count += 1;
                if *count == 1 { path } else { format!("{path}#{count}") }
            })
            .collect();

        let sheets = design.sheets.iter().enumerate().map(|(index, sheet)| {
            // Top-level sheets have no fields.
            let mut name = match sheet.sheet {
                Some(_) => text.shown_sheet_field(index, SHEET_NAME_FIELD),
                None => sheet.path.name.clone(),
            };
            if name.is_empty() {
                name = file_stem(&sheet.path.file).to_owned();
            }
            let info = SheetInfo {
                id: ids[index].clone(),
                name,
                page: sheet.path.page.clone(),
                file: sheet.path.file.clone(),
                parent: sheet.parent.map(|parent| ids[parent].clone()),
                size_mm: sheet.schematic.map(|schematic| schematic.paper.size_mm()),
            };
            let scene = sheet_scene(&design, &connectivity, index, &sheet_options);
            (info, scene.encode().into())
        });
        Self {
            name: project.name.clone(),
            problems: project.problems.iter().map(ToString::to_string).collect(),
            sheets: sheets.collect(),
        }
    }
}

/// The name of a file without directories and extension.
fn file_stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}
