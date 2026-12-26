//! Repeated and missing UUIDs, replaced when a schematic is read.

use {
    crate::{Item, Schematic},
    kanga_kicad_common::Uuid,
    std::collections::HashMap,
};

impl Schematic {
    /// Makes the UUIDs in this schematic unique, as KiCad's parser does (`parseKIID`): in file
    /// order, a UUID already read is increased ([`Uuid::increment`]) until it is one not yet read.
    /// Returns whether any UUID changed.
    ///
    /// The file's own UUID comes first, then each item's, with a placed symbol's pins and a
    /// sheet's pins after it, and a table's cells after the table. Group members are left alone,
    /// and keep naming the items they were written for.
    ///
    /// Items whose UUIDs are not recorded ([`Uuid::NIL`]) then get one that depends on their place
    /// in the file ([`Uuid::derive`]). KiCad gives them random ones.
    pub fn make_uuids_unique(&mut self) -> bool {
        let mut seen = SeenUuids::default();
        let mut changed = false;
        let mut has_missing = false;

        seen.add(&mut self.uuid.clone());
        self.for_each_item_uuid(|_, uuid| {
            if uuid.is_nil() {
                has_missing = true;
                return;
            }
            changed |= seen.add(uuid);
        });

        if has_missing {
            let file = self.uuid;
            self.for_each_item_uuid(|index, uuid| {
                if uuid.is_nil() {
                    *uuid = file.derive(index.to_be_bytes());
                    seen.add(uuid);
                }
            });
        }

        changed || has_missing
    }

    /// Calls a function with the UUID of each item and its parts, in file order, and how many came
    /// before it.
    fn for_each_item_uuid(&mut self, mut function: impl FnMut(u64, &mut Uuid)) {
        let mut index = 0;
        let mut visit = |uuid: &mut Uuid| {
            function(index, uuid);
            index += 1;
        };

        for item in &mut self.items {
            match item {
                Item::Symbol(symbol) => {
                    visit(&mut symbol.uuid);
                    symbol.pins.iter_mut().for_each(|pin| visit(&mut pin.uuid));
                }
                Item::Sheet(sheet) => {
                    visit(&mut sheet.uuid);
                    sheet.pins.iter_mut().for_each(|pin| visit(&mut pin.uuid));
                }
                Item::Table(table) => {
                    visit(&mut table.uuid);
                    table.cells.iter_mut().for_each(|cell| visit(&mut cell.content.uuid));
                }
                Item::Line(item) => visit(&mut item.uuid),
                Item::BusEntry(item) => visit(&mut item.uuid),
                Item::Junction(item) => visit(&mut item.uuid),
                Item::NoConnect(item) => visit(&mut item.uuid),
                Item::Shape(item) => visit(&mut item.uuid),
                Item::RuleArea(item) => visit(&mut item.uuid),
                Item::Text(item) => visit(&mut item.uuid),
                Item::Label(item) => visit(&mut item.uuid),
                Item::TextBox(item) => visit(&mut item.uuid),
                Item::Image(item) => visit(&mut item.uuid),
                Item::Group(item) => visit(&mut item.uuid),
                Item::Invalid(_) => {}
            }
        }
    }
}

/// The UUIDs already read. Each has one that comes after it, where to look for the next that is not
/// yet read: all from the UUID up to that one are. Without this, a file that repeats the same UUID
/// takes a time that grows with the square of its size.
#[derive(Default)]
struct SeenUuids(HashMap<Uuid, Uuid>);

impl SeenUuids {
    /// Adds a UUID, increased until it is one not yet read. Returns whether it changed.
    fn add(&mut self, uuid: &mut Uuid) -> bool {
        let read = *uuid;

        while let Some(&next) = self.0.get(uuid) {
            *uuid = next;
        }

        let free = *uuid;
        let mut next = free;
        next.increment();
        self.0.insert(free, next);

        // All those passed on the way lead here now.
        let mut passed = read;

        while passed != free {
            passed = self.0.insert(passed, next).unwrap_or(free);
        }

        read != free
    }
}

#[cfg(test)]
mod tests {
    use {
        crate::{Item, Junction, Schematic},
        kanga_kicad_common::Uuid,
        std::collections::HashSet,
    };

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

    /// Many UUIDs that repeat, in files that would take minutes if each were counted up from the
    /// start.
    #[test]
    fn many_repeated_uuids() {
        const COUNT: u32 = 100_000;

        let mut schematic = Schematic::new();
        schematic.uuid = Uuid::from_legacy_timestamp(1);
        // Two that repeat, of which the first runs into the second, and one that is as high as they
        // get.
        let uuid = |index| [10, COUNT / 2, u32::MAX][index as usize % 3];
        let junction = |index| {
            Item::Junction(Junction {
                uuid: Uuid::from_legacy_timestamp(uuid(index)),
                ..Junction::default()
            })
        };
        schematic.items = (0..COUNT).map(junction).collect();
        // The simple way, for a few.
        let few = Schematic { items: schematic.items[..3_000].to_vec(), ..schematic.clone() };
        let mut seen = HashSet::from([few.uuid]);
        let expected = few.items.iter().filter_map(Item::uuid).map(|uuid| {
            let mut uuid = *uuid;
            while !seen.insert(uuid) {
                uuid.increment();
            }
            uuid
        });
        let expected: Vec<_> = expected.collect();

        assert!(schematic.make_uuids_unique());
        let uuids: Vec<_> = schematic.items.iter().filter_map(Item::uuid).copied().collect();
        assert_eq!(uuids[..3_000], expected);
        assert_eq!(uuids.iter().collect::<HashSet<_>>().len(), COUNT as usize);
        assert!(!schematic.make_uuids_unique());
    }

    #[test]
    fn missing_uuids() {
        let source = r#"(kicad_sch (version 20250114) (generator "eeschema")
            (uuid "00000000-0000-0000-0000-0000000000ff") (paper "A4") (lib_symbols)
            (junction (at 0 0) (diameter 0) (color 0 0 0 0))
            (junction (at 1 0) (diameter 0) (color 0 0 0 0)
                (uuid "00000000-0000-0000-0000-000000000100"))
            (junction (at 2 0) (diameter 0) (color 0 0 0 0)))"#;
        let read = || {
            let mut schematic = Schematic::parse(source).unwrap();
            assert!(schematic.make_uuids_unique());
            assert!(!schematic.make_uuids_unique());
            schematic.items.iter().filter_map(Item::uuid).copied().collect::<Vec<_>>()
        };

        let uuids = read();
        assert!(uuids.iter().all(|uuid| !uuid.is_nil()));
        assert_ne!(uuids[0], uuids[2]);
        assert_eq!(uuids[1].to_string(), "00000000-0000-0000-0000-000000000100");
        assert_eq!(uuids, read());
    }
}
