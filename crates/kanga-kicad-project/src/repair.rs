//! KiCad's repairs when it opens a project.

use {
    crate::{
        Project, SheetPath,
        hierarchy::{path_memory, strip_virtual_root},
    },
    kanga_kicad_common::{Budget, Loan, OverBudget, Uuid},
    kanga_kicad_schematic::{
        InstancePath, Item, LegacySymbolInstance, PageInstance, PlacedSymbol, ProjectInstances,
        SheetInstance, SymbolInstance, Variant,
    },
    std::collections::{BTreeMap, BTreeSet},
};

/// Before this version, the root schematic held every symbol's references in `symbol_instances`,
/// and its paths left out the root sheet.
const SYMBOL_INSTANCES_IN_SYMBOLS: u32 = 20221002;

/// Before this version, the root schematic held every sheet's page number in `sheet_instances`.
const SHEET_INSTANCES_IN_SHEETS: u32 = 20221110;

impl Project {
    /// Applies the repairs KiCad makes when it opens a project (in `OpenProjectFiles`, and
    /// `EESCHEMA_HELPERS::LoadSchematic` for the command line). [`load`](Self::load) does this;
    /// call it again after changing the hierarchy if KiCad's view of the result is wanted.
    ///
    /// - A UUID repeated within a schematic is made unique, as KiCad's parser does
    ///   ([`make_uuids_unique`](kanga_kicad_schematic::Schematic::make_uuids_unique)). A sheet
    ///   whose UUID changes gets new instance paths, so its symbols and subsheets get instances
    ///   as below.
    /// - In projects from before KiCad 7, the references and page numbers that each root
    ///   schematic lists for its whole hierarchy are moved to the symbols and sheets they belong
    ///   to.
    /// - Every placed symbol gets an instance for each use of its sheet, copied from one it has
    ///   (preferring this project's) or else from its `Reference` field and unit.
    /// - Instances recorded for this project (by name) that are not for a use of the sheet the
    ///   item is on are dropped.
    /// - If no sheet has a page number, the pages are numbered from 1 in hierarchy order;
    ///   otherwise sheets without a number, or repeating an earlier sheet's, get the lowest
    ///   unused one. Top-level sheets using the same file share its page number.
    ///
    /// The hierarchy is then rebuilt.
    pub fn repair(&mut self) {
        // More than fits in memory, so it cannot fail.
        let _ = self.repair_within(u64::MAX, &Budget::unlimited());
    }

    /// Does what [`repair`](Self::repair) does, but stops if what it copies to the uses of sheets
    /// is more than `max_bytes`. This leaves out what a sheet had for each of its uses before.
    ///
    /// It also stops if there is not enough `memory`, which counts everything that is made, with
    /// the room that lists and maps have.
    pub(crate) fn repair_within(
        &mut self,
        max_bytes: u64,
        memory: &Budget,
    ) -> Result<(), OverBudget> {
        let budget = &Budgets { bytes: Budget::new(max_bytes), memory };

        for schematic in self.schematics.values_mut() {
            schematic.make_uuids_unique();
        }

        self.migrate_legacy_instances(budget)?;
        self.rebuild_hierarchy_within(memory)?;
        self.add_missing_symbol_instances(budget)?;
        self.prune_project_instances();
        self.repair_page_numbers(budget)?;
        self.rebuild_hierarchy_within(memory)
    }

    /// `SCH_SHEET_LIST::UpdateSymbolInstanceData` and `UpdateSheetInstanceData`, for each
    /// top-level sheet that loaded, within its own hierarchy.
    ///
    /// KiCad migrates only the first top-level sheet's lists, and matches them by the file's
    /// UUID rather than the sheet's, so a later root's, or one the project file gives another
    /// UUID, would lose its references, units, and page numbers.
    fn migrate_legacy_instances(&mut self, budget: &Budgets<'_>) -> Result<(), OverBudget> {
        let recorded = self.file.top_level_sheets();
        let roots: Vec<(String, Uuid)> = (0..self.top_level.len())
            .filter_map(|i| self.top_level_sheet(i, &recorded))
            .map(|sheet| (sheet.filename, sheet.uuid))
            .collect();

        let mut legacy_symbols: BTreeMap<InstancePath, LegacySymbolInstance> = BTreeMap::new();
        let mut legacy_pages: BTreeMap<InstancePath, String> = BTreeMap::new();

        for (file, root_uuid) in &roots {
            let Some(root) = self.schematics.get(file) else { continue };
            let version = root.version;
            let with_root = |path: &InstancePath| {
                let mut full = vec![*root_uuid];
                full.extend_from_slice(&path.0);
                InstancePath(full)
            };

            if version < SYMBOL_INSTANCES_IN_SYMBOLS {
                for instance in root.symbol_instances.iter().flatten() {
                    let texts = [&instance.value, &instance.footprint].map(text_len);
                    budget.memory.spend_all([
                        ENTRY * size_of::<(InstancePath, LegacySymbolInstance)>(),
                        2 * path_memory(&instance.path) + size_of::<Uuid>(),
                        instance.reference.len(),
                        texts.iter().sum(),
                    ])?;
                    legacy_symbols.entry(with_root(&instance.path)).or_insert(instance.clone());
                }
            }

            if version < SHEET_INSTANCES_IN_SHEETS {
                for instance in root.sheet_instances.iter().flatten() {
                    budget.memory.spend_all([
                        ENTRY * size_of::<(InstancePath, String)>(),
                        path_memory(&instance.path) + size_of::<Uuid>(),
                        instance.page.len(),
                    ])?;
                    // Before 20221002 the paths leave out the root. An empty path is the root's
                    // own page in any version; KiCad loses it for files from 20221002 to
                    // 20221109, and keeping it also leaves a second repair with nothing to
                    // change. Otherwise the path starts with the file's UUID, which stands for
                    // the root sheet.
                    let path = if version < SYMBOL_INSTANCES_IN_SYMBOLS || instance.path.is_empty()
                    {
                        with_root(&instance.path)
                    } else {
                        let mut path = instance.path.clone();

                        if let Some(first) = path.0.first_mut()
                            && *first == root.uuid
                        {
                            *first = *root_uuid;
                        }

                        path
                    };

                    legacy_pages.entry(path).or_insert_with(|| instance.page.clone());
                }
            }
        }

        // The lists are consumed once every root sharing their file has read them.
        for (file, _) in &roots {
            let Some(root) = self.schematics.get_mut(file) else { continue };

            if root.version < SYMBOL_INSTANCES_IN_SYMBOLS {
                root.symbol_instances = None;
            }

            if root.version < SHEET_INSTANCES_IN_SHEETS {
                root.sheet_instances = None;
            }
        }

        if legacy_symbols.is_empty() && legacy_pages.is_empty() {
            return Ok(());
        }

        self.rebuild_hierarchy_within(budget.memory)?;
        budget.memory.spend_all(self.hierarchy.iter().map(SheetPath::memory))?;
        let hierarchy = self.hierarchy.clone();

        if !legacy_symbols.is_empty() {
            for (file, paths) in paths_by_file(&hierarchy) {
                let Some(schematic) = self.schematics.get_mut(file) else { continue };
                let symbols = schematic.items.iter_mut().filter_map(|item| match item {
                    Item::Symbol(symbol) => Some(symbol),
                    _ => None,
                });

                for symbol in symbols {
                    add_legacy_instances(symbol, &paths, &legacy_symbols, &self.name, budget)?;
                }
            }
        }

        // Top-level sheets with the same file share its page: how many there are, and how long the
        // longest page is that was spent for them.
        let mut root_files: BTreeMap<&str, (usize, usize)> = BTreeMap::new();

        for root in hierarchy.iter().filter(|path| path.path.0.len() == 1) {
            root_files.entry(&root.file).or_default().0 += 1;
        }

        for sheet_path in &hierarchy {
            let Some(page) = legacy_pages.get(&sheet_path.path) else { continue };

            if sheet_path.path.0.len() > 1 {
                budget.bytes.spend(page.len())?;
            } else if let Some((uses, longest)) = root_files.get_mut(sheet_path.file.as_str()) {
                budget.bytes.spend(page.len().saturating_sub(*longest).saturating_mul(*uses))?;
                *longest = page.len().max(*longest);
            }

            budget.memory.spend(page.len())?;
            self.set_page(sheet_path, page.clone(), budget)?;
        }

        Ok(())
    }

    /// `SCH_SHEET_LIST::CheckForMissingSymbolInstances`.
    fn add_missing_symbol_instances(&mut self, budget: &Budgets<'_>) -> Result<(), OverBudget> {
        for (file, paths) in paths_by_file(&self.hierarchy) {
            let Some(schematic) = self.schematics.get_mut(file) else { continue };

            for item in &mut schematic.items {
                let Item::Symbol(symbol) = item else { continue };
                add_missing_instances(symbol, &paths, &self.name, budget)?;
            }
        }

        Ok(())
    }

    /// `SCH_SCREEN::PruneOrphanedSymbolInstances` and `PruneOrphanedSheetInstances`.
    fn prune_project_instances(&mut self) {
        let mut uses: BTreeMap<&str, BTreeSet<&[Uuid]>> = BTreeMap::new();

        for sheet_path in &self.hierarchy {
            uses.entry(&sheet_path.file).or_default().insert(&sheet_path.path.0);
        }

        for (file, schematic) in &mut self.schematics {
            let valid = uses.get(file.as_str());
            let keep = |name: &str, path: &InstancePath| {
                name != self.name || valid.is_some_and(|v| v.contains(strip_virtual_root(path)))
            };

            for item in &mut schematic.items {
                match item {
                    Item::Symbol(symbol) => prune(&mut symbol.instances, |p, i| keep(p, &i.path)),
                    Item::Sheet(sheet) => prune(&mut sheet.instances, |p, i| keep(p, &i.path)),
                    _ => {}
                }
            }
        }
    }

    /// `SCH_SHEET_LIST::SetInitialPageNumbers` and `RepairPageNumbers`.
    ///
    /// Top-level sheets using the same file keep their page in that file, so they share one
    /// page number: only the first in page order is numbered. (KiCad numbers each, but writes
    /// the file once, so the numbers change each time the project is opened and saved.)
    fn repair_page_numbers(&mut self, budget: &Budgets<'_>) -> Result<(), OverBudget> {
        budget.memory.spend_all(self.hierarchy.iter().map(SheetPath::memory))?;
        let mut root_files = BTreeSet::new();
        let hierarchy: Vec<SheetPath> = self
            .hierarchy
            .iter()
            .filter(|path| path.path.0.len() != 1 || root_files.insert(path.file.as_str()))
            .cloned()
            .collect();

        if hierarchy.iter().all(|path| path.page.is_empty()) {
            for (i, path) in hierarchy.iter().enumerate() {
                self.set_page(path, (i + 1).to_string(), budget)?;
            }

            return Ok(());
        }

        let reserved: BTreeSet<&str> =
            hierarchy.iter().map(|path| path.page.as_str()).filter(|p| !p.is_empty()).collect();
        let mut assigned: BTreeSet<String> = BTreeSet::new();
        let mut next: u64 = 1;

        for path in &hierarchy {
            if !path.page.is_empty() && assigned.insert(path.page.clone()) {
                continue;
            }

            while reserved.contains(next.to_string().as_str())
                || assigned.contains(&next.to_string())
            {
                next += 1;
            }

            let page = next.to_string();
            assigned.insert(page.clone());
            self.set_page(path, page, budget)?;
            next += 1;
        }

        Ok(())
    }

    /// Sets the page number of a use of a sheet (`SCH_SHEET_PATH::SetPageNumber`): on a
    /// top-level sheet, in its schematic's `sheet_instances`; otherwise on the sheet in the
    /// parent schematic, adding an instance for the parent's path if there is none.
    fn set_page(
        &mut self,
        sheet_path: &SheetPath,
        page: String,
        budget: &Budgets<'_>,
    ) -> Result<(), OverBudget> {
        let Some((&uuid, parent)) = sheet_path.path.0.split_last() else { return Ok(()) };

        // One is added to a list, for one, or in a list of its own.
        type Added = (ProjectInstances<SheetInstance>, SheetInstance);
        budget.memory.spend_all([
            FIRST * size_of::<Added>(),
            path_memory(&sheet_path.path),
            self.name.len(),
        ])?;

        if parent.is_empty() {
            let Some(schematic) = self.schematics.get_mut(&sheet_path.file) else { return Ok(()) };
            let instances = schematic.sheet_instances.get_or_insert_with(Vec::new);

            match instances.iter_mut().find(|instance| instance.path.is_empty()) {
                Some(instance) => instance.page = page,
                None => instances.push(PageInstance { path: InstancePath::default(), page }),
            }

            return Ok(());
        }

        let parent = InstancePath(parent.to_vec());
        let Some(parent_file) =
            self.hierarchy.iter().find(|p| p.path == parent).map(|p| p.file.clone())
        else {
            return Ok(());
        };
        let Some(schematic) = self.schematics.get_mut(&parent_file) else { return Ok(()) };
        let Some(sheet) = schematic.items.iter_mut().find_map(|item| match item {
            Item::Sheet(sheet) if sheet.uuid == uuid => Some(sheet),
            _ => None,
        }) else {
            return Ok(());
        };

        let mut instances = sheet.instances.iter_mut().flat_map(|p| &mut p.paths);

        match instances.find(|i| strip_virtual_root(&i.path) == parent.0) {
            Some(instance) => instance.page = page,
            None => {
                budget.bytes.spend(path_memory(&parent) + self.name.len())?;
                sheet.instances.push(ProjectInstances {
                    name: self.name.clone(),
                    paths: vec![SheetInstance { path: parent, page, variants: BTreeMap::new() }],
                });
            }
        }

        Ok(())
    }
}

/// What repairs can use up.
struct Budgets<'a> {
    /// What is copied to the uses of sheets, as if it was in their files.
    bytes: Budget,

    /// The memory of all that is made.
    memory: &'a Budget,
}

/// How many things a list or a map has room for, at the most, for each that is in it.
const ENTRY: usize = 3;

/// How many things a list has room for as soon as there is one in it.
const FIRST: usize = 4;

/// How many things a map or a set has room for as soon as there is one in it.
const NODE: usize = 12;

/// How much memory a set of these paths takes.
fn paths_memory<'a>(paths: impl Iterator<Item = &'a InstancePath>) -> usize {
    let each = |path| ENTRY * size_of::<InstancePath>() + path_memory(path);
    NODE * size_of::<InstancePath>() + paths.map(each).sum::<usize>()
}

/// How much memory a copy of `variants` takes.
fn variants_memory(variants: &BTreeMap<String, Variant>) -> usize {
    if variants.is_empty() {
        return 0;
    }

    let of_one = |(name, variant): (&String, &Variant)| {
        let fields = variant
            .fields
            .iter()
            .map(|(name, value)| ENTRY * size_of::<(String, String)>() + name.len() + value.len());
        let map = &variant.pin_map_override;
        let edits =
            map.edits.iter().map(|(a, b)| size_of::<(String, String)>() + a.len() + b.len());
        ENTRY * size_of::<(String, Variant)>()
            + if variant.fields.is_empty() { 0 } else { NODE * size_of::<(String, String)>() }
            + name.len()
            + fields.sum::<usize>()
            + text_len(&variant.symbol_override)
            + map.map.len()
            + edits.sum::<usize>()
    };

    NODE * size_of::<(String, Variant)>() + variants.iter().map(of_one).sum::<usize>()
}

fn text_len(text: &Option<String>) -> usize {
    text.as_ref().map_or(0, String::len)
}

/// The paths of the uses of each file, in the order of the hierarchy.
fn paths_by_file(hierarchy: &[SheetPath]) -> BTreeMap<&str, Vec<&InstancePath>> {
    let mut paths: BTreeMap<&str, Vec<&InstancePath>> = BTreeMap::new();

    for sheet_path in hierarchy {
        paths.entry(&sheet_path.file).or_default().push(&sheet_path.path);
    }

    paths
}

/// Gives `symbol` the instances in `legacy` for the uses of its sheet at `paths`.
fn add_legacy_instances(
    symbol: &mut PlacedSymbol,
    paths: &[&InstancePath],
    legacy: &BTreeMap<InstancePath, LegacySymbolInstance>,
    name: &str,
    budget: &Budgets<'_>,
) -> Result<(), OverBudget> {
    let _loan = budget.memory.lend(2 * size_of_val(paths))?;
    let entries: Vec<(&InstancePath, &LegacySymbolInstance)> = paths
        .iter()
        .filter_map(|&path| {
            let mut key = path.clone();
            key.0.push(symbol.uuid);
            Some((path, legacy.get(&key)?))
        })
        .collect();

    if entries.is_empty() {
        return Ok(());
    }

    // These are in the root's file so far, but every use of the symbol will have them.
    let longest = |text: fn(&LegacySymbolInstance) -> Option<&String>| {
        entries.iter().filter_map(|(_, entry)| text(entry)).map(String::len).max().unwrap_or(0)
    };
    let bytes = longest(|entry| Some(&entry.reference))
        + longest(|entry| entry.value.as_ref())
        + longest(|entry| entry.footprint.as_ref());
    budget.bytes.spend(bytes.saturating_mul(paths.len()))?;

    let mut added = AddedInstances::new(&symbol.instances, budget)?;

    for (path, entry) in entries {
        let texts = [&entry.value, &entry.footprint].map(text_len);
        budget.memory.spend_all([2 * entry.reference.len(), texts.iter().sum()])?;

        let instance = SymbolInstance {
            path: path.clone(),
            reference: entry.reference.clone(),
            unit: entry.unit,
            variants: BTreeMap::new(),
        };
        added.add(&mut symbol.instances, instance, name, budget)?;

        let fields = [
            ("Reference", Some(&entry.reference)),
            ("Value", entry.value.as_ref()),
            ("Footprint", entry.footprint.as_ref()),
        ];

        for (name, value) in fields {
            if let Some(value) = value.filter(|v| !v.is_empty())
                && let Some(field) = symbol.property_mut(name)
            {
                field.value = value.clone();
            }
        }
    }

    Ok(())
}

/// Gives `symbol` an instance for each use of its sheet at `paths` that it has none for.
fn add_missing_instances(
    symbol: &mut PlacedSymbol,
    paths: &[&InstancePath],
    name: &str,
    budget: &Budgets<'_>,
) -> Result<(), OverBudget> {
    let instances = symbol.instances.iter().flat_map(|project| &project.paths);
    let known = instances.clone().map(|instance| &instance.path);
    let _loan = budget.memory.lend(paths_memory(known.chain(paths.iter().copied())))?;
    let mut present: BTreeSet<Vec<Uuid>> =
        instances.map(|instance| strip_virtual_root(&instance.path).to_vec()).collect();
    let mut added = AddedInstances::new(&symbol.instances, budget)?;

    for &path in paths {
        if present.contains(&path.0) {
            continue;
        }

        let first = |own: bool| {
            let mut projects = symbol.instances.iter().filter(|p| !own || p.name == name);
            projects.find_map(|project| project.paths.first())
        };

        let mut instance = match first(true).or_else(|| first(false)) {
            Some(instance) => {
                budget.memory.spend_all([
                    path_memory(&instance.path),
                    instance.reference.len(),
                    variants_memory(&instance.variants),
                ])?;
                instance.clone()
            }
            None => {
                let reference = symbol.reference().unwrap_or_default();
                budget.memory.spend(reference.len())?;
                SymbolInstance {
                    reference: reference.to_owned(),
                    unit: symbol.unit,
                    ..SymbolInstance::default()
                }
            }
        };

        instance.path = path.clone();
        present.insert(strip_virtual_root(path).to_vec());
        added.add(&mut symbol.instances, instance, name, budget)?;
    }

    Ok(())
}

/// Adds instances to a symbol (`SCH_SYMBOL::AddHierarchicalReference`). It keeps track of their
/// paths, since a symbol can have very many.
struct AddedInstances<'a> {
    paths: BTreeSet<InstancePath>,
    _loan: Loan<'a>,
}

impl<'a> AddedInstances<'a> {
    /// For a symbol with these instances.
    fn new(
        projects: &[ProjectInstances<SymbolInstance>],
        budget: &Budgets<'a>,
    ) -> Result<Self, OverBudget> {
        let paths = projects.iter().flat_map(|project| &project.paths).map(|i| &i.path);
        let _loan = budget.memory.lend(paths_memory(paths.clone()))?;
        Ok(Self { paths: paths.cloned().collect(), _loan })
    }

    /// Adds `instance` under project `name`, replacing any instance with the same path, and drops
    /// projects without instances. Its path and name are spent, but its texts have to be before.
    fn add(
        &mut self,
        projects: &mut Vec<ProjectInstances<SymbolInstance>>,
        instance: SymbolInstance,
        name: &str,
        budget: &Budgets<'_>,
    ) -> Result<(), OverBudget> {
        // In a list, which can be one for each project, and in the set.
        budget.memory.spend_all([
            FIRST * size_of::<SymbolInstance>(),
            ENTRY * size_of::<InstancePath>(),
            2 * path_memory(&instance.path),
        ])?;

        if self.paths.insert(instance.path.clone()) {
            budget.bytes.spend(path_memory(&instance.path))?;
        } else {
            prune(projects, |_, existing| existing.path != instance.path);
        }

        projects.retain(|project| !project.paths.is_empty());

        match projects.last_mut() {
            Some(last) if last.name == name => last.paths.push(instance),
            _ => {
                budget.bytes.spend(name.len())?;
                let project = FIRST * size_of::<ProjectInstances<SymbolInstance>>();
                budget.memory.spend(project + size_of_val(projects.as_slice()) + name.len())?;
                projects.push(ProjectInstances { name: name.to_owned(), paths: vec![instance] });
            }
        }

        Ok(())
    }
}

/// Keeps the instances for which `keep(project name, instance)` holds, and drops emptied projects.
fn prune<T>(projects: &mut Vec<ProjectInstances<T>>, keep: impl Fn(&str, &T) -> bool) {
    for ProjectInstances { name, paths } in projects.iter_mut() {
        paths.retain(|instance| keep(name, instance));
    }

    projects.retain(|project| !project.paths.is_empty());
}
