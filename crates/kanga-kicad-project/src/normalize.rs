//! KiCad's project-wide save rules.

use {
    crate::{Project, TopLevelSheet, files, hierarchy::strip_virtual_root, project_file::strings},
    kanga_kicad_common::{Budget, EmbeddedFiles, OverBudget, Uuid},
    kanga_kicad_schematic::{
        InstancePath, Item, PlacedSymbol, ProjectInstances, RuleArea, Schematic, Sheet,
        SymbolInstance,
    },
    std::collections::{BTreeMap, BTreeSet},
};

/// What the save rules need to know about the project.
struct Context {
    project_name: String,
    top_level: BTreeSet<Uuid>,

    /// The path of every use of a sheet.
    hierarchy: BTreeSet<Vec<Uuid>>,

    /// The paths of the sheets that contain a use of a sheet, which is what a sheet's own
    /// instance path is.
    parents: BTreeSet<Vec<Uuid>>,
}

impl Context {
    fn in_project(&self, path: &InstancePath) -> bool {
        strip_virtual_root(path).first().is_some_and(|first| self.top_level.contains(first))
    }

    /// The project name KiCad writes for instances under top-level sheet `key`.
    fn project_name<'a>(&'a self, key: &Uuid, recorded: &'a str) -> &'a str {
        if self.top_level.contains(key) { &self.project_name } else { recorded }
    }
}

/// Adds a copy of a bus alias, once there is memory for it.
fn copy_alias<'a>(
    aliases: &mut BTreeMap<String, Vec<String>>,
    name: &str,
    members: impl Iterator<Item = &'a str> + Clone,
    budget: &Budget,
) -> Result<(), OverBudget> {
    budget.spend(size_of::<(String, Vec<String>)>() + name.len())?;
    budget.spend_all(members.clone().map(|member| size_of::<String>() + member.len()))?;
    aliases.insert(name.to_owned(), members.map(str::to_owned).collect());
    Ok(())
}

impl Project {
    /// The project's bus aliases, as KiCad uses them: the project file's
    /// (`schematic.bus_aliases`), or, if it defines none, those of the schematics, where the
    /// first definition of a name in page order wins (as KiCad imports them).
    ///
    /// This fails if `budget` is not enough for them.
    pub fn bus_aliases(
        &self,
        budget: &Budget,
    ) -> Result<BTreeMap<String, Vec<String>>, OverBudget> {
        let mut aliases = BTreeMap::new();

        if let Some(entries) = self.file.bus_alias_entries() {
            for (name, members) in entries {
                copy_alias(&mut aliases, name, strings(members), budget)?;
            }
        } else {
            for (name, members) in self.schematic_bus_aliases() {
                if !aliases.contains_key(name) {
                    copy_alias(&mut aliases, name, members.iter().map(String::as_str), budget)?;
                }
            }
        }

        Ok(aliases)
    }

    /// The bus aliases defined in the schematics, in page order (then by file name, for schematics
    /// not in the hierarchy). The first definition of a name wins.
    fn schematic_bus_aliases(&self) -> impl Iterator<Item = (&str, &[String])> {
        let mut seen = BTreeSet::new();
        let order = self.hierarchy.iter().map(|path| &path.file).chain(self.schematics.keys());

        order
            .filter(move |file| seen.insert(file.as_str()))
            .filter_map(|file| self.schematics.get(file))
            .flat_map(|schematic| &schematic.bus_aliases)
            .map(|alias| (alias.name.as_str(), alias.members.as_slice()))
    }

    /// Applies the parts of KiCad's save that depend on the whole project, so that
    /// [`to_kicad_files`](Self::to_kicad_files) writes what KiCad would:
    ///
    /// - Each placed symbol's `Reference` and unit are taken from its instance for the sheet's
    ///   first use in page order ([`ordinal_path`](Self::ordinal_path)).
    /// - Instances of symbols, sheets, and rule areas that belong to this project but no longer
    ///   correspond to a use of a sheet are dropped. The rest are grouped by project, with this
    ///   project's under its current name, and (for symbols and rule areas) sorted.
    /// - Group members that do not exist on their sheet are dropped.
    /// - Bus aliases defined in the schematics move to the project file, unless the project
    ///   file already defines its own (which take precedence, as in KiCad).
    /// - Data KiCad keeps for the whole schematic is written once: embedded fonts and files go
    ///   in the first top-level schematic (fonts are embedded if any schematic embedded them);
    ///   only top-level schematics keep `sheet_instances`, holding just their own page number;
    ///   and the legacy `symbol_instances` list is dropped.
    /// - The project file's `meta.filename` and `top_level_sheets` are refreshed (the latter
    ///   with each loaded top-level sheet's actual UUID; those that did not load keep their
    ///   recorded entries, where KiCad would drop them).
    ///
    /// Reference suffixes from a sheet's `Sheet reference suffix` field are not applied; such
    /// references are kept as written.
    pub fn normalize(&mut self) {
        let hierarchy: BTreeSet<Vec<Uuid>> =
            self.hierarchy.iter().map(|path| path.path.0.clone()).collect();
        let parents =
            hierarchy.iter().filter_map(|path| Some(path.split_last()?.1.to_vec())).collect();

        let ctx = Context {
            project_name: self.name.clone(),
            top_level: self.top_level_uuids().into_iter().collect(),
            hierarchy,
            parents,
        };

        let ordinal: BTreeMap<String, InstancePath> = self
            .schematics
            .keys()
            .filter_map(|file| Some((file.clone(), self.ordinal_path(file)?.path.clone())))
            .collect();

        self.move_bus_aliases();
        self.move_schematic_data();

        for (file, schematic) in &mut self.schematics {
            normalize_schematic(schematic, ordinal.get(file), &ctx);
        }

        self.file.set_filename(&format!("{}.kicad_pro", self.name));

        // As `SCHEMATIC::TopLevelSheetInfos` for the top-level sheets that loaded, with their
        // files relative to the project directory (or as recorded, if that cannot be expressed).
        // KiCad drops the ones that did not load; here they keep their recorded entries, in place,
        // so that saving a project whose root is missing or unreadable does not forget it.
        let directory = files::parent(&self.file_path).to_owned();
        // Each entry keeps its own UUID and name, even where two name the same file.
        let recorded = self.file.top_level_sheets();
        let sheets: Vec<TopLevelSheet> = (0..self.top_level.len())
            .filter_map(|i| {
                let entry = recorded.get(i);
                let Some(sheet) = self.top_level_sheet(i, &recorded) else {
                    return entry.cloned();
                };
                let filename = files::relative_to(&directory, &sheet.filename)
                    .or_else(|| entry.map(|e| e.filename.clone()))
                    .unwrap_or(sheet.filename.clone());
                Some(TopLevelSheet { filename, ..sheet })
            })
            .collect();

        if !sheets.is_empty() {
            self.file.set_top_level_sheets(&sheets);
        }
    }

    /// Writes the data KiCad keeps once for the whole schematic in the files KiCad's `Format`
    /// writes it to.
    fn move_schematic_data(&mut self) {
        // The first top-level sheet that loaded (KiCad's `GetTopLevelSheet( 0 )`, as it has only
        // those).
        let first = self.top_level.iter().find(|file| self.schematics.contains_key(*file)).cloned();
        let fonts = self.schematics.values().any(|s| s.embedded_fonts == Some(true));

        // KiCad merges every file's embedded files, the first of a name winning, and writes
        // them sorted by name.
        let mut embedded = EmbeddedFiles::default();
        let mut seen = BTreeSet::new();
        let order = first
            .iter()
            .chain(self.hierarchy.iter().map(|path| &path.file))
            .chain(self.schematics.keys());

        for file in order.filter(|file| seen.insert(file.as_str())) {
            if let Some(schematic) = self.schematics.get(file) {
                embedded.merge(&schematic.embedded_files);
            }
        }

        for (file, schematic) in &mut self.schematics {
            schematic.symbol_instances = None;

            schematic.sheet_instances = if self.top_level.contains(file) {
                let root = schematic
                    .sheet_instances
                    .take()
                    .into_iter()
                    .flatten()
                    .find(|i| i.path.is_empty());
                root.map(|instance| vec![instance])
            } else {
                None
            };

            match &first {
                Some(first) if first == file => {
                    schematic.embedded_fonts = Some(fonts);
                    schematic.embedded_files = embedded.clone();
                }
                Some(_) => {
                    schematic.embedded_fonts = None;
                    schematic.embedded_files = EmbeddedFiles::default();
                }
                None => {}
            }
        }
    }

    /// Moves the schematics' bus aliases into the project file, as KiCad does since aliases
    /// became project-wide. The first definition of a name, in page order, wins.
    fn move_bus_aliases(&mut self) {
        if self.file.bus_aliases().is_none() {
            let mut aliases: BTreeMap<String, Vec<String>> = BTreeMap::new();

            for (name, members) in self.schematic_bus_aliases() {
                if !aliases.contains_key(name) {
                    aliases.insert(name.to_owned(), members.to_vec());
                }
            }

            if !aliases.is_empty() {
                self.file.set_bus_aliases(&aliases);
            }
        }

        for schematic in self.schematics.values_mut() {
            schematic.bus_aliases.clear();
        }
    }
}

fn normalize_schematic(schematic: &mut Schematic, ordinal: Option<&InstancePath>, ctx: &Context) {
    // An item that could not be read is still written back, so a group keeps it if its UUID can
    // be found.
    let uuids: BTreeSet<Uuid> = schematic
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Invalid(invalid) => invalid.uuid(),
            item => item.uuid().copied(),
        })
        .collect();

    for item in &mut schematic.items {
        match item {
            Item::Symbol(symbol) => normalize_symbol(symbol, ordinal, ctx),
            Item::Sheet(sheet) => normalize_sheet(sheet, ctx),
            Item::RuleArea(area) => normalize_rule_area(area, ctx),
            Item::Group(group) => group.members.retain(|member| uuids.contains(member)),
            _ => {}
        }
    }
}

/// The reference prefix KiCad derives from a `Reference` field (`SCH_SYMBOL::UpdatePrefix`):
/// the text without trailing digits, `?`, or `*`, trimmed; `U` if that leaves nothing.
pub(crate) fn reference_prefix(reference: &str) -> String {
    let text = reference.replace('~', " ");
    let prefix = text.trim_end_matches(|c: char| c.is_ascii_digit() || c == '?' || c == '*').trim();
    if prefix.is_empty() { "U".to_owned() } else { prefix.to_owned() }
}

/// Groups instances by the top-level sheet their (normalized) path starts at, dropping empty
/// paths and paths of this project that are not in `valid`, and sorts each group by path.
fn group_by_project<T>(
    instances: Vec<ProjectInstances<T>>,
    path_of: impl Fn(&T) -> &InstancePath,
    valid: &BTreeSet<Vec<Uuid>>,
    ctx: &Context,
) -> Vec<ProjectInstances<T>> {
    let mut projects: BTreeMap<Uuid, Vec<(String, T)>> = BTreeMap::new();

    for project in instances {
        for instance in project.paths {
            let path = strip_virtual_root(path_of(&instance));
            let Some(&key) = path.first() else { continue };

            if ctx.top_level.contains(&key) && !valid.contains(path) {
                continue;
            }

            projects.entry(key).or_default().push((project.name.clone(), instance));
        }
    }

    projects
        .into_iter()
        .filter_map(|(key, mut instances)| {
            instances.sort_by(|(_, a), (_, b)| path_of(a).cmp(path_of(b)));
            let name = ctx.project_name(&key, &instances.first()?.0).to_owned();
            Some(ProjectInstances { name, paths: instances.into_iter().map(|(_, i)| i).collect() })
        })
        .collect()
}

/// As KiCad's `saveSymbol`.
fn normalize_symbol(symbol: &mut PlacedSymbol, ordinal: Option<&InstancePath>, ctx: &Context) {
    let has_instances = symbol.instances.iter().any(|project| !project.paths.is_empty());

    // The ordinal path's instance, or (for a sheet outside the hierarchy) the first; failing
    // those, the reference prefix and unit 1.
    let ordinal_instance: Option<&SymbolInstance> = {
        let mut all = symbol.instances.iter().flat_map(|project| &project.paths);

        match ordinal {
            Some(path) => all.find(|instance| strip_virtual_root(&instance.path) == path.0),
            None => all.next(),
        }
    };

    let (reference, unit) = match ordinal_instance {
        Some(instance) => (instance.reference.clone(), instance.unit),
        None => (reference_prefix(symbol.reference().unwrap_or_default()), 1),
    };

    if has_instances && let Some(field) = symbol.property_mut("Reference") {
        field.value = reference;
    }

    symbol.unit = unit;
    symbol.instances =
        group_by_project(std::mem::take(&mut symbol.instances), |i| &i.path, &ctx.hierarchy, ctx);
}

/// As KiCad's `saveSheet`: unlike the others, sheet instances keep their order and paths as
/// written, and are grouped by runs with the same first step.
fn normalize_sheet(sheet: &mut Sheet, ctx: &Context) {
    let mut projects: Vec<ProjectInstances<_>> = Vec::new();
    let mut last_key: Option<Uuid> = None;

    for project in std::mem::take(&mut sheet.instances) {
        for instance in project.paths {
            // Grouped by the first sheet after any virtual root, as KiCad's paths in memory
            // leave that out; the paths themselves are kept as written.
            let stripped = strip_virtual_root(&instance.path);
            let Some(&key) = stripped.first().or(instance.path.0.first()) else { continue };
            let in_project = ctx.in_project(&instance.path);

            if in_project && !ctx.parents.contains(stripped) {
                continue;
            }

            if last_key != Some(key) {
                let name = if in_project { ctx.project_name.clone() } else { project.name.clone() };
                projects.push(ProjectInstances { name, paths: Vec::new() });
                last_key = Some(key);
            }

            if let Some(group) = projects.last_mut() {
                group.paths.push(instance);
            }
        }
    }

    sheet.instances = projects;
}

/// As KiCad's `saveRuleArea`.
fn normalize_rule_area(area: &mut RuleArea, ctx: &Context) {
    area.instances =
        group_by_project(std::mem::take(&mut area.instances), |i| &i.path, &ctx.hierarchy, ctx);
}
