//! What connects on one use of a sheet: each item's connection points, and the islands they form
//! (KiCad's `ExtractScreenFacts` and `BuildScreenIslands`).

use {
    kanga_kicad_common::{Point, Uuid},
    kanga_kicad_design::Design,
    kanga_kicad_schematic::{Item, LabelKind, LabelShape, LineKind, Mirror, PlacedSymbol},
    kanga_kicad_symbol::{Pin, PinType, Symbol},
    std::collections::{BTreeMap, BTreeSet, HashMap, HashSet},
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

    /// The pins, for a group of a symbol's pins with the same number.
    pub pins: Vec<PinFact>,
    jumpered: Vec<Uuid>,

    /// A label's or sheet pin's text, as written.
    pub text: String,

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

/// Builds the islands of sheet use `sheet`.
pub(crate) fn sheet_islands(design: &Design<'_>, sheet: usize) -> SheetIslands {
    let Some(schematic) = design.sheets[sheet].schematic else { return SheetIslands::default() };
    // Symbol uses on this sheet, in file order.
    let mut symbols =
        design.symbols.iter().enumerate().filter(|(_, s)| s.sheet == sheet).map(|(i, _)| i);

    // UUIDs made up for items the file does not record them for.
    let mut made_up = MadeUp::default();
    let mut items = Vec::new();
    let base = schematic.uuid;

    for (at, item) in schematic.items.iter().enumerate() {
        let mut id = |uuid: Uuid, part: usize| made_up.item(uuid, base, at, part);

        match item {
            Item::Symbol(placed) => {
                if let Some(index) = symbols.next() {
                    let placed_id = id(placed.uuid, 0);
                    pin_items(design, index, placed, placed_id, &mut made_up, &mut items);
                }
            }
            Item::Sheet(box_) => {
                for (part, pin) in box_.pins.iter().enumerate() {
                    items.push(ItemFact {
                        ports: vec![(position(pin.position), Contact::Anchor)],
                        sheet: Some(box_.uuid),
                        text: pin.name.clone(),
                        output_shape: pin.shape == LabelShape::Output,
                        ..fact(id(pin.uuid, part + 1), Kind::SheetPin)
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
                    ..fact(id(line.uuid, 0), kind)
                });
            }
            Item::BusEntry(entry) => {
                let start = position(entry.position);
                let end = (start.0 + entry.size.x.to_i64(), start.1 + entry.size.y.to_i64());

                items.push(ItemFact {
                    ports: vec![(start, Contact::Entry), (end, Contact::Entry)],
                    ..fact(id(entry.uuid, 0), Kind::BusEntry)
                });
            }
            Item::Junction(junction) => items.push(ItemFact {
                ports: vec![(position(junction.position), Contact::Anchor)],
                ..fact(id(junction.uuid, 0), Kind::Junction)
            }),
            Item::NoConnect(mark) => items.push(ItemFact {
                ports: vec![(position(mark.position), Contact::Anchor)],
                ..fact(id(mark.uuid, 0), Kind::NoConnect)
            }),
            Item::Label(label) => items.push(ItemFact {
                ports: vec![(position(label.position), Contact::Anchor)],
                text: label.text.clone(),
                ..fact(id(label.uuid, 0), Kind::Label(label.kind))
            }),
            _ => {}
        }
    }

    items.sort_by_key(|item| item.id);
    let islands = build_islands(&items);
    SheetIslands { items, islands }
}

fn fact(id: Uuid, kind: Kind) -> ItemFact {
    ItemFact {
        id,
        kind,
        symbol: None,
        sheet: None,
        ports: Vec::new(),
        segment: None,
        pins: Vec::new(),
        jumpered: Vec::new(),
        text: String::new(),
        output_shape: false,
    }
}

fn position(point: Point) -> Position {
    (point.x.to_i64(), point.y.to_i64())
}

/// A symbol's orientation (KiCad's `TRANSFORM`): rotation from `(at x y angle)`, then mirroring.
pub(crate) fn transform(symbol: &PlacedSymbol) -> [i64; 4] {
    let mut matrix: [i64; 4] = match symbol.rotation.rem_euclid(360) {
        90 => [0, 1, -1, 0],
        180 => [-1, 0, 0, -1],
        270 => [0, -1, 1, 0],
        _ => [1, 0, 0, 1],
    };

    let mirror = match symbol.mirror {
        Mirror::X => Some([1, 0, 0, -1]),
        Mirror::Y => Some([-1, 0, 0, 1]),
        Mirror::None => None,
    };

    // KiCad's SetOrientation: the new matrix is the old one with the mirror applied.
    if let Some([t1, t2, t3, t4]) = mirror {
        let [m1, m2, m3, m4] = matrix;
        matrix = [m1 * t1 + m3 * t2, m2 * t1 + m4 * t2, m1 * t3 + m3 * t4, m2 * t3 + m4 * t4];
    }

    matrix
}

/// Where a library point lands on the sheet. Library coordinates point Y up, so their Y is
/// negated first, as KiCad does when it reads a library.
pub(crate) fn place(symbol: &PlacedSymbol, matrix: [i64; 4], point: Point) -> Position {
    let (x, y) = (point.x.to_i64(), -point.y.to_i64());
    let [x1, y1, x2, y2] = matrix;
    (symbol.position.x.to_i64() + x1 * x + y1 * y, symbol.position.y.to_i64() + x2 * x + y2 * y)
}

/// The pins of symbol use `index`, grouped as KiCad groups them: pins with the same number at
/// the same place (or anywhere, for symbols whose duplicate numbers are jumpers) are one item.
fn pin_items(
    design: &Design<'_>,
    index: usize,
    placed: &PlacedSymbol,
    placed_id: Uuid,
    made_up: &mut MadeUp,
    items: &mut Vec<ItemFact>,
) {
    let use_ = &design.symbols[index];
    let Some(lib) = use_.lib_symbol else { return };
    let matrix = transform(placed);
    let unit = use_.unit;

    // Placed pins' records by number, in file order, for library pins in turn: the UUID, if one
    // is recorded, and the alternate selected.
    type Record<'a> = (Option<Uuid>, Option<&'a str>);
    let mut records: HashMap<&str, Vec<Record<'_>>> = HashMap::new();

    for pin in &placed.pins {
        let id = Some(pin.uuid).filter(|id| !id.is_nil());
        let alternate = pin.alternate.as_deref().filter(|a| !a.is_empty());
        records.entry(pin.number.as_str()).or_default().push((id, alternate));
    }

    let mut taken: HashMap<&str, usize> = HashMap::new();
    let mut groups: HashMap<(String, Position), usize> = HashMap::new();
    let mut numbers: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let join_apart = lib.duplicate_pin_numbers_are_jumpers;
    let start = items.len();

    for (pin_unit, pin) in library_pins(lib, placed.body_style) {
        // Only pins of the unit this use shows.
        if pin_unit != 0 && unit != 0 && i64::from(pin_unit) != i64::from(unit) {
            continue;
        }

        let seen = taken.entry(pin.number.as_str()).or_default();
        let (id, alternate) = records
            .get(pin.number.as_str())
            .and_then(|r| r.get(*seen))
            .copied()
            .unwrap_or_default();
        *seen += 1;
        let id = id.unwrap_or_else(|| made_up.pin(placed_id, &pin.number, *seen));
        let place = place(placed, matrix, pin.position);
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
        .filter(move |unit| {
            unit.body_style == 0 || i64::from(unit.body_style) == i64::from(body_style)
        })
        .flat_map(|unit| {
            unit.items.iter().filter_map(|item| item.as_pin()).map(move |pin| (unit.unit, pin))
        })
}

/// UUIDs made up for items and pins a schematic does not record them for (KiCad gives them
/// random ones).
///
/// They are version 8 UUIDs, which KiCad never writes (its own are version 4, or legacy
/// timestamps), so they cannot be mistaken for the file's; one already made up is increased until
/// it is new.
#[derive(Default)]
struct MadeUp {
    seen: HashSet<Uuid>,
}

impl MadeUp {
    /// A stable UUID for occurrence `occurrence` of pin `number` of the symbol `symbol`.
    fn pin(&mut self, symbol: Uuid, number: &str, occurrence: usize) -> Uuid {
        self.derive(symbol, number.bytes().chain(occurrence.to_le_bytes()))
    }

    /// `uuid`, or, if it is not recorded ([`Uuid::NIL`]), a stable UUID for part `part` (0 for
    /// the item itself) of item `index` of the schematic whose UUID is `schematic`.
    fn item(&mut self, uuid: Uuid, schematic: Uuid, index: usize, part: usize) -> Uuid {
        if uuid.is_nil() {
            self.derive(schematic, index.to_le_bytes().into_iter().chain(part.to_le_bytes()))
        } else {
            uuid
        }
    }

    /// A new version 8 UUID from `base` and a hash of `key`.
    fn derive(&mut self, base: Uuid, key: impl IntoIterator<Item = u8>) -> Uuid {
        let mut bytes = base.0;
        let mut hash: u64 = 0xcbf2_9ce4_8422_2325;

        for byte in key {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }

        for (slot, byte) in bytes[8..].iter_mut().zip(hash.to_le_bytes()) {
            *slot ^= byte;
        }

        let mut id = version_8(Uuid(bytes));

        while !self.seen.insert(id) {
            id.increment();
            id = version_8(id);
        }

        id
    }
}

/// `uuid` marked as a version 8 (custom) UUID.
fn version_8(mut uuid: Uuid) -> Uuid {
    uuid.0[6] = (uuid.0[6] & 0x0f) | 0x80;
    uuid.0[8] = (uuid.0[8] & 0x3f) | 0x80;
    uuid
}

/// Whether `point` lies on the segment `a`–`b` (KiCad's `SEG::Contains`: within a squared
/// distance of 3).
fn on_segment(a: Position, b: Position, point: Position) -> bool {
    let (ab_x, ab_y) = (i128::from(b.0 - a.0), i128::from(b.1 - a.1));
    let (ap_x, ap_y) = (i128::from(point.0 - a.0), i128::from(point.1 - a.1));
    let e = ap_x * ab_x + ap_y * ab_y;

    let squared = if e <= 0 {
        ap_x * ap_x + ap_y * ap_y
    } else {
        let f = ab_x * ab_x + ab_y * ab_y;

        if e >= f {
            let (bp_x, bp_y) = (i128::from(point.0 - b.0), i128::from(point.1 - b.1));
            bp_x * bp_x + bp_y * bp_y
        } else {
            let cross = (ab_x * ap_y - ab_y * ap_x) as f64;
            (cross * cross / f as f64).round() as i128
        }
    };

    squared <= 3
}

/// A connection point of an item at a position.
struct Port {
    item: usize,
    contact: Contact,
}

/// Unites items that meet (KiCad's `BuildScreenIslands`).
fn build_islands(items: &[ItemFact]) -> Vec<Island> {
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
    // to right; segments are active from their leftmost x to their rightmost.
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

    for (&position, ports) in &mut points {
        while let Some(&(min_x, max_x, index)) = segments.get(next)
            && min_x <= position.0
        {
            active.push((max_x, index));
            next += 1;
        }

        active.retain(|(max_x, _)| *max_x >= position.0);

        for &(_, index) in &active {
            let Some((a, b)) = items[index].segment else { continue };

            if position != a && position != b && on_segment(a, b, position) {
                let contact =
                    if items[index].kind == Kind::Bus { Contact::Bus } else { Contact::Wire };
                ports.push(Port { item: index, contact });
            }
        }

        let has_bus = ports.iter().any(|p| p.contact == Contact::Bus);

        for port in ports.iter_mut() {
            if port.contact == Contact::Entry && has_bus {
                port.contact = Contact::BusSide;
            } else if items[port.item].kind == Kind::Junction && has_bus {
                port.contact = Contact::Bus;
            }
        }

        for (first, a) in ports.iter().enumerate() {
            for b in &ports[first + 1..] {
                if a.item != b.item && a.contact.propagates(b.contact) {
                    sets.unite(a.item, b.item);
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
    fn made_up_pin_uuids() {
        let mut made_up = MadeUp::default();
        let symbol = Uuid([0x11; 16]);
        let first = made_up.pin(symbol, "1", 1);

        assert_eq!((first.0[6] >> 4, first.0[8] >> 6), (8, 0b10));
        assert_ne!(made_up.pin(symbol, "2", 1), first);

        // The same pin of a symbol with the same UUID gets a new one.
        let again = made_up.pin(symbol, "1", 1);
        assert_ne!(again, first);
        assert_eq!((again.0[6] >> 4, again.0[8] >> 6), (8, 0b10));
    }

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
