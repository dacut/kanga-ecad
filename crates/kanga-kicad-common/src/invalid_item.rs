//! Items that could not be read.

use {
    crate::Uuid,
    kanga_kicad_sexpr::{DecodeError, Location, Locator, Value},
};

/// An item of a schematic or board that lenient parsing could not read, kept as written and
/// written back unchanged.
#[derive(Clone, Debug, PartialEq)]
pub struct InvalidItem {
    /// Why it could not be read.
    pub error: DecodeError,

    /// Where in the source the problem is, if known.
    pub location: Option<Location>,

    /// The item's S-expression, as read.
    pub value: Value,
}

impl InvalidItem {
    /// Records `value`, which failed to decode with `error`. The location is left for
    /// [`locate`](Self::locate), as decoding does not have the source.
    pub fn new(value: &Value, error: DecodeError) -> Self {
        Self { error, location: None, value: value.clone() }
    }

    /// Sets the location, using a locator for the text the item was parsed from.
    pub fn locate(&mut self, locator: &mut Locator<'_>) {
        self.location = self.error.span().map(|span| locator.locate(span.start));
    }

    /// The item's UUID, if that much can be read, so that what refers to the item (such as a
    /// group) can be kept. Older boards have it as `(tstamp ...)`, or, in groups and generators,
    /// `(id ...)`.
    pub fn uuid(&self) -> Option<Uuid> {
        let list = self.value.as_list()?;
        let id = || list.child("id").filter(|_| list.is("group") || list.is("generated"));

        list.child("uuid")
            .or_else(|| list.child("tstamp"))
            .or_else(id)?
            .args()
            .first()?
            .as_atom()?
            .text()
            .parse()
            .ok()
    }
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_sexpr::parse};

    fn invalid(source: &str) -> InvalidItem {
        let value = parse(source).unwrap();
        let mut item = InvalidItem::new(&value, DecodeError::invalid("bad", &value));
        item.locate(&mut Locator::new(source));
        item
    }

    #[test]
    fn uuids_and_locations() {
        let item = invalid("\n (x (uuid \"00000000-0000-0000-0000-000000000001\") (bogus))");
        assert_eq!(item.uuid().unwrap().to_string(), "00000000-0000-0000-0000-000000000001");
        assert_eq!(item.location.unwrap().to_string(), "2:2");

        let id = "00000000-0000-0000-0000-000000000002";

        for source in ["(via (tstamp ID))", "(group \"\" (id ID))", "(generated (id ID))"] {
            let uuid = invalid(&source.replace("ID", id)).uuid();
            assert_eq!(uuid, Some(id.parse().unwrap()), "{source}");
        }

        for source in ["(x (id 3))", "(x)", "(x (uuid))", "(x (uuid \"zz\"))", "(x (uuid (y)))"] {
            assert_eq!(invalid(source).uuid(), None, "{source}");
        }
    }
}
