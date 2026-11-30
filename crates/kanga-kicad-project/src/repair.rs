//! KiCad's repairs when it opens a project.

use {
    crate::{Project, SheetPath, hierarchy::strip_virtual_root},
    kanga_kicad_schematic::{
        InstancePath, Item, PageInstance, ProjectInstances, SheetInstance, SymbolInstance,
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
    /// - In projects from before KiCad 7, the references and page numbers that the root schematic
    ///   lists for the whole hierarchy are moved to the symbols and sheets they belong to.
    /// - Every placed symbol gets an instance for each use of its sheet, copied from one it has
    ///   (preferring this project's) or else from its `Reference` field and unit.
    /// - Instances recorded for this project (by name) that are not for a use of the sheet the
    ///   item is on are dropped.
    /// - If no sheet has a page number, the pages are numbered from 1 in hierarchy order;
    ///   otherwise sheets without a number, or repeating an earlier sheet's, get the lowest
    ///   unused one.
    ///
    /// The hierarchy is then rebuilt.
    pub fn repair(&mut self) {
        self.migrate_legacy_instances();
        self.rebuild_hierarchy();
        self.add_missing_symbol_instances();
        self.prune_project_instances();
        self.repair_page_numbers();
        self.rebuild_hierarchy();
    }

    /// `SCH_SHEET_LIST::UpdateSymbolInstanceData` and `UpdateSheetInstanceData`, for the root
    /// schematic (the first top-level sheet).
    fn migrate_legacy_instances(&mut self) {
        let Some(root_file) = self.top_level.first() else { return };
        let Some(root) = self.schematics.get_mut(root_file) else { return };
        let (version, root_uuid) = (root.version, root.uuid);

        let with_root = |path: &InstancePath| {
            let mut full = vec![root_uuid];
            full.extend_from_slice(&path.0);
            InstancePath(full)
        };

        let legacy_symbols =
            if version < SYMBOL_INSTANCES_IN_SYMBOLS { root.symbol_instances.take() } else { None };

        let legacy_pages: Vec<PageInstance> = if version < SHEET_INSTANCES_IN_SHEETS {
            root.sheet_instances
                .take()
                .unwrap_or_default()
                .into_iter()
                .map(|mut instance| {
                    // Before 20221002 the paths leave out the root. An empty path is the root's
                    // own page in any version; KiCad loses it for files from 20221002 to 20221109,
                    // and keeping it also leaves a second repair with nothing to change.
                    if version < SYMBOL_INSTANCES_IN_SYMBOLS || instance.path.is_empty() {
                        instance.path = with_root(&instance.path);
                    }
                    instance
                })
                .collect()
        } else {
            Vec::new()
        };

        if legacy_symbols.is_none() && legacy_pages.is_empty() {
            return;
        }

        self.rebuild_hierarchy();
        let hierarchy = self.hierarchy.clone();

        if let Some(legacy) = legacy_symbols {
            let legacy: BTreeMap<InstancePath, _> =
                legacy.into_iter().map(|instance| (with_root(&instance.path), instance)).collect();

            for sheet_path in &hierarchy {
                let Some(schematic) = self.schematics.get_mut(&sheet_path.file) else { continue };

                for item in &mut schematic.items {
                    let Item::Symbol(symbol) = item else { continue };
                    let mut key = sheet_path.path.clone();
                    key.0.push(symbol.uuid);
                    let Some(entry) = legacy.get(&key) else { continue };

                    let instance = SymbolInstance {
                        path: sheet_path.path.clone(),
                        reference: entry.reference.clone(),
                        unit: entry.unit,
                        variants: BTreeMap::new(),
                    };
                    add_symbol_instance(&mut symbol.instances, instance, &self.name);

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
            }
        }

        for sheet_path in &hierarchy {
            if let Some(entry) = legacy_pages.iter().find(|entry| entry.path == sheet_path.path) {
                self.set_page(sheet_path, entry.page.clone());
            }
        }
    }

    /// `SCH_SHEET_LIST::CheckForMissingSymbolInstances`.
    fn add_missing_symbol_instances(&mut self) {
        for sheet_path in &self.hierarchy {
            let Some(schematic) = self.schematics.get_mut(&sheet_path.file) else { continue };

            for item in &mut schematic.items {
                let Item::Symbol(symbol) = item else { continue };
                let all = || {
                    symbol
                        .instances
                        .iter()
                        .flat_map(|project| project.paths.iter().map(move |i| (project, i)))
                };

                if all().any(|(_, instance)| strip_virtual_root(&instance.path) == sheet_path.path)
                {
                    continue;
                }

                let source =
                    all().find(|(project, _)| project.name == self.name).or_else(|| all().next());

                let mut instance = match source {
                    Some((_, instance)) => instance.clone(),
                    None => SymbolInstance {
                        reference: symbol.reference().unwrap_or_default().to_owned(),
                        unit: symbol.unit,
                        ..SymbolInstance::default()
                    },
                };

                instance.path = sheet_path.path.clone();
                add_symbol_instance(&mut symbol.instances, instance, &self.name);
            }
        }
    }

    /// `SCH_SCREEN::PruneOrphanedSymbolInstances` and `PruneOrphanedSheetInstances`.
    fn prune_project_instances(&mut self) {
        let mut uses: BTreeMap<&str, BTreeSet<&InstancePath>> = BTreeMap::new();

        for sheet_path in &self.hierarchy {
            uses.entry(&sheet_path.file).or_default().insert(&sheet_path.path);
        }

        for (file, schematic) in &mut self.schematics {
            let valid = uses.get(file.as_str());
            let keep = |name: &str, path: &InstancePath| {
                name != self.name || valid.is_some_and(|v| v.contains(&strip_virtual_root(path)))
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
    fn repair_page_numbers(&mut self) {
        let hierarchy = self.hierarchy.clone();

        if hierarchy.iter().all(|path| path.page.is_empty()) {
            for (i, path) in hierarchy.iter().enumerate() {
                self.set_page(path, (i + 1).to_string());
            }

            return;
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
            self.set_page(path, page);
            next += 1;
        }
    }

    /// Sets the page number of a use of a sheet (`SCH_SHEET_PATH::SetPageNumber`): on a
    /// top-level sheet, in its schematic's `sheet_instances`; otherwise on the sheet in the
    /// parent schematic, adding an instance for the parent's path if there is none.
    fn set_page(&mut self, sheet_path: &SheetPath, page: String) {
        let Some((&uuid, parent)) = sheet_path.path.0.split_last() else { return };

        if parent.is_empty() {
            let Some(schematic) = self.schematics.get_mut(&sheet_path.file) else { return };
            let instances = schematic.sheet_instances.get_or_insert_with(Vec::new);

            match instances.iter_mut().find(|instance| instance.path.is_empty()) {
                Some(instance) => instance.page = page,
                None => instances.push(PageInstance { path: InstancePath::default(), page }),
            }

            return;
        }

        let parent = InstancePath(parent.to_vec());
        let Some(parent_file) =
            self.hierarchy.iter().find(|p| p.path == parent).map(|p| p.file.clone())
        else {
            return;
        };
        let Some(schematic) = self.schematics.get_mut(&parent_file) else { return };
        let Some(sheet) = schematic.items.iter_mut().find_map(|item| match item {
            Item::Sheet(sheet) if sheet.uuid == uuid => Some(sheet),
            _ => None,
        }) else {
            return;
        };

        let mut instances = sheet.instances.iter_mut().flat_map(|p| &mut p.paths);

        match instances.find(|i| strip_virtual_root(&i.path) == parent) {
            Some(instance) => instance.page = page,
            None => sheet.instances.push(ProjectInstances {
                name: self.name.clone(),
                paths: vec![SheetInstance { path: parent, page, variants: BTreeMap::new() }],
            }),
        }
    }
}

/// Adds `instance` under project `name`, replacing any instance with the same path
/// (`SCH_SYMBOL::AddHierarchicalReference`).
fn add_symbol_instance(
    projects: &mut Vec<ProjectInstances<SymbolInstance>>,
    instance: SymbolInstance,
    name: &str,
) {
    prune(projects, |_, existing| existing.path != instance.path);

    match projects.last_mut() {
        Some(last) if last.name == name => last.paths.push(instance),
        _ => projects.push(ProjectInstances { name: name.to_owned(), paths: vec![instance] }),
    }
}

/// Keeps the instances for which `keep(project name, instance)` holds, and drops emptied projects.
fn prune<T>(projects: &mut Vec<ProjectInstances<T>>, keep: impl Fn(&str, &T) -> bool) {
    for project in projects.iter_mut() {
        let name = project.name.clone();
        project.paths.retain(|instance| keep(&name, instance));
    }

    projects.retain(|project| !project.paths.is_empty());
}
