//! What connects on one use of a sheet: each item's connection points, and the islands they form
//! (KiCad's `ExtractScreenFacts` and `BuildScreenIslands`).

use {
    crate::area::{Area, squared_distance},
    kanga_kicad_common::{Budget, OverBudget, Point, Property, Uuid},
    kanga_kicad_design::Design,
    kanga_kicad_net_class::ClassNames,
    kanga_kicad_schematic::{
        Item, Label, LabelKind, LabelShape, Line, LineKind, NET_CLASS_FIELD, PlacedPin,
        PlacedSymbol, RuleArea,
    },
    kanga_kicad_symbol::{Pin, PinType, Symbol},
    std::collections::{BTreeMap, BTreeSet, HashMap},
};

/// A position in KiCad's internal units.
pub(crate) type Position = (i64, i64);

/// What kind of item something is, for connectivity.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Kind {
    Pin,
    Wire,
    Bus,
    BusEntry,
    Junction,
    NoConnect,
    Label(LabelKind),
    SheetPin,
}

/// How a connection point joins others (KiCad's contact kinds).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Contact {
    Anchor,
    Wire,
    Bus,
    Entry,
    NoConnect,
    BusSide,
}

impl Contact {
    /// KiCad's `PROPAGATES` table: whether two contacts at one point connect.
    fn propagates(self, other: Self) -> bool {
        use Contact::*;

        matches!(
            (self, other),
            (Anchor, Anchor | Wire | Bus | Entry)
                | (Wire, Anchor | Wire | Entry)
                | (Bus, Anchor | Bus)
                | (Entry, Anchor | Wire)
        )
    }
}

/// A pin of a placed symbol, in one use of its sheet.
#[derive(Clone, Debug)]
pub(crate) struct PinFact {
    /// The pin's UUID.
    pub id: Uuid,
    pub position: Position,
    pub pin_type: PinType,

    /// The library pin's name and number.
    pub name: String,
    pub number: String,

    /// The alternate function selected for the pin, if any.
    pub alternate: Option<String>,
    pub hidden: bool,
}

/// An item that connects, in one use of a sheet.
#[derive(Clone, Debug)]
pub(crate) struct ItemFact {
    /// The item's UUID, or for a group of pins, the smallest of theirs.
    pub id: Uuid,
    pub kind: Kind,

    /// The design's symbol use, for pins.
    pub symbol: Option<usize>,

    /// The sheet box, for sheet pins.
    pub sheet: Option<Uuid>,
    ports: Vec<(Position, Contact)>,
    segment: Option<(Position, Position)>,

    /// The width a wire or bus gives, or zero.
    width: i64,

    /// The pins, for a group of a symbol's pins with the same number.
    pub pins: Vec<PinFact>,
    jumpered: Vec<Uuid>,

    /// A label's or sheet pin's text, as written.
    pub text: String,

    /// The names and values of a label's fields, as written, if its text or net classes may refer to
    /// them.
    pub fields: Vec<(String, String)>,

    /// The net classes that a label's fields name, as written.
    pub net_classes: Vec<String>,

    /// Whether a sheet pin's shape is `output`.
    pub output_shape: bool,
}

/// The islands of one use of a sheet: groups of items the drawing connects.
#[derive(Clone, Debug, Default)]
pub(crate) struct SheetIslands {
    /// The connecting items.
    pub items: Vec<ItemFact>,

    /// The islands, each with the indices of its items and its item (and pin) UUIDs, sorted.
    pub islands: Vec<Island>,

    /// The rule areas.
    pub rule_areas: Vec<RuleAreaItems>,
}

/// One island.
#[derive(Clone, Debug, Default)]
pub(crate) struct Island {
    /// Indices into [`SheetIslands::items`].
    pub members: Vec<usize>,

    /// The UUIDs of its items and active pins, sorted.
    pub ids: Vec<Uuid>,
    pub has_wire: bool,
    pub has_bus_line: bool,
}

impl Island {
    /// The island's smallest UUID, which identifies it.
    pub fn anchor(&self) -> Uuid {
        self.ids.first().copied().unwrap_or(Uuid::NIL)
    }
}

/// What a rule area applies to.
#[derive(Clone, Debug, Default)]
pub(crate) struct RuleAreaItems {
    /// The directive labels on its edge, whose net classes are for what is inside.
    pub directives: Vec<Uuid>,

    /// The items and pins that are inside, at least in part.
    pub contained: Vec<Uuid>,
}

/// About how much is made for each item that connects, or each pin of a symbol, besides text: what is
/// here, what it claims, its island, and its net, with how they are found.
const ITEM_BYTES: usize = 1_536;

/// Reserves the memory for the items that one in a schematic becomes, except for symbols, whose pins
/// are counted when they are found.
fn reserve(item: &Item, budget: &Budget) -> Result<(), OverBudget> {
    match item {
        Item::Sheet(box_) => {
            budget.spend_each(box_.pins.len(), ITEM_BYTES)?;
            budget.spend_all(box_.pins.iter().map(|pin| pin.name.len()))
        }
        Item::Label(label) => {
            // Both the fields and the net classes in them can be copied.
            let fields = label.properties.iter().map(|field| {
                2 * size_of::<(String, String)>() + field.name.len() + 2 * field.value.len()
            });
            budget.spend_all(fields.chain([ITEM_BYTES, label.text.len()]))
        }
        Item::Line(Line { kind: LineKind::Wire | LineKind::Bus, .. })
        | Item::BusEntry(_)
        | Item::Junction(_)
        | Item::NoConnect(_) => budget.spend(ITEM_BYTES),
        _ => Ok(()),
    }
}

/// How far a directive label can be from the edge of the rule area it belongs to.
const DIRECTIVE_REACH: i64 = 5;

/// Finds what a rule area applies to (as KiCad's `ExtractScreenFacts` does).
fn rule_area_items(area: &RuleArea, items: &[ItemFact], budget: &Budget) -> RuleAreaItems {
    // Even areas that nothing is in are kept.
    if budget.spend(size_of::<RuleAreaItems>()).is_err()
        || budget.spend_each(area.outline.points.len(), size_of::<Position>()).is_err()
    {
        return RuleAreaItems::default();
    }
    let area = Area::new(area.outline.points.iter().map(|&point| position(point)).collect());
    let mut found = RuleAreaItems::default();

    for item in items {
        let before = found.directives.len() + found.contained.len();
        if item.kind == Kind::Label(LabelKind::Directive) {
            if item.ports.iter().any(|(at, _)| area.has_on_edge(*at, DIRECTIVE_REACH)) {
                found.directives.push(item.id);
            }
        } else if let Some((start, end)) = item.segment {
            if area.touches_segment(start, end, item.width / 2) {
                found.contained.push(item.id);
            }
        } else {
            if item.ports.iter().any(|(at, _)| area.contains(*at)) {
                found.contained.push(item.id);
            }
            let pins = item.pins.iter().filter(|pin| area.contains(pin.position));
            found.contained.extend(pins.map(|pin| pin.id));
        }

        // Everything can be in every area. These are kept with the net classes for them.
        let count = found.directives.len() + found.contained.len() - before;
        if budget.spend_each(count, 2 * size_of::<Uuid>() + size_of::<ClassNames>()).is_err() {
            break;
        }
    }
    found
}

/// Builds the islands of sheet use `sheet`.
pub(crate) fn sheet_islands(design: &Design<'_>, sheet: usize) -> SheetIslands {
    let Some(schematic) = design.sheets[sheet].schematic else { return SheetIslands::default() };
    // Symbol uses on this sheet, in file order.
    let mut symbols =
        design.symbols.iter().enumerate().filter(|(_, s)| s.sheet == sheet).map(|(i, _)| i);

    let budget = design.budget();
    let mut items = Vec::new();

    for item in &schematic.items {
        if reserve(item, budget).is_err() {
            return SheetIslands::default();
        }

        match item {
            Item::Symbol(placed) => {
                if let Some(index) = symbols.next() {
                    pin_items(design, index, placed, &mut items);
                }
            }
            Item::Sheet(box_) => {
                for pin in &box_.pins {
                    items.push(ItemFact {
                        ports: vec![(position(pin.position), Contact::Anchor)],
                        sheet: Some(box_.uuid),
                        text: pin.name.clone(),
                        output_shape: pin.shape == LabelShape::Output,
                        ..fact(pin.uuid, Kind::SheetPin)
                    });
                }
            }
            Item::Line(line) => {
                let (kind, contact) = match line.kind {
                    LineKind::Wire => (Kind::Wire, Contact::Wire),
                    LineKind::Bus => (Kind::Bus, Contact::Bus),
                    LineKind::Graphic => continue,
                };
                let (start, end) = (position(line.start), position(line.end));

                items.push(ItemFact {
                    ports: vec![(start, contact), (end, contact)],
                    segment: Some((start, end)),
                    width: line.stroke.width.to_i64(),
                    ..fact(line.uuid, kind)
                });
            }
            Item::BusEntry(entry) => {
                let start = position(entry.position);
                let end = (start.0 + entry.size.x.to_i64(), start.1 + entry.size.y.to_i64());

                items.push(ItemFact {
                    ports: vec![(start, Contact::Entry), (end, Contact::Entry)],
                    ..fact(entry.uuid, Kind::BusEntry)
                });
            }
            Item::Junction(junction) => items.push(ItemFact {
                ports: vec![(position(junction.position), Contact::Anchor)],
                ..fact(junction.uuid, Kind::Junction)
            }),
            Item::NoConnect(mark) => items.push(ItemFact {
                ports: vec![(position(mark.position), Contact::Anchor)],
                ..fact(mark.uuid, Kind::NoConnect)
            }),
            Item::Label(label) => items.push(ItemFact {
                ports: vec![(position(label.position), Contact::Anchor)],
                text: label.text.clone(),
                fields: {
                    let net_classes = net_class_fields(label).map(|field| &field.value);
                    match net_classes.chain([&label.text]).any(|text| text.contains("${")) {
                        true => label.properties.iter().map(name_and_value).collect(),
                        false => Vec::new(),
                    }
                },
                net_classes: net_class_fields(label).map(|field| field.value.clone()).collect(),
                ..fact(label.uuid, Kind::Label(label.kind))
            }),
            _ => {}
        }
    }

    items.sort_by_key(|item| item.id);
    let islands = build_islands(&items, budget);
    let areas = schematic.items.iter().filter_map(|item| match item {
        Item::RuleArea(area) => Some(area),
        _ => None,
    });
    // Each area looks at all items, which would only take time once there is too much.
    let areas = areas.take_while(|_| !budget.is_exceeded());
    let rule_areas = areas.map(|area| rule_area_items(area, &items, budget)).collect();
    SheetIslands { items, islands, rule_areas }
}

fn fact(id: Uuid, kind: Kind) -> ItemFact {
    ItemFact {
        id,
        kind,
        symbol: None,
        sheet: None,
        ports: Vec::new(),
        segment: None,
        width: 0,
        pins: Vec::new(),
        jumpered: Vec::new(),
        text: String::new(),
        fields: Vec::new(),
        net_classes: Vec::new(),
        output_shape: false,
    }
}

fn net_class_fields(label: &Label) -> impl Iterator<Item = &Property> {
    label.properties.iter().filter(|field| field.name == NET_CLASS_FIELD)
}

fn name_and_value(field: &Property) -> (String, String) {
    (field.name.clone(), field.value.clone())
}

fn position(point: Point) -> Position {
    (point.x.to_i64(), point.y.to_i64())
}

/// The pins of symbol use `index`, grouped as KiCad groups them: pins with the same number at
/// the same place (or anywhere, for symbols whose duplicate numbers are jumpers) are one item.
fn pin_items(design: &Design<'_>, index: usize, placed: &PlacedSymbol, items: &mut Vec<ItemFact>) {
    let use_ = &design.symbols[index];
    let Some(lib) = use_.lib_symbol else { return };
    let placement = placed.placement();
    let unit = use_.unit;

    let mut groups: HashMap<(String, Position), usize> = HashMap::new();
    let mut numbers: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let join_apart = lib.duplicate_pin_numbers_are_jumpers;
    let start = items.len();
    let budget = design.budget();

    let Ok((pins, _loan)) = use_.placed_pins(lib, budget) else { return };

    for placed_pin in pins {
        let PlacedPin { part, pin, uuid: id, alternate } = placed_pin;
        // Only pins of the unit this use shows.
        if part.unit != 0 && unit != 0 && i64::from(part.unit) != i64::from(unit) {
            continue;
        }

        // The name and number are also in what is made of this for the nets.
        let text = [pin.name.len(), pin.number.len(), alternate.map_or(0, str::len)];
        if budget.spend(ITEM_BYTES).is_err()
            || text.into_iter().any(|bytes| budget.spend_each(4, bytes).is_err())
        {
            return;
        }

        let [x, y] = placement.place(pin.position);
        let place = (x, y);
        let pin_type = effective_type(pin, alternate);
        let no_connect = pin_type == PinType::NoConnect;
        let key = (pin.number.clone(), if join_apart { (0, 0) } else { place });

        let member = PinFact {
            id,
            position: place,
            pin_type,
            name: pin.name.clone(),
            number: pin.number.clone(),
            alternate: alternate.map(str::to_owned),
            hidden: pin.hidden,
        };

        let at = match groups.get(&key).filter(|_| !no_connect) {
            Some(&at) => {
                items[at].id = items[at].id.min(id);
                at
            }
            None => {
                let at = items.len();
                items.push(ItemFact { symbol: Some(index), ..fact(id, Kind::Pin) });

                if !no_connect {
                    groups.insert(key, at);
                }

                at
            }
        };

        items[at].pins.push(member);

        if !no_connect && !lib.jumper_pin_groups.is_empty() {
            numbers.entry(pin.number.clone()).or_default().push(at);
        }
    }

    for group in &lib.jumper_pin_groups {
        let mut members: Vec<usize> =
            group.iter().filter_map(|n| numbers.get(n)).flatten().copied().collect();
        members.sort_unstable();
        members.dedup();

        // Each is linked to all others.
        let links = members.len().saturating_mul(members.len());
        if budget.spend_each(links, size_of::<Uuid>()).is_err() {
            return;
        }

        for &first in &members {
            for &second in &members {
                if first != second {
                    let other = items[second].id;
                    items[first].jumpered.push(other);
                }
            }
        }
    }

    for item in &mut items[start..] {
        item.pins.sort_by_key(|p| p.id);
        item.jumpered.sort_unstable();
        item.jumpered.dedup();
    }
}

/// A library pin's electrical type, or that of the alternate function `alternate` selects (KiCad's
/// `SCH_PIN::GetType`).
pub(crate) fn effective_type(pin: &Pin, alternate: Option<&str>) -> PinType {
    alternate
        .and_then(|alternate| pin.alternates.get(alternate))
        .map_or(pin.electrical_type, |alternate| alternate.electrical_type)
}

/// A symbol's pins for body style `body_style` (and those common to all), in file order, with
/// their units (KiCad's `GetGraphicalPins( ALL_UNITS, bodyStyle )`).
pub(crate) fn library_pins(lib: &Symbol, body_style: i32) -> impl Iterator<Item = (u32, &Pin)> {
    lib.units
        .iter()
        .filter(move |unit| unit.is_part_of(0, u32::try_from(body_style).unwrap_or(0)))
        .flat_map(|unit| {
            unit.items.iter().filter_map(|item| item.as_pin()).map(move |pin| (unit.unit, pin))
        })
}

/// Whether `point` lies on the segment `a`–`b` (KiCad's `SEG::Contains`: within a squared
/// distance of 3).
fn on_segment(a: Position, b: Position, point: Position) -> bool {
    squared_distance(a, b, point) <= 3
}

/// A connection point of an item at a position.
struct Port {
    item: usize,
    contact: Contact,
}

/// Unites items that meet (KiCad's `BuildScreenIslands`).
fn build_islands(items: &[ItemFact], budget: &Budget) -> Vec<Island> {
    let mut points: BTreeMap<Position, Vec<Port>> = BTreeMap::new();

    for (index, item) in items.iter().enumerate() {
        if item.kind == Kind::Pin {
            for pin in &item.pins {
                let contact = if pin.pin_type == PinType::NoConnect {
                    Contact::NoConnect
                } else {
                    Contact::Anchor
                };
                points.entry(pin.position).or_default().push(Port { item: index, contact });
            }
        } else {
            for &(position, contact) in &item.ports {
                points.entry(position).or_default().push(Port { item: index, contact });
            }
        }
    }

    // Segments, by their leftmost x, to find the points inside them. Points are visited from left
    // to right; segments are active from their leftmost x to their rightmost. Most are horizontal
    // or vertical, and sheets can have many long ones: horizontal ones are found by their y, and
    // vertical ones are not active for long.
    let mut segments: Vec<(i64, i64, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let (a, b) = item.segment?;
            Some((a.0.min(b.0) - 2, a.0.max(b.0) + 2, index))
        })
        .collect();
    segments.sort_unstable();

    let mut sets = UnionFind::new(items.len());
    let (mut next, mut active): (usize, Vec<(i64, usize)>) = (0, Vec::new());
    let mut horizontal: BTreeMap<(i64, usize), i64> = BTreeMap::new();
    let mut nearby: Vec<(i64, usize)> = Vec::new();

    for (&position, ports) in &mut points {
        while let Some(&(min_x, max_x, index)) = segments.get(next)
            && min_x <= position.0
        {
            match items[index].segment {
                Some((a, b)) if a.1 == b.1 => _ = horizontal.insert((a.1, index), max_x),
                _ => active.push((max_x, index)),
            }

            next += 1;
        }

        active.retain(|(max_x, _)| *max_x >= position.0);
        let before = ports.len();

        // Those that have ended are removed when they are found.
        nearby.clear();
        let rows = (position.1 - 2, 0)..=(position.1 + 2, usize::MAX);
        nearby.extend(horizontal.range(rows).map(|(&(y, index), _)| (y, index)));
        nearby.retain(|key| {
            let has_ended = horizontal[key] < position.0;

            if has_ended {
                horizontal.remove(key);
            }

            !has_ended
        });

        for &(_, index) in active.iter().chain(&nearby) {
            let Some((a, b)) = items[index].segment else { continue };

            if position != a && position != b && on_segment(a, b, position) {
                let contact =
                    if items[index].kind == Kind::Bus { Contact::Bus } else { Contact::Wire };
                ports.push(Port { item: index, contact });
            }
        }

        // All segments can be on top of each other.
        if budget.spend_each(ports.len() - before, size_of::<Port>()).is_err() {
            return Vec::new();
        }

        let has_bus = ports.iter().any(|p| p.contact == Contact::Bus);

        for port in ports.iter_mut() {
            if port.contact == Contact::Entry && has_bus {
                port.contact = Contact::BusSide;
            } else if items[port.item].kind == Kind::Junction && has_bus {
                port.contact = Contact::Bus;
            }
        }

        // Each meets all others, but what is united with the first of a kind is united with all that
        // the first is.
        let mut firsts: Vec<&Port> = Vec::new();

        for port in ports.iter() {
            if firsts.iter().all(|first| first.contact != port.contact) {
                firsts.push(port);
            }
        }

        for port in ports.iter() {
            for first in &firsts {
                if port.contact.propagates(first.contact) {
                    sets.unite(port.item, first.item);
                }
            }
        }
    }

    // Jumpered pins of one symbol are connected wherever they are.
    let by_id: HashMap<Uuid, usize> =
        items.iter().enumerate().map(|(i, item)| (item.id, i)).collect();

    for (index, item) in items.iter().enumerate() {
        for other in &item.jumpered {
            if let Some(&found) = by_id.get(other)
                && items[found].symbol == item.symbol
            {
                sets.unite(index, found);
            }
        }
    }

    let mut roots: BTreeMap<usize, usize> = BTreeMap::new();
    let mut islands: Vec<Island> = Vec::new();

    for (index, item) in items.iter().enumerate() {
        let root = sets.find(index);
        let at = *roots.entry(root).or_insert_with(|| {
            islands.push(Island::default());
            islands.len() - 1
        });
        let island = &mut islands[at];
        island.members.push(index);

        if item.kind == Kind::Pin {
            island.ids.extend(item.pins.iter().map(|p| p.id));
        } else {
            island.ids.push(item.id);
        }

        island.has_wire |= item.kind == Kind::Wire;
        island.has_bus_line |= item.kind == Kind::Bus;
    }

    for island in &mut islands {
        let unique: BTreeSet<Uuid> = island.ids.iter().copied().collect();
        island.ids = unique.into_iter().collect();
    }

    islands.sort_by_key(Island::anchor);
    islands
}

/// A union-find over item indices.
struct UnionFind {
    parent: Vec<usize>,
    rank: Vec<u8>,
}

impl UnionFind {
    fn new(size: usize) -> Self {
        Self { parent: (0..size).collect(), rank: vec![0; size] }
    }

    fn find(&mut self, mut node: usize) -> usize {
        while self.parent[node] != node {
            self.parent[node] = self.parent[self.parent[node]];
            node = self.parent[node];
        }

        node
    }

    fn unite(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));

        if a == b {
            return;
        }

        let (high, low) = if self.rank[a] < self.rank[b] { (b, a) } else { (a, b) };
        self.parent[low] = high;

        if self.rank[high] == self.rank[low] {
            self.rank[high] = self.rank[high].saturating_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments() {
        assert!(on_segment((0, 0), (10, 0), (5, 0)));
        assert!(on_segment((0, 0), (10, 0), (5, 1)));
        assert!(!on_segment((0, 0), (10, 0), (5, 2)));
        assert!(!on_segment((0, 0), (10, 0), (12, 0)));
        assert!(on_segment((0, 0), (10, 10), (5, 5)));
    }

    #[test]
    fn contacts() {
        assert!(Contact::Wire.propagates(Contact::Anchor));
        assert!(!Contact::Wire.propagates(Contact::Bus));
        assert!(!Contact::Entry.propagates(Contact::Entry));
        assert!(!Contact::NoConnect.propagates(Contact::Anchor));
        assert!(!Contact::BusSide.propagates(Contact::Bus));

        // The table is symmetric.
        use Contact::*;
        let all = [Anchor, Wire, Bus, Entry, NoConnect, BusSide];

        for a in all {
            for b in all {
                assert_eq!(a.propagates(b), b.propagates(a), "{a:?} {b:?}");
            }
        }
    }
}
