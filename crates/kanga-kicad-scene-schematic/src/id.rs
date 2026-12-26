//! IDs for the parts of items.

use {kanga_kicad_common::Uuid, kanga_scene::ItemId};

/// A part of an item on a sheet that files give no UUID.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SheetPart {
    /// The cross over a symbol or sheet that is not to be fitted.
    Cross,

    /// A field: an index in the item's properties.
    Field(u32),

    /// A pin of a symbol for which the file does not record a UUID: its position among the pins
    /// of the unit and body style in use, in the order of the symbol's definition.
    Pin(u32),
}

impl SheetPart {
    /// The part's ID in scenes, given the UUID of the item it is part of. It is always the same,
    /// and in the form of a UUID of the kind for private use (version 8), which KiCad does not use.
    pub fn id(self, parent: Uuid) -> ItemId {
        let (kind, index) = match self {
            Self::Cross => (3, 0),
            Self::Field(index) => (1, index),
            Self::Pin(index) => (2, index),
        };

        // FNV-1a, which is simple, and good enough for the few parts there are.
        let mut hash = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d_u128;
        for byte in parent.0.into_iter().chain([kind]).chain(index.to_be_bytes()) {
            hash ^= u128::from(byte);
            hash = hash.wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b);
        }

        let mut id = hash.to_be_bytes();
        id[6] = id[6] & 0x0f | 0x80;
        id[8] = id[8] & 0x3f | 0x80;
        ItemId(id)
    }
}
