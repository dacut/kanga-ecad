//! Nets and buses: the claims items make to name their island, the islands joined by names
//! across sheets, and the names published (KiCad's `SCH_CONNECTIVITY` claims, records, bundles,
//! signals, and publication).

use {
    crate::{
        bus::{BusAliases, BusSchema, Shape, align},
        geometry::{Kind, SheetIslands, sheet_islands},
        names::{PinNameFact, PinNameReference, pin_net_name, pin_net_name_max_len, uuid_hash},
    },
    kanga_kicad_common::{Budget, Loan, OverBudget, Uuid, sort_leniently, str_num_cmp},
    kanga_kicad_design::{Design, Nets, is_label_operating_point},
    kanga_kicad_net_class::{ClassNames, ClassNamesMerger},
    kanga_kicad_net_name::{escape_net_name, escaped_len},
    kanga_kicad_schematic::LabelKind,
    kanga_kicad_symbol::{PinType, Power, unescape_within},
    std::{
        borrow::Cow,
        cmp::Ordering,
        collections::{BTreeMap, BTreeSet, HashMap, HashSet},
        rc::Rc,
        sync::Arc,
    },
};

/// How strongly an item's name names its net (KiCad's `PRIORITY`), weakest first.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum Priority {
    Pin,
    SheetPin,
    HierLabel,
    LocalLabel,
    LocalPowerPin,
    BusMember,
    GlobalPowerPin,
    Global,
}

/// An item in one use of a sheet: its UUID and the sheet use.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ItemKey {
    pub uuid: Uuid,
    pub sheet: usize,
}

/// An item's request to name its island (KiCad's `CLAIM`).
#[derive(Clone, Debug)]
pub(crate) struct Claim {
    priority: Priority,
    depth: usize,
    path: String,
    name: String,
    nc_name: String,
    full_name: String,
    source: ItemKey,
    global_power_parent: bool,
    local_power_parent: bool,
    output_shape: bool,
    has_pad: bool,
    schema: Option<Rc<BusSchema>>,
    port_sheet: Option<usize>,
}

impl Claim {
    /// A name the user placed.
    fn strong(&self) -> bool {
        self.priority >= Priority::HierLabel
    }

    /// Equal apart from the source.
    fn same_as(&self, other: &Self) -> bool {
        (self.priority, self.depth, &self.path, &self.name, &self.nc_name, &self.full_name)
            == (
                other.priority,
                other.depth,
                &other.path,
                &other.name,
                &other.nc_name,
                &other.full_name,
            )
            && (self.global_power_parent, self.local_power_parent, self.output_shape, self.has_pad)
                == (
                    other.global_power_parent,
                    other.local_power_parent,
                    other.output_shape,
                    other.has_pad,
                )
            && self.port_sheet == other.port_sheet
            && self.schema.as_deref() == other.schema.as_deref()
    }
}

/// Whether a net or a bus.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) enum NetKind {
    Signal,
    Bundle,
}

/// A name that joins islands (KiCad's `NAME_KEY`).
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum NameKey {
    /// In one sheet use.
    Sheet(usize, String),

    /// In every sheet.
    Global(String),

    /// Between a sheet pin and the hierarchical labels of its child sheet use, for one kind.
    Port(usize, String, NetKind),
}

/// A member position of a bus (KiCad's `SLOT_KEY`): the claim defining the member order, and
/// the member.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct SlotKey {
    driver: ItemKey,
    leaf: u32,
}

/// A vertex of the graph that joins islands into nets.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum Node {
    Record(usize, Uuid, NetKind),
    Name(NameKey),
    Slot(SlotKey),
}

/// One island in one sheet use, with its claims (KiCad's `ISLAND_RECORD`).
#[derive(Clone, Debug)]
struct Record {
    sheet: usize,
    anchor: Uuid,
    kind: NetKind,
    items: Vec<Uuid>,

    /// The claims, the driver first, then strongest first.
    claims: Vec<Claim>,
    edges: Vec<NameKey>,
    witnesses: Vec<Uuid>,
    no_connect: Option<Uuid>,

    /// The net classes that labels and rule areas put its items in.
    classes: ClassNames,
}

/// A bus member slot (KiCad's `SLOT_INPUT`).
#[derive(Clone, Debug)]
struct Slot {
    key: SlotKey,
    claim: Claim,
    local_name: String,
    edges: Vec<NameKey>,
    parent_edges: Vec<NameKey>,
    parent: usize,
}

/// A net or bus found in the design.
#[derive(Clone, Debug)]
pub(crate) struct Component {
    pub kind: NetKind,
    anchor: Node,
    best: Option<Claim>,
    pub items: Vec<ItemKey>,

    /// The indexes of the records in it.
    records: Vec<usize>,

    slots: Vec<SlotKey>,
    name_slot: Option<SlotKey>,
    base_name: String,
    collision_base: String,
    pub name: Option<String>,
    suffix: u32,
    pub no_connect: bool,

    /// The net classes that labels and rule areas put its items in, or those of a bus it is in.
    pub classes: ClassNames,
}

/// Comparisons that need the order of sheet uses (KiCad's `SESSION_KEYS::Less`).
struct Order {
    /// Each sheet use's rank by its path.
    rank: Vec<usize>,
}

impl Order {
    fn item(&self, a: &ItemKey, b: &ItemKey) -> Ordering {
        a.uuid.cmp(&b.uuid).then_with(|| self.rank[a.sheet].cmp(&self.rank[b.sheet]))
    }

    fn slot(&self, a: &SlotKey, b: &SlotKey) -> Ordering {
        self.item(&a.driver, &b.driver).then(a.leaf.cmp(&b.leaf))
    }

    fn name(&self, a: &NameKey, b: &NameKey) -> Ordering {
        let scope = |key: &NameKey| match key {
            NameKey::Sheet(..) => 0,
            NameKey::Global(_) => 1,
            NameKey::Port(..) => 2,
        };

        scope(a).cmp(&scope(b)).then_with(|| match (a, b) {
            (NameKey::Sheet(sa, ta), NameKey::Sheet(sb, tb)) => {
                self.rank[*sa].cmp(&self.rank[*sb]).then_with(|| ta.as_bytes().cmp(tb.as_bytes()))
            }
            (NameKey::Global(ta), NameKey::Global(tb)) => ta.as_bytes().cmp(tb.as_bytes()),
            (NameKey::Port(sa, ta, ka), NameKey::Port(sb, tb, kb)) => self.rank[*sa]
                .cmp(&self.rank[*sb])
                .then_with(|| ta.as_bytes().cmp(tb.as_bytes()))
                .then(ka.cmp(kb)),
            _ => Ordering::Equal,
        })
    }

    fn node(&self, a: &Node, b: &Node) -> Ordering {
        let variant = |node: &Node| match node {
            Node::Record(..) => 0,
            Node::Name(_) => 1,
            Node::Slot(_) => 2,
        };

        variant(a).cmp(&variant(b)).then_with(|| match (a, b) {
            (Node::Record(sa, aa, ka), Node::Record(sb, ab, kb)) => {
                self.rank[*sa].cmp(&self.rank[*sb]).then(aa.cmp(ab)).then(ka.cmp(kb))
            }
            (Node::Name(na), Node::Name(nb)) => self.name(na, nb),
            (Node::Slot(sa), Node::Slot(sb)) => self.slot(sa, sb),
            _ => Ordering::Equal,
        })
    }

    /// KiCad's `CLAIM_LESS`: by priority, then shallower, then power parents, output sheet pins,
    /// and names without `-Pad`; then the smaller full name and source win.
    fn claim_less(&self, a: &Claim, b: &Claim) -> bool {
        let rank = |c: &Claim| {
            (
                c.priority,
                std::cmp::Reverse(c.depth),
                c.global_power_parent,
                c.local_power_parent,
                c.output_shape,
                !c.has_pad,
            )
        };

        match rank(a).cmp(&rank(b)) {
            Ordering::Less => return true,
            Ordering::Greater => return false,
            Ordering::Equal => {}
        }

        if a.full_name != b.full_name {
            return b.full_name.as_bytes() < a.full_name.as_bytes();
        }

        self.item(&b.source, &a.source) == Ordering::Less
    }

    fn claim_cmp(&self, a: &Claim, b: &Claim) -> Ordering {
        if self.claim_less(a, b) {
            Ordering::Less
        } else if self.claim_less(b, a) {
            Ordering::Greater
        } else {
            Ordering::Equal
        }
    }

    /// KiCad's `SelectDriver`: the strongest claim, widened to a bus that contains it.
    fn select_driver(&self, claims: &[&Claim]) -> Option<usize> {
        let mut driver = (0..claims.len()).fold(None, |best: Option<usize>, i| match best {
            Some(b) if !self.claim_less(claims[b], claims[i]) => Some(b),
            _ => Some(i),
        })?;

        loop {
            let current = claims[driver];
            let Some(schema) = &current.schema else { break };
            let mut wider: Option<usize> = None;

            for (i, claim) in claims.iter().enumerate() {
                if claim.priority == current.priority
                    && claim.depth == current.depth
                    && claim.schema.as_ref().is_some_and(|s| s.strictly_contains(schema))
                    && wider.is_none_or(|w| self.claim_less(claims[w], claim))
                {
                    wider = Some(i);
                }
            }

            match wider {
                Some(w) => driver = w,
                None => break,
            }
        }

        Some(driver)
    }
}

/// What an item claims in one sheet use.
#[derive(Clone, Debug, Default)]
struct Source {
    kind: Option<Kind>,
    claim: Option<Claim>,
    pin_witness: bool,

    /// The net classes that a label or rule areas give it.
    classes: ClassNames,
}

/// The design's nets and buses.
#[derive(Default)]
pub(crate) struct Graph {
    pub components: Vec<Component>,

    /// The symbol pins in each sheet use.
    pub pins: HashMap<ItemKey, PinInfo>,

    /// The names items' nets have on their own sheets, without a path.
    pub short_names: HashMap<ItemKey, Arc<str>>,
}

/// A symbol pin in one sheet use.
#[derive(Clone, Debug)]
pub(crate) struct PinInfo {
    pub symbol: usize,
    pub number: String,

    /// The name shown: the alternate function's, if one is selected.
    pub name: String,

    /// The electrical type, the alternate function's if one is selected.
    pub pin_type: PinType,

    /// Where the pin connects, in internal units.
    pub position: crate::geometry::Position,
}

/// Works out the nets and buses of `design`. There are none if its budget is not enough.
pub(crate) fn build(design: &Design<'_>, aliases: &BusAliases) -> Graph {
    let budget = design.budget();
    let sheets = design.sheets.len();
    let mut ranked: Vec<usize> = (0..sheets).collect();
    ranked.sort_by(|a, b| design.sheets[*a].path.path.cmp(&design.sheets[*b].path.path));
    let mut rank = vec![0; sheets];

    for (r, &sheet) in ranked.iter().enumerate() {
        rank[sheet] = r;
    }

    let order = Order { rank };
    let paths: Vec<String> = (0..sheets).map(|s| sheet_path_text(design, s)).collect();
    let mut children: Vec<HashMap<Uuid, usize>> = vec![HashMap::new(); sheets];

    for (index, sheet) in design.sheets.iter().enumerate() {
        if let (Some(parent), Some(uuid)) = (sheet.parent, sheet.path.path.0.last()) {
            children[parent].insert(*uuid, index);
        }
    }

    let mut schemas: HashMap<String, Option<Rc<BusSchema>>> = HashMap::new();
    let mut records: Vec<Record> = Vec::new();
    let mut pins: HashMap<ItemKey, PinInfo> = HashMap::new();

    for sheet in 0..sheets {
        let islands = sheet_islands(design, sheet);

        for item in &islands.items {
            let Some(symbol) = item.symbol else { continue };

            for pin in &item.pins {
                // An alternate function's name; its type is already the alternate's.
                let name = pin.alternate.clone().unwrap_or_else(|| pin.name.clone());
                pins.insert(
                    ItemKey { uuid: pin.id, sheet },
                    PinInfo {
                        symbol,
                        number: pin.number.clone(),
                        name,
                        pin_type: pin.pin_type,
                        position: pin.position,
                    },
                );
            }
        }

        let Ok(sources) =
            sheet_sources(design, sheet, &islands, &paths, &children, aliases, &mut schemas)
        else {
            return Graph::default();
        };

        for island in &islands.islands {
            records.push(record(sheet, island, &sources, &order, budget));
        }

        if budget.is_exceeded() {
            return Graph::default();
        }
    }

    // Buses first: their records, joined by name.
    let bundle_nodes: Vec<(Node, Vec<Node>)> = records
        .iter()
        .filter(|r| r.kind == NetKind::Bundle)
        .map(|r| {
            (
                Node::Record(r.sheet, r.anchor, NetKind::Bundle),
                r.edges.iter().cloned().map(Node::Name).collect(),
            )
        })
        .collect();
    let record_index: HashMap<(usize, Uuid), usize> =
        records.iter().enumerate().map(|(i, r)| ((r.sheet, r.anchor), i)).collect();

    let mut components = Vec::new();
    let mut slots: Vec<Slot> = Vec::new();

    for partition in partition(&bundle_nodes, &order) {
        let parent = components.len();
        let (component, mut bound) =
            bind_bundle(&partition, &records, &record_index, parent, &order, budget);
        components.push(component);
        slots.append(&mut bound);

        if budget.is_exceeded() {
            return Graph::default();
        }
    }

    // Then nets: their records and the bus members, joined by name.
    let mut signal_nodes: Vec<(Node, Vec<Node>)> = records
        .iter()
        .filter(|r| r.kind == NetKind::Signal)
        .map(|r| {
            (
                Node::Record(r.sheet, r.anchor, NetKind::Signal),
                r.edges.iter().cloned().map(Node::Name).collect(),
            )
        })
        .collect();
    let claimed: HashSet<&NameKey> =
        records.iter().filter(|r| r.kind == NetKind::Signal).flat_map(|r| &r.edges).collect();
    let slot_index: HashMap<SlotKey, usize> =
        slots.iter().enumerate().map(|(i, s)| (s.key, i)).collect();

    for slot in &slots {
        let mut edges: Vec<Node> = slot.edges.iter().cloned().map(Node::Name).collect();

        // Two buses must not join through a parent name that no net on that sheet claims.
        edges.extend(
            slot.parent_edges.iter().filter(|e| claimed.contains(e)).cloned().map(Node::Name),
        );
        signal_nodes.push((Node::Slot(slot.key), edges));
    }

    let mut merger = ClassNamesMerger::default();

    for partition in partition(&signal_nodes, &order) {
        let mut component =
            derive_signal(&partition, &records, &record_index, &slots, &slot_index, &order, budget);

        for slot in &component.slots {
            if let Some(&slot) = slot_index.get(slot) {
                let classes = &components[slots[slot].parent].classes;
                merger.merge(&mut component.classes, classes, budget);
            }
        }

        components.push(component);

        if budget.is_exceeded() {
            return Graph::default();
        }
    }

    name_components(&mut components, &slots, &slot_index, &order);
    let mut short_names = HashMap::new();

    for component in &components {
        add_short_names(component, &records, &slots, &slot_index, &order, &mut short_names, budget);

        if budget.is_exceeded() {
            return Graph::default();
        }
    }

    Graph { components, pins, short_names }
}

/// Finds the names that the items of a net or bus know it by on their own sheets (the `localName`
/// of KiCad's `ITEM_RESULT`), which can differ from the one it has in the whole design.
fn add_short_names(
    component: &Component,
    records: &[Record],
    slots: &[Slot],
    slot_index: &HashMap<SlotKey, usize>,
    order: &Order,
    names: &mut HashMap<ItemKey, Arc<str>>,
    budget: &Budget,
) {
    let Some(best) = &component.best else { return };

    // Many islands can have the same long name.
    let mut shared: HashSet<Arc<str>> = HashSet::new();
    let mut share = |name: &str| {
        if let Some(name) = shared.get(name) {
            return Some(name.clone());
        }
        budget.spend_all([size_of::<Arc<str>>(), name.len()]).ok()?;
        let name: Arc<str> = name.into();
        shared.insert(name.clone());
        Some(name)
    };

    // Islands that share a name on a sheet all have the strongest one's.
    let mut parents: Vec<usize> = (0..component.records.len()).collect();
    let root = |parents: &[usize], mut at: usize| {
        while parents[at] != at {
            at = parents[at];
        }
        at
    };

    if component.kind == NetKind::Signal {
        let mut named: HashMap<(usize, &str), usize> = HashMap::new();

        for (position, &index) in component.records.iter().enumerate() {
            for edge in &records[index].edges {
                let NameKey::Sheet(sheet, name) = edge else { continue };
                let first = *named.entry((*sheet, name)).or_insert(position);
                let (from, to) = (root(&parents, position), root(&parents, first));
                parents[from] = to;
            }
        }
    }

    let mut strongest: HashMap<usize, &Claim> = HashMap::new();

    for (position, &index) in component.records.iter().enumerate() {
        let Some(claim) = records[index].claims.first() else { continue };
        let group = strongest.entry(root(&parents, position)).or_insert(claim);

        if order.claim_less(group, claim) {
            *group = claim;
        }
    }

    for (position, &index) in component.records.iter().enumerate() {
        let record = &records[index];
        let name = match record.claims.first() {
            Some(claim) if claim.priority == Priority::Pin && best.priority == Priority::Pin => {
                &component.base_name
            }
            Some(_) => &strongest[&root(&parents, position)].name,
            None => {
                let slot = component.name_slot.and_then(|key| slot_index.get(&key));
                slot.map_or(&best.name, |&slot| &slots[slot].local_name)
            }
        };
        let Some(name) = share(name.as_str()) else { return };
        let sheet = record.sheet;
        names.extend(record.items.iter().map(|&uuid| (ItemKey { uuid, sheet }, name.clone())));

        // What names an island keeps its own name.
        if let Some(claim) = record.claims.first()
            && claim.priority != Priority::Pin
        {
            let Some(name) = share(claim.name.as_str()) else { return };
            names.insert(claim.source, name);
        }
    }
}

/// KiCad's `SCH_SHEET_PATH::PathHumanReadable( true, false, true )`: `/`, then the names of the
/// sheets below the top level (and the top-level sheet's, if there are several), each escaped
/// and followed by `/`.
fn sheet_path_text(design: &Design<'_>, sheet: usize) -> String {
    let mut chain = Vec::new();
    let mut at = Some(sheet);

    while let Some(index) = at
        && chain.len() <= design.sheets.len()
    {
        chain.push(index);
        at = design.sheets[index].parent;
    }

    chain.reverse();
    let mut text = String::from("/");

    for (position, &index) in chain.iter().enumerate() {
        let name = design.sheets[index].path.name.as_str();
        let budget = design.budget();

        let name = if position > 0 {
            let name = unescape_within(name, budget);
            design.text(Nets::Pending).resolve_sheet_text(index, &name).into()
        } else if design.project.top_level.len() > 1 {
            Cow::Borrowed(name)
        } else {
            continue;
        };

        if budget.spend_each(2, escaped_len(&name)).is_err() {
            break;
        }

        text.push_str(&escape_net_name(&name));
        text.push('/');
    }

    text
}

/// The pin numbers of symbol use `index` by the name each shows (its alternate's, if one is
/// selected), leaving out no-connect pins.
fn shown_pin_names<'d>(design: &Design<'d>, index: usize) -> HashMap<&'d str, BTreeSet<&'d str>> {
    let use_ = &design.symbols[index];
    let mut by_name: HashMap<&'d str, BTreeSet<&'d str>> = HashMap::new();
    let Some(lib) = use_.lib_symbol else { return by_name };
    let mut alternates: HashMap<&'d str, &'d str> = HashMap::new();

    for pin in &use_.symbol.pins {
        if let Some(alternate) = pin.alternate.as_deref().filter(|a| !a.is_empty()) {
            alternates.entry(pin.number.as_str()).or_insert(alternate);
        }
    }

    for (unit, pin) in crate::geometry::library_pins(lib, use_.symbol.body_style) {
        let alternate = alternates.get(pin.number.as_str()).copied();

        if (unit == 0 || use_.unit == 0 || i64::from(unit) == i64::from(use_.unit))
            && crate::geometry::effective_type(pin, alternate) != PinType::NoConnect
        {
            let shown = alternate.unwrap_or(&pin.name);
            let bytes = size_of::<(&str, BTreeSet<&str>)>() + size_of::<&str>();
            if design.budget().spend(bytes).is_err() {
                break;
            }
            by_name.entry(shown).or_default().insert(&pin.number);
        }
    }

    by_name
}

/// What each item of a sheet use claims (KiCad's `ExtractInstanceFacts` and
/// `PrepareInstanceClaims`).
#[allow(clippy::too_many_arguments)]
fn sheet_sources(
    design: &Design<'_>,
    sheet: usize,
    islands: &SheetIslands,
    paths: &[String],
    children: &[HashMap<Uuid, usize>],
    aliases: &BusAliases,
    schemas: &mut HashMap<String, Option<Rc<BusSchema>>>,
) -> Result<HashMap<Uuid, Source>, OverBudget> {
    let budget = design.budget();
    let mut sources = HashMap::new();
    let path = &paths[sheet];
    let depth = design.sheets[sheet].path.path.0.len();
    let mut parse = |name: &str| {
        schemas
            .entry(name.to_owned())
            .or_insert_with(|| BusSchema::parse(name, aliases, budget).map(Rc::new))
            .clone()
    };

    let mut claim = |priority: Priority, id: Uuid, name: String, nc_name: String| {
        let unscoped =
            matches!(priority, Priority::Global | Priority::GlobalPowerPin | Priority::Pin);
        let path = if unscoped { "" } else { path.as_str() };

        // The names are also in what joins the items, and in the nets.
        budget.spend(2 * size_of::<Claim>())?;
        for (count, text) in [(4, path), (8, &name), (2, &nc_name)] {
            budget.spend_each(count, text.len())?;
        }

        Ok::<_, OverBudget>(Claim {
            priority,
            depth: if unscoped { 0 } else { depth },
            full_name: format!("{path}{name}"),
            path: path.to_owned(),
            has_pad: name.contains("-Pad"),
            schema: parse(&name),
            nc_name,
            name,
            source: ItemKey { uuid: id, sheet },
            global_power_parent: false,
            local_power_parent: false,
            output_shape: false,
            port_sheet: None,
        })
    };

    // Each symbol use's pin numbers by shown name, worked out once per symbol.
    let mut names_of: HashMap<usize, HashMap<&str, BTreeSet<&str>>> = HashMap::new();

    for item in &islands.items {
        budget.check()?;

        match item.kind {
            Kind::Pin => {
                let Some(index) = item.symbol else { continue };
                let use_ = &design.symbols[index];
                let Some(lib) = use_.lib_symbol else { continue };
                let by_name =
                    names_of.entry(index).or_insert_with(|| shown_pin_names(design, index));

                let has_instance = use_.instance.is_some();
                let reference = if has_instance { use_.reference.as_str() } else { "" };
                let with_unit = if has_instance { use_.unit_reference.as_str() } else { "" };
                let uuid_text = use_.symbol.uuid.to_string();
                let names = PinNameReference {
                    reference,
                    reference_with_unit: with_unit,
                    symbol_uuid: &uuid_text,
                    uuid_hash: uuid_hash(&use_.symbol.uuid.0),
                };
                let global_parent = lib.power == Some(Power::Global);
                let local_parent = lib.power == Some(Power::Local);

                for pin in &item.pins {
                    budget.check()?;

                    let power_in = pin.pin_type == PinType::PowerIn;
                    let global = power_in && (global_parent || (!local_parent && pin.hidden));
                    let local = power_in && local_parent;
                    let drives = global
                        || local
                        || (!use_.own_attributes.exclude_from_board
                            && !use_.reference.starts_with('#')
                            && !reference.starts_with('#'));

                    let claim = if !drives {
                        None
                    } else if global || local {
                        let (name, _loan) = if global_parent || local_parent {
                            let value = design.text(Nets::Pending).shown_field(index, "Value");
                            net_name(&value.unwrap_or_default(), budget)?
                        } else {
                            net_name(&pin.name, budget)?
                        };
                        let priority =
                            if global { Priority::GlobalPowerPin } else { Priority::LocalPowerPin };
                        Some(claim(priority, pin.id, name.clone(), name)?)
                    } else {
                        let shown = pin.alternate.as_ref().unwrap_or(&pin.name);
                        let duplicate = by_name.get(shown.as_str()).is_some_and(|numbers| {
                            numbers.len() > 1 || !numbers.contains(pin.number.as_str())
                        });
                        let fact = PinNameFact {
                            name: &pin.name,
                            shown_number: &pin.number,
                            number: &pin.number,
                            pad_number: &pin.number,
                            no_connect: pin.pin_type == PinType::NoConnect,
                            duplicate_name: duplicate,
                        };

                        // There are two of these, and copies of what is escaped in them.
                        let length = pin_net_name_max_len(&fact, &names);
                        let _loan = budget.lend(length.saturating_mul(4))?;
                        let name = pin_net_name(&fact, &names, false);
                        let nc_name = pin_net_name(&fact, &names, true);
                        Some(claim(Priority::Pin, pin.id, name, nc_name)?)
                    };
                    let claim = claim.map(|claim| Claim {
                        global_power_parent: global_parent,
                        local_power_parent: local_parent,
                        ..claim
                    });

                    sources.insert(
                        pin.id,
                        Source {
                            kind: Some(Kind::Pin),
                            claim,
                            pin_witness: !global_parent && !local_parent,
                            ..Source::default()
                        },
                    );
                }
            }
            Kind::Label(kind) => {
                let priority = match kind {
                    LabelKind::Local => Some(Priority::LocalLabel),
                    LabelKind::Global => Some(Priority::Global),
                    LabelKind::Hierarchical => Some(Priority::HierLabel),
                    LabelKind::Directive => None,
                };

                let claim = priority.map(|priority| {
                    let text = label_text(design, sheet, &item.text, &item.fields);
                    let (name, _loan) = net_name(&text, budget)?;
                    let mut claim = claim(priority, item.id, name.clone(), name)?;

                    if priority == Priority::HierLabel {
                        claim.port_sheet = Some(sheet);
                    }

                    Ok(claim)
                });
                let claim = claim.transpose()?;

                let classes = item.net_classes.iter().map(|class| {
                    let class = label_text(design, sheet, class, &item.fields);
                    budget.spend_all([2 * size_of::<Arc<str>>(), class.len()])?;
                    Ok(Some(Arc::<str>::from(class)).filter(|class| !class.is_empty()))
                });
                let classes = classes.filter_map(Result::transpose).collect::<Result<_, _>>()?;
                let kind = Some(item.kind);
                sources.insert(item.id, Source { kind, claim, classes, ..Source::default() });
            }
            Kind::SheetPin => {
                let child = item.sheet.and_then(|uuid| children[sheet].get(&uuid).copied());
                let text = label_text(design, child.unwrap_or(sheet), &item.text, &[]);
                let (name, _loan) = net_name(&text, budget)?;
                let claim = Claim {
                    output_shape: item.output_shape,
                    port_sheet: child,
                    ..claim(Priority::SheetPin, item.id, name.clone(), name)?
                };

                let (kind, claim) = (Some(item.kind), Some(claim));
                sources.insert(item.id, Source { kind, claim, ..Source::default() });
            }
            _ => {
                sources.insert(item.id, Source { kind: Some(item.kind), ..Source::default() });
            }
        }
    }

    // What rule areas get does not go to other rule areas.
    let mut added: Vec<(Uuid, ClassNames)> = Vec::new();

    for area in &islands.rule_areas {
        let mut classes = ClassNames::default();

        for directive in area.directives.iter().filter_map(|id| sources.get(id)) {
            classes.merge(&directive.classes, budget);
        }

        if !classes.is_empty() {
            added.extend(area.contained.iter().map(|&id| (id, classes.clone())));
        }
    }

    let mut merger = ClassNamesMerger::default();

    for (id, classes) in added {
        if let Some(source) = sources.get_mut(&id) {
            if budget.is_exceeded() {
                break;
            }
            merger.merge(&mut source.classes, &classes, budget);
        }
    }

    Ok(sources)
}

/// Text as part of the name of a net, and a loan for it and a copy, to keep until they are charged.
fn net_name<'b>(text: &str, budget: &'b Budget) -> Result<(String, Loan<'b>), OverBudget> {
    let loan = budget.lend(escaped_len(text).saturating_mul(2))?;
    Ok((escape_net_name(text), loan))
}

/// The text of a label, or of one of its fields, with variables resolved, including those for its
/// fields.
fn label_text<'t>(
    design: &Design<'_>,
    sheet: usize,
    text: &'t str,
    fields: &[(String, String)],
) -> Cow<'t, str> {
    let text = unescape_within(text, design.budget());

    if text.contains("${") || text.contains("@{") {
        let variables = |name: &str| match name {
            // These depend on the net, which the label's name is needed to find.
            "NET_NAME" | "SHORT_NET_NAME" | "NET_CLASS" => Some("".into()),
            name if is_label_operating_point(name) => Some("".into()),
            name => {
                let (_, value) = fields.iter().find(|(field, _)| field == name)?;
                Some(unescape_within(value, design.budget()))
            }
        };
        design.text(Nets::Pending).resolve_sheet_text_with(sheet, &text, variables).into()
    } else {
        text
    }
}

/// KiCad's `BuildIslandRecord`.
fn record(
    sheet: usize,
    island: &crate::geometry::Island,
    sources: &HashMap<Uuid, Source>,
    order: &Order,
    budget: &Budget,
) -> Record {
    let mut claims: Vec<Claim> = Vec::new();
    let mut witnesses: Vec<Uuid> = Vec::new();
    let mut no_connect: Option<Uuid> = None;
    let mut classes = ClassNames::default();

    for id in &island.ids {
        let Some(source) = sources.get(id) else { continue };
        classes.merge(&source.classes, budget);

        if let Some(claim) = &source.claim {
            claims.push(claim.clone());
        }

        if source.kind == Some(Kind::Pin) && source.pin_witness {
            witnesses.push(*id);
        } else if source.kind == Some(Kind::NoConnect) {
            no_connect = Some(no_connect.map_or(*id, |n| n.min(*id)));
        }
    }

    sort_leniently(&mut claims, |a, b| order.claim_cmp(b, a));

    let refs: Vec<&Claim> = claims.iter().collect();

    if let Some(driver) = order.select_driver(&refs) {
        let chosen = claims.remove(driver);
        claims.insert(0, chosen);
    }

    let kind = match claims.first() {
        None if island.has_bus_line => NetKind::Bundle,
        None => NetKind::Signal,
        Some(c) if c.schema.is_some() => NetKind::Bundle,
        Some(_) => NetKind::Signal,
    };

    let mut edges: Vec<NameKey> = Vec::new();

    for claim in &claims {
        match claim.priority {
            Priority::Global | Priority::GlobalPowerPin => {
                edges.push(NameKey::Global(claim.name.clone()));
                edges.push(NameKey::Sheet(sheet, claim.name.clone()));
            }
            Priority::LocalLabel | Priority::LocalPowerPin => {
                edges.push(NameKey::Sheet(sheet, claim.name.clone()))
            }
            Priority::HierLabel => {
                edges.push(NameKey::Sheet(sheet, claim.name.clone()));

                if let Some(port) = claim.port_sheet {
                    edges.push(NameKey::Port(port, claim.name.clone(), kind));
                }
            }
            Priority::SheetPin => {
                if let Some(port) = claim.port_sheet {
                    edges.push(NameKey::Port(port, claim.name.clone(), kind));
                }
            }
            _ => {}
        }
    }

    sort_leniently(&mut edges, |a, b| order.name(a, b));
    edges.dedup();
    witnesses.sort_unstable();
    witnesses.truncate(2);

    // Without a name, there is no net to be in a class.
    if claims.is_empty() {
        classes = ClassNames::default();
    }

    Record {
        sheet,
        anchor: island.anchor(),
        kind,
        items: island.ids.clone(),
        claims,
        edges,
        witnesses,
        no_connect,
        classes,
    }
}

/// The partitions of a set of nodes joined by their edges, each with its nodes in node order.
fn partition(inputs: &[(Node, Vec<Node>)], order: &Order) -> Vec<Vec<(Node, bool)>> {
    let mut ids: HashMap<Node, usize> = HashMap::new();
    let mut nodes: Vec<Node> = Vec::new();
    let mut source = Vec::new();
    let mut intern = |node: &Node, nodes: &mut Vec<Node>, source: &mut Vec<bool>| {
        *ids.entry(node.clone()).or_insert_with(|| {
            nodes.push(node.clone());
            source.push(false);
            nodes.len() - 1
        })
    };

    let mut pairs = Vec::new();

    for (node, edges) in inputs {
        let a = intern(node, &mut nodes, &mut source);
        source[a] = true;

        for edge in edges {
            let b = intern(edge, &mut nodes, &mut source);
            pairs.push((a, b));
        }
    }

    let mut parent: Vec<usize> = (0..nodes.len()).collect();
    let find = |parent: &mut Vec<usize>, mut node: usize| {
        while parent[node] != node {
            parent[node] = parent[parent[node]];
            node = parent[node];
        }

        node
    };

    for (a, b) in pairs {
        let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));

        if ra != rb {
            parent[ra.max(rb)] = ra.min(rb);
        }
    }

    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();

    for node in 0..nodes.len() {
        let root = find(&mut parent, node);
        groups.entry(root).or_default().push(node);
    }

    let mut partitions: Vec<Vec<(Node, bool)>> = groups
        .into_values()
        .map(|members| {
            let mut members: Vec<(Node, bool)> =
                members.into_iter().map(|m| (nodes[m].clone(), source[m])).collect();
            sort_leniently(&mut members, |a, b| order.node(&a.0, &b.0));
            members
        })
        .filter(|members| members.iter().any(|(_, source)| *source))
        .collect();

    sort_leniently(&mut partitions, |a, b| order.node(&a[0].0, &b[0].0));
    partitions
}

/// A bus claim of a record in a bus partition (KiCad's `BUNDLE_CLAIM`).
struct BundleClaim<'r> {
    sheet: usize,
    claim: &'r Claim,

    /// Per member: name, full name, and local name (group path and name, dotted).
    leaves: Vec<(String, String, String)>,
    drives_record: bool,
}

/// KiCad's `PrepareBundle` and `BindBundle`: a bus, and the member slots it defines.
fn bind_bundle(
    partition: &[(Node, bool)],
    records: &[Record],
    record_index: &HashMap<(usize, Uuid), usize>,
    parent: usize,
    order: &Order,
    budget: &Budget,
) -> (Component, Vec<Slot>) {
    let mut items = Vec::new();
    let mut own_records = Vec::new();
    let mut claims: Vec<BundleClaim<'_>> = Vec::new();
    let mut classes = ClassNames::default();

    for (node, _) in partition {
        let Node::Record(sheet, anchor, _) = node else { continue };
        let Some(&index) = record_index.get(&(*sheet, *anchor)) else { continue };
        let record = &records[index];
        items.extend(record.items.iter().map(|&uuid| ItemKey { uuid, sheet: *sheet }));
        own_records.push(index);
        classes.merge(&record.classes, budget);

        for (position, claim) in record.claims.iter().enumerate() {
            if let Some(schema) = &claim.schema {
                // Many labels can be for the same large bus. This is for the names here, and for
                // the slot and what joins it to others.
                let bytes = schema.leaves.iter().map(|leaf| {
                    let groups = leaf.group_path.iter().map(|group| group.len() + 1).sum::<usize>();
                    let local = 2 * (groups + leaf.local_name.len());
                    size_of::<Slot>() + size_of::<NameKey>() + 6 * leaf.name.len() + local
                });
                if budget.spend_each(schema.leaves.len(), 2 * claim.path.len()).is_err()
                    || budget.spend_all(bytes).is_err()
                {
                    break;
                }

                let leaves = schema
                    .leaves
                    .iter()
                    .map(|leaf| {
                        let mut local: String =
                            leaf.group_path.iter().map(|g| format!("{g}.")).collect();
                        local.push_str(&leaf.local_name);
                        (leaf.name.clone(), format!("{}{}", claim.path, leaf.name), local)
                    })
                    .collect();
                claims.push(BundleClaim {
                    sheet: *sheet,
                    claim,
                    leaves,
                    drives_record: position == 0,
                });
            }
        }
    }

    sort_leniently(&mut items, |a, b| order.item(a, b));

    let mut component = Component {
        kind: NetKind::Bundle,
        anchor: partition[0].0.clone(),
        best: None,
        items,
        records: own_records,
        slots: Vec::new(),
        name_slot: None,
        base_name: String::new(),
        collision_base: String::new(),
        name: None,
        suffix: 0,
        no_connect: false,
        classes,
    };

    let refs: Vec<&Claim> = claims.iter().map(|c| c.claim).collect();
    let Some(driver) = order.select_driver(&refs) else { return (component, Vec::new()) };
    claims.swap(0, driver);

    let canonical = &claims[0];
    let Some(canonical_schema) = canonical.claim.schema.clone() else {
        return (component, Vec::new());
    };
    let make_slot = |key: SlotKey, owner: &BundleClaim<'_>, leaf: usize| {
        let (name, full_name, local) = owner.leaves.get(leaf).cloned().unwrap_or_default();

        Slot {
            key,
            claim: Claim {
                priority: Priority::BusMember,
                depth: owner.claim.depth,
                path: owner.claim.path.clone(),
                nc_name: name.clone(),
                name,
                full_name,
                source: owner.claim.source,
                global_power_parent: false,
                local_power_parent: false,
                output_shape: false,
                has_pad: false,
                schema: None,
                port_sheet: None,
            },
            local_name: local,
            edges: Vec::new(),
            parent_edges: Vec::new(),
            parent,
        }
    };

    let mut slots: Vec<Slot> = (0..canonical.leaves.len())
        .map(|i| {
            make_slot(
                SlotKey {
                    driver: canonical.claim.source,
                    leaf: u32::try_from(i).unwrap_or(u32::MAX),
                },
                canonical,
                i,
            )
        })
        .collect();

    // The best hierarchical label for each sheet use and name, which answers a sheet pin.
    let mut answers: HashMap<(usize, &str), usize> = HashMap::new();

    for (index, source) in claims.iter().enumerate() {
        if source.claim.priority != Priority::HierLabel {
            continue;
        }

        let key = (source.sheet, source.claim.name.as_str());

        match answers.get(&key) {
            Some(&found) if !order.claim_less(claims[found].claim, source.claim) => {}
            _ => {
                answers.insert(key, index);
            }
        }
    }

    for source in &claims {
        let Some(schema) = &source.claim.schema else { continue };
        let sheet_pin = source.claim.priority == Priority::SheetPin;
        let answer = if sheet_pin {
            source
                .claim
                .port_sheet
                .and_then(|child| answers.get(&(child, source.claim.name.as_str())))
                .map(|&i| &claims[i])
        } else {
            None
        };

        // A sheet pin names parent members only while it drives its bus there.
        let named = !sheet_pin || source.drives_record;

        if !named && answer.is_none() {
            continue;
        }

        let (matched, unmapped) = align(schema, &canonical_schema);

        if named {
            for (from, to) in matched {
                let edge = NameKey::Sheet(source.sheet, source.leaves[from].0.clone());

                if let Some(slot) = slots.get_mut(to) {
                    if sheet_pin { slot.parent_edges.push(edge) } else { slot.edges.push(edge) }
                }
            }
        }

        for from in unmapped {
            let key = SlotKey {
                driver: source.claim.source,
                leaf: u32::try_from(from).unwrap_or(u32::MAX),
            };
            let owner = answer.filter(|a| from < a.leaves.len()).unwrap_or(source);
            let mut slot = make_slot(key, owner, from);

            if named {
                let edge = NameKey::Sheet(source.sheet, source.leaves[from].0.clone());
                if sheet_pin { slot.parent_edges.push(edge) } else { slot.edges.push(edge) }
            }

            if let Some(answer) = answer {
                slot.edges.push(NameKey::Sheet(answer.sheet, source.leaves[from].0.clone()));
            }

            slots.push(slot);
        }
    }

    for slot in &mut slots {
        for edges in [&mut slot.edges, &mut slot.parent_edges] {
            sort_leniently(edges, |a, b| order.name(a, b));
            edges.dedup();
        }
    }

    sort_leniently(&mut slots, |a, b| order.slot(&a.key, &b.key));
    slots.dedup_by(|a, b| a.key == b.key);

    let best = canonical.claim.clone();
    component.base_name = best.full_name.clone();
    component.collision_base = match best.schema.as_deref() {
        Some(schema) if schema.shape == Shape::Vector => {
            format!("{}{}[]", bundle_scope(&best), schema.prefix)
        }
        _ => best.full_name.clone(),
    };
    component.slots = slots.iter().map(|s| s.key).collect();
    component.best = Some(best);
    (component, slots)
}

/// A bus claim's sheet path (its full name without its name).
fn bundle_scope(claim: &Claim) -> String {
    claim.full_name.strip_suffix(claim.name.as_str()).unwrap_or_default().to_owned()
}

/// What decides a net's name (KiCad's `SUMMARY`).
#[derive(Default)]
struct Summary {
    best: Option<Claim>,
    witnesses: Vec<ItemKey>,
    no_connect: Option<ItemKey>,
}

/// KiCad's `DeriveSignal`: a net from its records and bus member slots, but without the net classes
/// of the buses.
fn derive_signal(
    partition: &[(Node, bool)],
    records: &[Record],
    record_index: &HashMap<(usize, Uuid), usize>,
    slots: &[Slot],
    slot_index: &HashMap<SlotKey, usize>,
    order: &Order,
    budget: &Budget,
) -> Component {
    let mut summary = Summary::default();
    let mut items = Vec::new();
    let mut own_records = Vec::new();
    let mut component_slots = Vec::new();
    let mut name_slot: Option<SlotKey> = None;
    let mut no_connect_marker = false;
    let mut classes = ClassNames::default();

    for (node, _) in partition {
        let (source_best, witnesses, no_connect, slot) = match node {
            Node::Record(sheet, anchor, _) => {
                let Some(&index) = record_index.get(&(*sheet, *anchor)) else { continue };
                let record = &records[index];
                items.extend(record.items.iter().map(|&uuid| ItemKey { uuid, sheet: *sheet }));
                own_records.push(index);
                classes.merge(&record.classes, budget);
                no_connect_marker |= record.no_connect.is_some();
                let witnesses: Vec<ItemKey> =
                    record.witnesses.iter().map(|&uuid| ItemKey { uuid, sheet: *sheet }).collect();
                let nc = record.no_connect.map(|uuid| ItemKey { uuid, sheet: *sheet });
                (record.claims.first().cloned(), witnesses, nc, None)
            }
            Node::Slot(key) => {
                let Some(&index) = slot_index.get(key) else { continue };
                component_slots.push(*key);
                (Some(slots[index].claim.clone()), Vec::new(), None, Some(*key))
            }
            Node::Name(_) => continue,
        };

        let before = summary.best.clone();
        let best = match (&summary.best, &source_best) {
            (None, _) => source_best.clone(),
            (Some(left), Some(right)) if order.claim_less(left, right) => source_best.clone(),
            (left, _) => left.clone(),
        };

        let changed = match (&before, &best) {
            (Some(a), Some(b)) => !(a.same_as(b) && a.source == b.source),
            (None, None) => false,
            _ => true,
        };

        if changed {
            name_slot = slot;
        } else if let (Some(slot), Some(source), Some(best)) = (slot, &source_best, &best)
            && source.same_as(best)
            && source.source == best.source
            && name_slot.is_none_or(|current| order.slot(&slot, &current) == Ordering::Less)
        {
            name_slot = Some(slot);
        }

        summary.best = best;
        summary.witnesses.extend(witnesses);
        sort_leniently(&mut summary.witnesses, |a, b| order.item(a, b));
        summary.witnesses.dedup();
        summary.witnesses.truncate(2);

        summary.no_connect = match (summary.no_connect, no_connect) {
            (Some(a), Some(b)) => Some(if order.item(&b, &a) == Ordering::Less { b } else { a }),
            (a, b) => a.or(b),
        };
    }

    // An unconnected pin's net (one pin, or marked no-connect) takes the `unconnected-` name.
    let base_name = match &summary.best {
        Some(claim)
            if claim.priority == Priority::Pin
                && (summary.witnesses.len() < 2 || summary.no_connect.is_some()) =>
        {
            claim.nc_name.clone()
        }
        Some(claim) => claim.full_name.clone(),
        None => String::new(),
    };

    sort_leniently(&mut items, |a, b| order.item(a, b));
    sort_leniently(&mut component_slots, |a, b| order.slot(a, b));

    Component {
        kind: NetKind::Signal,
        anchor: partition[0].0.clone(),
        best: summary.best,
        items,
        records: own_records,
        slots: component_slots,
        name_slot,
        collision_base: base_name.clone(),
        base_name,
        name: None,
        suffix: 0,
        no_connect: no_connect_marker,
        classes,
    }
}

/// KiCad's publication naming: each bus and net takes its base name, or, where several share a
/// collision bucket, all but one take a numbered suffix (`_1`, `_2`).
fn name_components(
    components: &mut [Component],
    slots: &[Slot],
    slot_index: &HashMap<SlotKey, usize>,
    order: &Order,
) {
    let mut by_order: Vec<usize> = (0..components.len()).collect();
    sort_leniently(&mut by_order, |a, b| {
        order.node(&components[*a].anchor, &components[*b].anchor)
    });

    assign_names(NetKind::Bundle, components, &by_order, order);

    // Members of named groups are named after the group, with its suffix.
    for index in 0..components.len() {
        if components[index].kind != NetKind::Signal {
            continue;
        }

        let Some(name_slot) = components[index].name_slot else { continue };
        let Some(best) = components[index].best.clone() else { continue };
        let Some(&mut_naming) = slot_index.get(&name_slot) else { continue };
        let mut naming = &slots[mut_naming];

        let member_suffix = |slot: &Slot| {
            let parent = &components[slot.parent];
            match parent.best.as_ref().and_then(|c| c.schema.as_deref()) {
                Some(schema) if schema.shape == Shape::Group && !schema.prefix.is_empty() => {
                    parent.suffix
                }
                _ => 0,
            }
        };

        for key in &components[index].slots {
            let Some(&at) = slot_index.get(key) else { continue };
            let candidate = &slots[at];

            if !candidate.claim.same_as(&best) {
                continue;
            }

            let (ours, theirs) = (member_suffix(candidate), member_suffix(naming));

            if ours < theirs
                || (ours == theirs && order.slot(&candidate.key, &naming.key) == Ordering::Less)
            {
                naming = candidate;
            }
        }

        let parent = &components[naming.parent];
        let Some(schema) = parent.best.as_ref().and_then(|c| c.schema.clone()) else { continue };

        if schema.shape == Shape::Group {
            let mut prefix = schema.prefix.clone();

            if !prefix.is_empty() {
                prefix.push_str(&suffix_text(parent.suffix));
                prefix.push('.');
            }

            let base = format!("{}{prefix}{}", naming.claim.path, naming.local_name);
            components[index].base_name = base.clone();
            components[index].collision_base = base;
        }

        components[index].name_slot = Some(naming.key);
    }

    assign_names(NetKind::Signal, components, &by_order, order);
}

fn suffix_text(suffix: u32) -> String {
    if suffix == 0 { String::new() } else { format!("_{suffix}") }
}

/// KiCad's `RenderName`.
fn render_name(component: &Component, suffix: u32) -> String {
    if component.kind == NetKind::Bundle
        && let Some(claim) = &component.best
        && let Some(schema) = claim.schema.as_deref()
        && schema.shape == Shape::Group
        && !schema.prefix.is_empty()
    {
        return format!(
            "{}{}",
            bundle_scope(claim),
            apply_name_suffix(&claim.name, schema, suffix)
        );
    }

    format!("{}{}", component.base_name, suffix_text(suffix))
}

/// KiCad's `ApplyNameSuffix`: a named group's suffix goes after its prefix.
fn apply_name_suffix(name: &str, schema: &BusSchema, suffix: u32) -> String {
    if suffix == 0 {
        return name.to_owned();
    }

    let mut at = name.len();

    if schema.shape == Shape::Group && !schema.prefix.is_empty() {
        at = name.char_indices().nth(schema.prefix_end).map_or(at, |(at, _)| at);
    }

    let (before, after) = name.split_at(at);
    format!("{before}_{suffix}{after}")
}

/// KiCad's `AssignNames`, for a fresh publication.
fn assign_names(kind: NetKind, components: &mut [Component], by_order: &[usize], order: &Order) {
    let mut buckets: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut occupied: BTreeSet<String> = BTreeSet::new();

    for &index in by_order {
        let component = &components[index];

        if component.kind == kind && component.best.is_some() {
            buckets.entry(component.collision_base.clone()).or_default().push(index);
        } else if let Some(name) = &component.name {
            occupied.insert(name.clone());
        }
    }

    let mut remaining = Vec::new();

    for members in buckets.values() {
        let preferred = |a: usize, b: usize| {
            let (left, right) = (components[a].best.as_ref(), components[b].best.as_ref());
            let (Some(left), Some(right)) = (left, right) else { return Ordering::Equal };

            if left.strong() != right.strong() {
                return if left.strong() { Ordering::Less } else { Ordering::Greater };
            }

            if left.strong() {
                if order.claim_less(right, left) {
                    return Ordering::Less;
                }

                if order.claim_less(left, right) {
                    return Ordering::Greater;
                }
            }

            order.node(&components[a].anchor, &components[b].anchor)
        };

        let holder = members
            .iter()
            .copied()
            .reduce(|best, next| if preferred(next, best) == Ordering::Less { next } else { best });
        let Some(holder) = holder else { continue };
        let name = render_name(&components[holder], 0);

        if occupied.insert(name.clone()) {
            components[holder].name = Some(name);
            components[holder].suffix = 0;
        } else {
            remaining.push(holder);
        }

        remaining.extend(members.iter().copied().filter(|&m| m != holder));
    }

    sort_leniently(&mut remaining, |a, b| {
        order.node(&components[*a].anchor, &components[*b].anchor)
    });
    let mut next: BTreeMap<String, u32> = BTreeMap::new();

    for index in remaining {
        let suffix = next.entry(components[index].base_name.clone()).or_insert(1);

        loop {
            let name = render_name(&components[index], *suffix);

            if occupied.insert(name.clone()) {
                components[index].name = Some(name);
                components[index].suffix = *suffix;
                break;
            }

            if *suffix == u32::MAX {
                break;
            }

            *suffix += 1;
        }
    }
}

/// Sorts nets by name as KiCad's netlist does (`StrNumCmp`).
pub(crate) fn sort_by_name(names: &mut [(String, usize)]) {
    sort_leniently(names, |a, b| str_num_cmp(&a.0, &b.0, false));
}
