//! Annotation: giving symbols references, as KiCad's `SCH_EDIT_FRAME::AnnotateSymbols` and
//! `SCH_REFERENCE_LIST::Annotate` do.

use {
    crate::{UsedDesignators, reference::Reference},
    kanga_kicad_common::sort_leniently,
    kanga_kicad_design::Design,
    kanga_kicad_json::Json,
    kanga_kicad_project::{Project, ProjectFile, strip_virtual_root},
    kanga_kicad_schematic::{InstancePath, Item, ProjectInstances, SymbolInstance},
    std::{
        collections::{BTreeMap, BTreeSet, HashSet},
        error::Error,
        fmt,
    },
};

/// Which symbols to annotate.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum Scope {
    /// Every symbol in the design.
    #[default]
    All,

    /// The symbols on one sheet use (an index in [`Design::sheets`]) and, if `recursive`, on the
    /// sheets inside it.
    Sheet {
        /// The sheet use.
        sheet: usize,

        /// Whether the sheets inside it are included.
        recursive: bool,
    },

    /// Particular symbol uses (indices in [`Design::symbols`]), such as a selection.
    Symbols(Vec<usize>),
}

/// The order symbols are numbered in, on each sheet.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum Order {
    /// Left to right, then top to bottom.
    #[default]
    ByX,

    /// Top to bottom, then left to right.
    ByY,
}

/// How numbers are chosen.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Numbering {
    /// The first unused number after `start` (0 numbers from 1).
    FirstFree {
        /// The number numbering starts after.
        start: i64,
    },

    /// The first unused number from the sheet's page number times 100, plus 1 (`R201` on page
    /// 2).
    SheetTimes100,

    /// The first unused number from the sheet's page number times 1000, plus 1.
    SheetTimes1000,
}

impl Default for Numbering {
    fn default() -> Self {
        Self::FirstFree { start: 0 }
    }
}

/// How to annotate.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[non_exhaustive]
pub struct AnnotateOptions {
    /// Which symbols.
    pub scope: Scope,

    /// The order they are numbered in.
    pub order: Order,

    /// How numbers are chosen.
    pub numbering: Numbering,

    /// Whether symbols that already have references are numbered again (otherwise only those
    /// without, ending in `?`, are).
    pub reset: bool,

    /// Whether the units of a symbol with several units may be regrouped into new parts by
    /// position, rather than kept together.
    pub regroup_units: bool,
}

impl AnnotateOptions {
    /// The options saved in the project file (`schematic.annotation.sort_order`,
    /// `schematic.annotation.method`, and `schematic.annotate_start_num`), for every symbol,
    /// keeping existing references. Values out of KiCad's range get its defaults.
    pub fn from_project_file(file: &ProjectFile) -> Self {
        let setting = |path: &[&str], max: i64| {
            file.json
                .pointer(path)
                .and_then(Json::as_i64)
                .filter(|v| (0..=max).contains(v))
                .unwrap_or(0)
        };

        let order = match setting(&["schematic", "annotation", "sort_order"], 1) {
            1 => Order::ByY,
            _ => Order::ByX,
        };

        let start = file
            .json
            .pointer(&["schematic", "annotate_start_num"])
            .and_then(Json::as_i64)
            .unwrap_or(0);

        let numbering = match setting(&["schematic", "annotation", "method"], 2) {
            1 => Numbering::SheetTimes100,
            2 => Numbering::SheetTimes1000,
            _ => Numbering::FirstFree { start },
        };

        Self { order, numbering, ..Self::default() }
    }

    /// These options with `scope`.
    pub fn scope(mut self, scope: Scope) -> Self {
        self.scope = scope;
        self
    }

    /// These options numbering already annotated symbols again, or not.
    pub fn reset(mut self, reset: bool) -> Self {
        self.reset = reset;
        self
    }

    /// These options with `order`.
    pub fn order(mut self, order: Order) -> Self {
        self.order = order;
        self
    }

    /// These options with `numbering`.
    pub fn numbering(mut self, numbering: Numbering) -> Self {
        self.numbering = numbering;
        self
    }

    /// These options letting units be regrouped, or not.
    pub fn regroup_units(mut self, regroup: bool) -> Self {
        self.regroup_units = regroup;
        self
    }
}

/// Why a design could not be annotated.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum AnnotateError {
    /// The project annotates reused sheets with suffixes
    /// (`schematic.annotation.reused_sheet_suffixes`), which is not supported.
    ReusedSheetSuffixes,

    /// The project's `schematic.used_designators` cannot be read.
    InvalidUsedDesignators,

    /// No number up to KiCad's limit (2147483647) is free for references starting `prefix`.
    NumbersExhausted {
        /// The references' letters.
        prefix: String,
    },
}

impl fmt::Display for AnnotateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ReusedSheetSuffixes => {
                write!(f, "annotating reused sheets with reference suffixes is not supported")
            }
            Self::InvalidUsedDesignators => write!(f, "the project's used designators are invalid"),
            Self::NumbersExhausted { prefix } => write!(f, "no free number is left for {prefix}"),
        }
    }
}

impl Error for AnnotateError {}

/// A symbol use whose reference annotation changes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Change {
    /// The symbol use (an index in [`Design::symbols`]).
    pub symbol: usize,

    /// The sheet use's path, which the symbol's instance is keyed by.
    pub sheet_path: InstancePath,

    /// The symbol's UUID.
    pub uuid: kanga_kicad_common::Uuid,

    /// The reference to record (without unit or sheet suffix), such as `R12` or `U?`.
    pub reference: String,

    /// The unit to record.
    pub unit: i32,

    /// The reference shown before, with unit and suffix, if the symbol was annotated.
    pub old_display: Option<String>,

    /// The reference shown after, with unit and suffix.
    pub new_display: String,

    /// The symbol's value, for messages.
    pub value: String,

    /// The unit's name, for a symbol with several units.
    pub unit_name: Option<String>,
}

/// KiCad's report line: `Annotated 10k as R1.` or `Updated TL072 (unit B) from U3B to U1B.`
impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let what = match &self.unit_name {
            Some(unit) => format!("{} (unit {unit})", self.value),
            None => self.value.clone(),
        };

        match &self.old_display {
            Some(old) => write!(f, "Updated {what} from {old} to {}.", self.new_display),
            None => write!(f, "Annotated {what} as {}.", self.new_display),
        }
    }
}

/// The result of annotating: the references that change, and the project's record of
/// references handed out.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Annotation {
    /// The symbol uses whose references change, in the order annotated.
    pub changes: Vec<Change>,

    /// The references handed out, including those just given (`schematic.used_designators`).
    pub used_designators: UsedDesignators,
}

impl Annotation {
    /// Records the changes in `project`: each symbol's instance for its sheet use gets its new
    /// reference and unit (and the symbol shows that unit), and the project file the references
    /// handed out. Call [`Project::normalize`] before saving to update `Reference` fields as
    /// KiCad does.
    pub fn apply(&self, project: &mut Project) {
        let name = project.name.clone();
        let hierarchy = project.hierarchy.clone();

        for change in &self.changes {
            let Some(file) =
                hierarchy.iter().find(|s| s.path == change.sheet_path).map(|s| &s.file)
            else {
                continue;
            };
            let Some(schematic) = project.schematics.get_mut(file) else { continue };

            for item in &mut schematic.items {
                let Item::Symbol(symbol) = item else { continue };

                if symbol.uuid != change.uuid {
                    continue;
                }

                symbol.unit = change.unit;

                // The instance the design read: this project's, else any for the path (as
                // after the project was renamed).
                let matches =
                    |i: &SymbolInstance| strip_virtual_root(&i.path) == change.sheet_path.0;
                let own = symbol
                    .instances
                    .iter()
                    .position(|p| p.name == name && p.paths.iter().any(matches))
                    .or_else(|| symbol.instances.iter().position(|p| p.paths.iter().any(matches)));

                if let Some(instance) =
                    own.and_then(|at| symbol.instances[at].paths.iter_mut().find(|i| matches(i)))
                {
                    instance.reference = change.reference.clone();
                    instance.unit = change.unit;
                    continue;
                }

                let instance = SymbolInstance {
                    path: change.sheet_path.clone(),
                    reference: change.reference.clone(),
                    unit: change.unit,
                    ..SymbolInstance::default()
                };

                match symbol.instances.iter_mut().find(|p| p.name == name) {
                    Some(project) => project.paths.push(instance),
                    None => symbol
                        .instances
                        .push(ProjectInstances { name: name.clone(), paths: vec![instance] }),
                }
            }
        }

        let used = Json::String(self.used_designators.to_kicad_string());
        project.file.json.set(&["schematic", "used_designators"], used);
    }
}

/// Annotates `design` as KiCad's schematic editor does: symbols in the scope without a
/// reference (or all of them, with [`reset`](AnnotateOptions::reset)) get the first unused
/// number for their letters, in position order; the units of a symbol with several units that
/// share a reference keep sharing one, and unannotated units join a part of the same symbol and
/// value whose unit is free.
///
/// Numbers are chosen by letters alone, as KiCad does outside its reused-sheet suffix mode, so a
/// sheet's `Sheet reference suffix` can make a new reference look like another (`R1` on a sheet
/// with suffix `1` shows as `R11`); [`check_annotation`](crate::check_annotation) reports that.
///
/// References other symbols use are not reused, nor (if the project's
/// `schematic.reuse_designators` is false) any annotation handed out before. Power symbols and
/// symbols whose definition is missing are left alone.
pub fn annotate(
    design: &Design<'_>,
    options: &AnnotateOptions,
) -> Result<Annotation, AnnotateError> {
    let file = &design.project.file;
    let suffixes = file.json.pointer(&["schematic", "annotation", "reused_sheet_suffixes"]);

    if suffixes.and_then(Json::as_bool) == Some(true) {
        return Err(AnnotateError::ReusedSheetSuffixes);
    }

    let mut used =
        match file.json.pointer(&["schematic", "used_designators"]).and_then(Json::as_str) {
            Some(text) => {
                UsedDesignators::parse(text).ok_or(AnnotateError::InvalidUsedDesignators)?
            }
            None => UsedDesignators::default(),
        };
    let reuse = file
        .json
        .pointer(&["schematic", "reuse_designators"])
        .and_then(Json::as_bool)
        .unwrap_or(true);

    let candidates = annotatable(design);
    let in_scope: Vec<usize> = scope_symbols(design, &options.scope, &candidates);
    let scope_set: HashSet<usize> = in_scope.iter().copied().collect();

    let mut locked =
        if options.regroup_units { BTreeMap::new() } else { locked_units(design, &in_scope) };

    if options.reset {
        remove_unit_conflicts(&mut locked);
    }

    let mut references: Vec<Reference> =
        in_scope.iter().map(|&s| Reference::new(design, s)).collect();

    if options.reset {
        for reference in &mut references {
            reference.is_new = true;
        }
    }

    let mut additional: Vec<Reference> = if options.scope == Scope::All {
        Vec::new()
    } else {
        candidates
            .iter()
            .filter(|s| !scope_set.contains(s))
            .map(|&s| Reference::new(design, s))
            .collect()
    };

    // Symbols whose definition is missing are not annotated, but their references are not
    // handed out again. (KiCad leaves them out entirely, and can give their references away.)
    additional.extend(
        (0..design.symbols.len())
            .filter(|&s| {
                let use_ = &design.symbols[s];
                use_.lib_symbol.is_none() && !use_.reference.starts_with('#')
            })
            .map(|s| Reference::new(design, s)),
    );

    for reference in &mut references {
        reference.split();
    }

    sort_by_position(&mut references, options.order);

    let (use_sheet_number, step, start) = match options.numbering {
        Numbering::FirstFree { start } => (false, 0, start),
        Numbering::SheetTimes100 => (true, 100, 0),
        Numbering::SheetTimes1000 => (true, 1000, 0),
    };

    let mut run = Run { references, used: &mut used, reuse };
    run.annotate(use_sheet_number, step, start, &locked, additional)?;

    let changes = run.references.iter().filter_map(|reference| change(design, reference)).collect();

    Ok(Annotation { changes, used_designators: used })
}

/// The symbol uses annotation can touch: those with a definition that are not power symbols or
/// otherwise virtual (KiCad's `SYMBOL_FILTER_NON_POWER`), in hierarchy order.
pub(crate) fn annotatable(design: &Design<'_>) -> Vec<usize> {
    (0..design.symbols.len())
        .filter(|&s| {
            let use_ = &design.symbols[s];
            use_.lib_symbol.is_some() && !use_.is_power() && !use_.reference.starts_with('#')
        })
        .collect()
}

/// The candidates in `scope`.
fn scope_symbols(design: &Design<'_>, scope: &Scope, candidates: &[usize]) -> Vec<usize> {
    match scope {
        Scope::All => candidates.to_vec(),
        Scope::Sheet { sheet, recursive } => {
            let Some(path) = design.sheets.get(*sheet).map(|s| &s.path.path.0) else {
                return Vec::new();
            };

            candidates
                .iter()
                .copied()
                .filter(|&s| {
                    let own = &design.sheets[design.symbols[s].sheet].path.path.0;
                    if *recursive { own.starts_with(path) } else { own == path }
                })
                .collect()
        }
        Scope::Symbols(symbols) => {
            let wanted: BTreeSet<usize> = symbols.iter().copied().collect();
            candidates.iter().copied().filter(|s| wanted.contains(s)).collect()
        }
    }
}

/// The units of symbols with several units that already share a reference, by reference
/// (KiCad's `GetMultiUnitSymbols`), so they are kept together.
fn locked_units(design: &Design<'_>, symbols: &[usize]) -> BTreeMap<String, Vec<Reference>> {
    let mut locked: BTreeMap<String, Vec<Reference>> = BTreeMap::new();

    for &symbol in symbols {
        let use_ = &design.symbols[symbol];

        // Unannotated symbols are never locked; the base reference says which those are, as a
        // sheet suffix may end in `?`. The group's key is the reference with the suffix.
        let base = &use_.base_reference;

        if use_.unit_count() > 1 && !base.ends_with('?') && !base.is_empty() {
            locked.entry(use_.reference.clone()).or_default().push(Reference::new(design, symbol));
        }
    }

    locked
}

/// Drops groups that use a unit twice, which are numbered afresh when resetting.
fn remove_unit_conflicts(locked: &mut BTreeMap<String, Vec<Reference>>) {
    locked.retain(|_, group| {
        let mut seen = BTreeSet::new();
        group.iter().all(|reference| seen.insert(reference.unit))
    });
}

/// KiCad's `sortByXPosition` and `sortByYPosition`: by letters, sheet number, position, then
/// UUID. (Letters compare naturally, which KiCad does not guarantee is a total order, so a sort
/// that tolerates that is used.)
fn sort_by_position(references: &mut [Reference], order: Order) {
    sort_leniently(references, |a, b| {
        let position = match order {
            Order::ByX => a.x.cmp(&b.x).then(a.y.cmp(&b.y)),
            Order::ByY => a.y.cmp(&b.y).then(a.x.cmp(&b.x)),
        };

        a.compare_ref(b)
            .then(a.sheet_number.cmp(&b.sheet_number))
            .then(position)
            .then(a.uuid.cmp(&b.uuid))
    });
}

/// The change annotation makes to a symbol use, if any.
fn change(design: &Design<'_>, reference: &Reference) -> Option<Change> {
    let use_ = &design.symbols[reference.symbol];
    let sheet = &design.sheets[use_.sheet];
    let written = reference.written();

    // A symbol with several units shows its unit, once it has an instance (as annotation
    // gives it).
    let multi_unit = use_.unit_count() > 1;
    let unit_name = if multi_unit {
        design.unit_name_of(reference.symbol, reference.unit, true)
    } else {
        String::new()
    };

    let new_suffix = if written.ends_with('?') { "" } else { sheet.ref_suffix.as_str() };
    let new_display = format!("{written}{unit_name}{new_suffix}");
    let old_display = use_.is_annotated().then(|| use_.unit_reference.clone());

    if old_display.as_deref() == Some(new_display.as_str())
        || (old_display.is_none() && written == use_.base_reference && reference.unit == use_.unit)
    {
        return None;
    }

    Some(Change {
        symbol: reference.symbol,
        sheet_path: sheet.path.path.clone(),
        uuid: use_.symbol.uuid,
        reference: written,
        unit: reference.unit,
        old_display,
        new_display,
        value: use_.value().to_owned(),
        unit_name: multi_unit.then(|| design.unit_name_of(reference.symbol, reference.unit, false)),
    })
}

/// The state of one annotation (KiCad's `SCH_REFERENCE_LIST` with its tracker).
struct Run<'u> {
    references: Vec<Reference>,
    used: &'u mut UsedDesignators,
    reuse: bool,
}

impl Run<'_> {
    /// KiCad's `SCH_REFERENCE_LIST::Annotate`.
    fn annotate(
        &mut self,
        use_sheet_number: bool,
        step: i64,
        start: i64,
        locked: &BTreeMap<String, Vec<Reference>>,
        additional: Vec<Reference>,
    ) -> Result<(), AnnotateError> {
        if self.references.is_empty() {
            return Ok(());
        }

        let original = self.references.len();

        // Full references already given to units, so a unit is never given one twice.
        let mut in_use: HashSet<String> = HashSet::new();

        for mut reference in additional {
            reference.split();

            if !reference.is_new {
                in_use.insert(reference.full(None));
            }

            // Others are not annotated, even if they lack a reference.
            reference.is_new = false;
            self.references.push(reference);
        }

        let minimum = |r: &Reference| {
            if use_sheet_number {
                r.sheet_number.saturating_mul(step).saturating_add(1)
            } else {
                start.saturating_add(1)
            }
        };

        let mut first = 0;
        let mut min_number = minimum(&self.references[0]);

        for ii in 0..self.references.len() {
            if self.references[ii].done {
                continue;
            }

            let group = locked
                .values()
                .find(|group| group.iter().any(|r| r.same_instance(&self.references[ii])));

            if self.references[first].compare_ref(&self.references[ii]).is_ne()
                || (use_sheet_number
                    && self.references[first].sheet_number != self.references[ii].sheet_number)
            {
                first = ii;
                min_number = minimum(&self.references[ii]);
            }

            // A symbol with one unit.
            if self.references[ii].unit_count <= 1 {
                if self.references[ii].is_new {
                    let number = self.first_unused(ii, min_number, &[])?;
                    self.set_number(ii, number);
                }

                self.references[ii].done = true;
                self.references[ii].is_new = false;
                continue;
            }

            if let Some(group) = group {
                let units = package_units(group, &self.references[ii]);

                if self.references[ii].is_new {
                    let number = self.first_unused(ii, min_number, &units)?;
                    self.set_number(ii, number);
                    self.references[ii].is_new = false;
                    self.references[ii].done = true;
                }

                // The group's other units take the same number.
                for member in group {
                    if member.same_instance(&self.references[ii]) {
                        self.references[ii].unit = member.unit;
                        in_use.insert(self.references[ii].full(None));
                    }

                    if member.compare_value(&self.references[ii]).is_ne()
                        || member.lib_id != self.references[ii].lib_id
                    {
                        continue;
                    }

                    for jj in ii + 1..self.references.len() {
                        if !member.same_instance(&self.references[jj])
                            || self.references[jj].compare_ref(&self.references[ii]).is_ne()
                        {
                            continue;
                        }

                        let candidate = self.references[ii].full(Some(member.unit));

                        if in_use.insert(candidate) {
                            let (number, text) = (
                                self.references[ii].number,
                                self.references[ii].number_text.clone(),
                            );
                            let other = &mut self.references[jj];
                            other.number = number;
                            other.number_text = text;
                            other.is_new = false;
                            other.done = true;
                            break;
                        }
                    }
                }
            } else if self.references[ii].is_new {
                // A unit not yet in any part: the first number where its unit is free.
                let units = [self.references[ii].unit];
                let number = self.first_unused(ii, min_number, &units)?;
                self.set_number(ii, number);
                self.references[ii].is_new = false;
                self.references[ii].done = true;
            }
        }

        self.references.truncate(original);
        Ok(())
    }

    fn set_number(&mut self, index: usize, number: i64) {
        let reference = &mut self.references[index];
        reference.number = number;
        reference.number_text = reference.format_number(number);
    }

    /// KiCad's `FindFirstUnusedReference` and `REFDES_TRACKER::GetNextRefDesForUnits`: the first
    /// number from `min` that no symbol with the same letters uses (and, unless designators may
    /// be reused, that was never handed out), or, if `units` are given, whose parts are of the
    /// same symbol and value and have those units free.
    fn first_unused(
        &mut self,
        index: usize,
        min: i64,
        units: &[i32],
    ) -> Result<i64, AnnotateError> {
        let target = &self.references[index];
        let mut taken: BTreeMap<i64, Vec<usize>> = BTreeMap::new();

        for (at, reference) in self.references.iter().enumerate() {
            if reference.compare_ref(target).is_eq() && !reference.is_new {
                taken.entry(reference.number).or_default().push(at);
            }
        }

        let units: Vec<i32> = units.iter().copied().filter(|u| *u >= 0).collect();
        let prefix = target.prefix.clone();
        let mut candidate = min.max(0);

        // KiCad's numbers are `int`s.
        while let Ok(number) = i32::try_from(candidate) {
            match taken.get(&candidate) {
                None => {
                    let number = number.unsigned_abs();

                    if self.reuse {
                        self.used.insert_number(&prefix, number);
                        return Ok(candidate);
                    }

                    // Skip a run of numbers handed out before at once, as far as the next number
                    // in use (whose part a unit might join).
                    match self.used.used_through(&prefix, number) {
                        Some(last) => {
                            let next_in_use = taken.range(candidate + 1..).next().map(|(n, _)| *n);
                            let past_run = i64::from(last) + 1;
                            candidate = next_in_use.map_or(past_run, |n| n.min(past_run));
                            continue;
                        }
                        None => {
                            self.used.insert_number(&prefix, number);
                            return Ok(candidate);
                        }
                    }
                }
                Some(users) if !units.is_empty() => {
                    let target = &self.references[index];
                    let available = units.iter().all(|&unit| {
                        users.iter().all(|&at| {
                            let other = &self.references[at];
                            other.lib_id == target.lib_id
                                && other.compare_value(target).is_eq()
                                && other.unit != unit
                        })
                    });

                    // As in KiCad, a unit joining a part in use is not recorded again.
                    if available {
                        return Ok(candidate);
                    }
                }
                Some(_) => {}
            }

            candidate += 1;
        }

        Err(AnnotateError::NumbersExhausted { prefix })
    }
}

/// KiCad's `GetPackageUnits`: the units of a group's members of the same symbol and value as
/// `reference`, with its own.
fn package_units(group: &[Reference], reference: &Reference) -> Vec<i32> {
    let mut units: Vec<i32> = std::iter::once(reference.unit)
        .chain(
            group
                .iter()
                .filter(|r| r.compare_value(reference).is_eq() && r.lib_id == reference.lib_id)
                .map(|r| r.unit),
        )
        .collect();
    units.sort_unstable();
    units.dedup();
    units
}
