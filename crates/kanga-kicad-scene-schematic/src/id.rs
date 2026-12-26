//! IDs for the parts of items.

use {kanga_kicad_common::Uuid, kanga_scene::ItemId};

/// A part of an item on a sheet that files give no UUID.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum SheetPart {
    /// The cross over a symbol or sheet that is not to be fitted.
    Cross,

    /// A field: an index in the item's properties.
    Field(u32),
}

impl SheetPart {
    /// The part's ID in scenes, given the UUID of the item it is part of. It is always the same
    /// (see [`Uuid::derive`]).
    pub fn id(self, parent: Uuid) -> ItemId {
        let (kind, index) = match self {
            Self::Cross => (3, 0),
            Self::Field(index) => (1, index),
        };
        ItemId(parent.derive([kind].into_iter().chain(index.to_be_bytes())).0)
    }
}
