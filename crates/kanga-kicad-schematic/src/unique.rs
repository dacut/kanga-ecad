//! Repeated UUIDs, made unique as KiCad makes them when it reads a schematic.

use {
    crate::{Item, Schematic},
    kanga_kicad_common::Uuid,
    std::collections::HashSet,
};

/// Before this version, KiCad wrote the symbol's UUID for each of its pins, so it ignores pin
/// UUIDs from older files.
const PIN_UUIDS: u32 = 20210126;

impl Schematic {
    /// Makes the UUIDs in this schematic unique, as KiCad's parser does (`parseKIID`): in file
    /// order, a UUID already read is increased ([`Uuid::increment`]) until it is one not yet read.
    /// Returns whether any UUID changed.
    ///
    /// The file's own UUID comes first, then each item's, with a placed symbol's pins and a
    /// sheet's pins after it, and a table's cells after the table. UUIDs that are not recorded
    /// ([`Uuid::NIL`]) are left alone, as are group members, which keep naming the items they
    /// were written for.
    pub fn make_uuids_unique(&mut self) -> bool {
        let mut seen = Seen::default();
        seen.take(&mut self.uuid);
        let pin_uuids = self.version >= PIN_UUIDS;

        for item in &mut self.items {
            match item {
                Item::Symbol(symbol) => {
                    seen.take(&mut symbol.uuid);

                    if pin_uuids {
                        for pin in &mut symbol.pins {
                            seen.take(&mut pin.uuid);
                        }
                    }
                }
                Item::Sheet(sheet) => {
                    seen.take(&mut sheet.uuid);

                    for pin in &mut sheet.pins {
                        seen.take(&mut pin.uuid);
                    }
                }
                Item::Table(table) => {
                    seen.take(&mut table.uuid);

                    for cell in &mut table.cells {
                        seen.take(&mut cell.content.uuid);
                    }
                }
                Item::Line(item) => seen.take(&mut item.uuid),
                Item::BusEntry(item) => seen.take(&mut item.uuid),
                Item::Junction(item) => seen.take(&mut item.uuid),
                Item::NoConnect(item) => seen.take(&mut item.uuid),
                Item::Shape(item) => seen.take(&mut item.uuid),
                Item::RuleArea(item) => seen.take(&mut item.uuid),
                Item::Text(item) => seen.take(&mut item.uuid),
                Item::Label(item) => seen.take(&mut item.uuid),
                Item::TextBox(item) => seen.take(&mut item.uuid),
                Item::Image(item) => seen.take(&mut item.uuid),
                Item::Group(item) => seen.take(&mut item.uuid),
                Item::Invalid(_) => {}
            }
        }

        seen.changed
    }
}

/// The UUIDs read so far.
#[derive(Default)]
struct Seen {
    uuids: HashSet<Uuid>,
    changed: bool,
}

impl Seen {
    /// Reads `uuid`, increasing it first if it was read before.
    fn take(&mut self, uuid: &mut Uuid) {
        if uuid.is_nil() {
            return;
        }

        while self.uuids.contains(uuid) {
            uuid.increment();
            self.changed = true;
        }

        self.uuids.insert(*uuid);
    }
}

#[cfg(test)]
mod tests {
    use crate::{Item, Schematic};

    #[test]
    fn repeated_uuids() {
        let source = r#"(kicad_sch (version 20250114) (generator "eeschema")
            (uuid "00000000-0000-0000-0000-0000000000ff") (paper "A4") (lib_symbols)
            (junction (at 0 0) (diameter 0) (color 0 0 0 0)
                (uuid "00000000-0000-0000-0000-0000000000ff"))
            (junction (at 1 0) (diameter 0) (color 0 0 0 0)
                (uuid "00000000-0000-0000-0000-0000000000ff"))
            (junction (at 2 0) (diameter 0) (color 0 0 0 0)
                (uuid "00000000-0000-0000-0000-000000000100")))"#;
        let mut schematic = Schematic::parse(source).unwrap();
        assert!(schematic.make_uuids_unique());

        let uuids: Vec<String> =
            schematic.items.iter().filter_map(Item::uuid).map(ToString::to_string).collect();
        assert_eq!(
            uuids,
            [
                "00000000-0000-0000-0000-000000000100",
                "00000000-0000-0000-0000-000000000101",
                "00000000-0000-0000-0000-000000000102",
            ]
        );
        assert!(!schematic.make_uuids_unique());
    }
}
