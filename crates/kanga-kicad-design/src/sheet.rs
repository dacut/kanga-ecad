//! Uses of sheets in the hierarchy.

use {
    crate::{
        Attributes, Field,
        text::{MAX_DEPTH, TextBudget, expand_text_vars},
    },
    kanga_kicad_common::{Budget, OverBudget, Property},
    kanga_kicad_project::{Project, SheetPath, strip_virtual_root},
    kanga_kicad_schematic::{
        InstancePath, SHEET_FILE_FIELD, SHEET_NAME_FIELD, SHEET_REF_SUFFIX_FIELD, Schematic, Sheet,
        SheetInstance,
    },
    kanga_kicad_symbol::unescape_within,
    std::{borrow::Cow, collections::HashMap},
};

/// One use of a sheet in the hierarchy, with what that use resolves to.
#[derive(Clone, Debug, PartialEq)]
pub struct DesignSheet<'a> {
    /// The use's path, file, name, and page.
    pub path: &'a SheetPath,

    /// The index in [`Design::sheets`](crate::Design::sheets) of the sheet containing this one,
    /// or `None` for a top-level sheet.
    pub parent: Option<usize>,

    /// The schematic, or `None` if its file did not load.
    pub schematic: Option<&'a Schematic>,

    /// The sheet box standing for this use in its parent's schematic, or `None` for a top-level
    /// sheet.
    pub sheet: Option<&'a Sheet>,

    /// The sheet box's instance data for this use, if it has any.
    pub instance: Option<&'a SheetInstance>,

    /// The page number as a number, as KiCad's `GetPageNumberAsInt` gives it: the page number if
    /// it is an integer, else the position in the hierarchy ([`SheetPath::virtual_page`]).
    pub page_number: i64,

    /// The sheet box's own attributes in this use, in the design's variant.
    pub own_attributes: Attributes,

    /// The attributes of this use: its own combined with those of the sheets containing it. An
    /// item in the sheet has these on top of its own.
    pub attributes: Attributes,

    /// The sheet box's fields in this use, in the design's variant. Empty for a top-level sheet.
    pub fields: Vec<Field>,

    /// The text appended to the references of the symbols in this use: the [reference
    /// suffixes](SHEET_REF_SUFFIX_FIELD) of this sheet and those containing it, outermost first
    /// (KiCad's `SCH_SHEET_PATH::ComposeRefSuffix`).
    pub ref_suffix: String,
}

impl DesignSheet<'_> {
    /// The field named `name`, if the sheet has it.
    pub fn field(&self, name: &str) -> Option<&str> {
        self.fields.iter().find(|f| f.name == name).map(|f| f.value.as_str())
    }
}

/// Resolves every use of every sheet in `project`'s hierarchy, in its order.
pub(crate) fn resolve_sheets<'a>(
    project: &'a Project,
    variant: Option<&str>,
    budget: &Budget,
) -> Vec<DesignSheet<'a>> {
    // Either all sheets are there or none, since they refer to each other by their position. Their
    // fields can be missing: those are charged when they are copied, and the text appended to
    // references once it is known.
    if budget.spend_each(project.hierarchy.len(), size_of::<DesignSheet<'_>>()).is_err() {
        return Vec::new();
    }

    let mut index: HashMap<&InstancePath, Vec<usize>> = HashMap::new();
    for (i, path) in project.hierarchy.iter().enumerate() {
        index.entry(&path.path).or_default().push(i);
    }

    // Top-level sheets can have the same UUID, and what is in them then has the same paths. In
    // depth-first order, a sheet comes after the one it is in and before the next with that path.
    let find_parent = |path: &InstancePath, position: usize| {
        let before = |&&i: &&usize| project.hierarchy[i].virtual_page < position;
        let uses = index.get(path)?;
        uses.iter().filter(before).max_by_key(|&&i| project.hierarchy[i].virtual_page).copied()
    };

    let mut sheets: Vec<DesignSheet<'a>> = project
        .hierarchy
        .iter()
        .map(|path| {
            let parent =
                path.path.0.split_last().filter(|(_, rest)| !rest.is_empty()).and_then(
                    |(_, rest)| find_parent(&InstancePath(rest.to_vec()), path.virtual_page),
                );

            let sheet = parent.and_then(|parent| {
                let uuid = path.path.0.last()?;
                let schematic = project.schematics.get(&project.hierarchy[parent].file)?;
                schematic.sheets().find(|sheet| sheet.uuid == *uuid)
            });

            let instance = sheet.and_then(|sheet| find_sheet_instance(project, sheet, path));
            let own_attributes = sheet.map_or_else(Attributes::default, |sheet| {
                sheet_attributes(sheet, instance, variant)
            });

            DesignSheet {
                path,
                parent,
                schematic: project.schematics.get(&path.file),
                sheet,
                instance,
                page_number: path
                    .page
                    .parse()
                    .unwrap_or_else(|_| i64::try_from(path.virtual_page).unwrap_or(i64::MAX)),
                own_attributes,
                attributes: own_attributes,
                fields: sheet
                    .and_then(|sheet| sheet_fields(sheet, instance, variant, budget).ok())
                    .unwrap_or_default(),
                ref_suffix: String::new(),
            }
        })
        .collect();

    for i in 0..sheets.len() {
        let chain = ancestry(&sheets, i);
        sheets[i].attributes =
            chain.iter().fold(Attributes::default(), |all, &at| all.or(sheets[at].own_attributes));

        // Each sheet's suffix may refer to the fields of the sheets above it.
        let mut suffix = String::new();

        for (depth, &at) in chain.iter().enumerate() {
            let Some(sheet) = sheets[at].sheet else { continue };
            let above: Vec<&[Property]> = chain[..depth]
                .iter()
                .rev()
                .filter_map(|&above| sheets[above].sheet)
                .map(|sheet| sheet.properties.as_slice())
                .collect();
            let own = sheet_ref_suffix(sheet, &above, budget);
            if budget.spend(own.len()).is_err() {
                return sheets;
            }
            suffix.push_str(&own);
        }

        suffix.shrink_to_fit();
        sheets[i].ref_suffix = suffix;
    }

    sheets
}

/// The indices of sheet `i` and the sheets containing it, outermost first.
fn ancestry(sheets: &[DesignSheet<'_>], i: usize) -> Vec<usize> {
    let mut chain = vec![i];
    let mut at = i;

    // The hierarchy has no cycles, but a path is at most as long as the hierarchy.
    while let Some(parent) = sheets[at].parent
        && chain.len() <= sheets.len()
    {
        chain.push(parent);
        at = parent;
    }

    chain.reverse();
    chain
}

/// The instance of `sheet` for the use `path`: the one whose path is the path of the sheet
/// containing it, preferring the project's own.
fn find_sheet_instance<'a>(
    project: &Project,
    sheet: &'a Sheet,
    path: &SheetPath,
) -> Option<&'a SheetInstance> {
    let parent = &path.path.0[..path.path.0.len().saturating_sub(1)];
    let matching = |name: Option<&str>| {
        sheet
            .instances
            .iter()
            .filter(move |project| name.is_none_or(|name| project.name == name))
            .flat_map(|project| &project.paths)
            .find(|instance| strip_virtual_root(&instance.path) == parent)
    };

    matching(Some(&project.name)).or_else(|| matching(None))
}

/// A sheet box's attributes in `variant` (KiCad's `SCH_SHEET::GetDNP` and the like): the
/// variant's, if the instance has it, else the sheet's own.
pub(crate) fn sheet_attributes(
    sheet: &Sheet,
    instance: Option<&SheetInstance>,
    variant: Option<&str>,
) -> Attributes {
    match variant.and_then(|name| instance?.variants.get(name)) {
        Some(variant) => Attributes {
            dnp: variant.dnp,
            exclude_from_bom: !variant.in_bom,
            exclude_from_board: !variant.on_board,
            exclude_from_pos_files: false,
            exclude_from_sim: variant.exclude_from_sim,
        },
        None => Attributes {
            dnp: sheet.dnp,
            exclude_from_bom: !sheet.in_bom,
            exclude_from_board: !sheet.on_board,
            exclude_from_pos_files: false,
            exclude_from_sim: sheet.exclude_from_sim,
        },
    }
}

/// A sheet box's fields in `variant`: a variant's value replaces the sheet's own. Each use of a
/// sheet has a copy.
fn sheet_fields(
    sheet: &Sheet,
    instance: Option<&SheetInstance>,
    variant: Option<&str>,
    budget: &Budget,
) -> Result<Vec<Field>, OverBudget> {
    let variant = variant.and_then(|name| instance?.variants.get(name));

    sheet
        .properties
        .iter()
        .map(|property| {
            let value = variant.and_then(|variant| variant.fields.get(&property.name));
            let value = value.unwrap_or(&property.value);
            // The list can have room for twice as many.
            budget.spend_all([2 * size_of::<Field>(), property.name.len(), value.len()])?;
            Ok(Field {
                name: property.name.clone(),
                value: value.clone(),
                private: property.private,
            })
        })
        .collect()
}

/// The sheet's own reference suffix, with references to user fields of the sheet or, failing
/// that, of the sheets above it (nearest first) expanded (KiCad's `SCH_SHEET::GetRefSuffix`).
fn sheet_ref_suffix(sheet: &Sheet, above: &[&[Property]], budget: &Budget) -> String {
    let Some(text) = sheet.properties.iter().find(|p| p.name == SHEET_REF_SUFFIX_FIELD) else {
        return String::new();
    };

    if text.value.is_empty() {
        return String::new();
    }

    let Ok(_loan) = budget.lend_for_text(&text.value) else { return String::new() };

    let mut scopes = vec![sheet.properties.as_slice()];
    scopes.extend_from_slice(above);
    let text = unescape_within(&text.value, budget);
    let budget = TextBudget::new(budget);
    let expanded = expand_text_vars(&text, 0, &|token| suffix_field(&scopes, token, 0, &budget));

    // A suffix that outgrew the budget is not a usable suffix.
    if budget.is_used_up() { String::new() } else { expanded }
}

/// The value of the first user field named `token` in `scopes`, with its own references
/// expanded.
///
/// Every value found is charged to `budget`. Once it runs out, references are left unresolved
/// (KiCad has no limit, so a field referring to itself many times grows exponentially with
/// [`MAX_DEPTH`]).
fn suffix_field<'a>(
    scopes: &[&'a [Property]],
    token: &str,
    depth: usize,
    budget: &TextBudget<'_>,
) -> Option<Cow<'a, str>> {
    let property = scopes.iter().find_map(|fields| fields.iter().find(|p| p.name == token))?;

    if [SHEET_NAME_FIELD, SHEET_FILE_FIELD, SHEET_REF_SUFFIX_FIELD].contains(&token) {
        return None;
    }

    let _loan = budget.all().lend_for_text(&property.value).ok()?;
    let value = budget.charge(unescape_within(&property.value, budget.all()))?;

    if value.contains("${") && depth < MAX_DEPTH {
        let depth = depth + 1;
        let expanded =
            expand_text_vars(&value, depth, &|token| suffix_field(scopes, token, depth, budget));
        budget.charge(expanded.into())
    } else {
        Some(value)
    }
}
