//! The names of nets, and those that pins give them.

use {
    kanga_kicad_common::{Budget, OverBudget},
    kanga_kicad_net_name::{escape_net_name, escaped_len},
    std::rc::Rc,
};

/// A name, or a part of one, that everything it is needed for shares. The memory for each is reserved
/// when it is made, but not for its copies, which only refer to it.
pub(crate) type Name = Rc<str>;

/// Text as a name.
pub(crate) fn new_name(text: &str, budget: &Budget) -> Result<Name, OverBudget> {
    budget.spend_all([2 * size_of::<usize>(), text.len()])?;
    Ok(text.into())
}

/// A name made of some parts.
pub(crate) fn joined_name(parts: &[&str], budget: &Budget) -> Result<Name, OverBudget> {
    let length = parts.iter().map(|part| part.len()).fold(0, usize::saturating_add);
    let _loan = budget.lend(length)?;
    new_name(&parts.concat(), budget)
}

/// Text as part of the name of a net.
pub(crate) fn escaped_name(text: &str, budget: &Budget) -> Result<Name, OverBudget> {
    let _loan = budget.lend(escaped_len(text).saturating_mul(2))?;
    new_name(&escape_net_name(text), budget)
}

/// What naming a net after a pin needs to know about the pin (KiCad's `PIN_NAME_FACT`).
pub(crate) struct PinNameFact<'a> {
    /// The library pin's name.
    pub name: &'a str,

    /// The pin's number as shown.
    pub shown_number: &'a str,

    /// The pin's number.
    pub number: &'a str,

    /// The first pad the pin stands for.
    pub pad_number: &'a str,

    /// Whether the pin is a no-connect pin.
    pub no_connect: bool,

    /// Whether another pin of the symbol has the same name, or this name is shown by a pin with
    /// another number.
    pub duplicate_name: bool,
}

/// The symbol a pin belongs to, for naming its net (KiCad's `PIN_NAME_REFERENCE`).
pub(crate) struct PinNameReference<'a> {
    /// The reference with the sheet suffix, or empty if the symbol has no instance there.
    pub reference: &'a str,

    /// The reference with the unit.
    pub reference_with_unit: &'a str,

    /// The symbol's UUID, as text.
    pub symbol_uuid: &'a str,

    /// A 32-bit hash of the symbol's UUID, which names nets of unannotated symbols.
    pub uuid_hash: u32,
}

/// The most bytes that [`pin_net_name`] makes a name of.
pub(crate) fn pin_net_name_max_len(
    pin: &PinNameFact<'_>,
    reference: &PinNameReference<'_>,
) -> usize {
    let references = reference.reference.len().max(reference.reference_with_unit.len());
    let number = escaped_len(pin.number).max(escaped_len(pin.pad_number));
    let written = "unconnected-(-01234567-Pad)".len() + reference.symbol_uuid.len();
    [references, number, escaped_len(pin.name)].into_iter().fold(written, usize::saturating_add)
}

/// The name a pin gives a net that nothing else names (KiCad's `RenderPinNetName`):
/// `Net-(R1-Pad2)`, `Net-(U1A-IN)`, or, for an unconnected pin, `unconnected-(R1-Pad2)`.
pub(crate) fn pin_net_name(
    pin: &PinNameFact<'_>,
    reference: &PinNameReference<'_>,
    unconnected: bool,
) -> String {
    let unconnected = unconnected || pin.no_connect;
    let mut name = String::from(if unconnected { "unconnected-(" } else { "Net-(" });

    if reference.reference.is_empty() || reference.reference.ends_with('?') {
        let number = if pin.pad_number != pin.shown_number && !pin.pad_number.is_empty() {
            pin.pad_number
        } else {
            pin.number
        };

        if reference.reference.is_empty() {
            name.push_str(reference.symbol_uuid);
        } else {
            name.push_str(reference.reference);
            name.push_str(&format!("-{:08x}", reference.uuid_hash));
        }

        name.push_str("-Pad");
        name.push_str(number);
        name.push(')');
    } else if !pin.name.is_empty() && pin.name != pin.shown_number {
        // Pin names may repeat across units; pad numbers are unique across the symbol.
        name.push_str(reference.reference_with_unit);
        name.push('-');
        name.push_str(&escape_net_name(pin.name));

        if unconnected || pin.duplicate_name {
            name.push_str("-Pad");
            name.push_str(&escape_net_name(pin.pad_number));
        }

        name.push(')');
    } else {
        name.push_str(reference.reference);
        name.push_str("-Pad");
        name.push_str(&escape_net_name(pin.pad_number));
        name.push(')');
    }

    name
}

/// A 32-bit hash of a UUID for naming nets of unannotated symbols, standing in for KiCad's
/// `KIID::Hash` (Boost's `hash_value`, which differs between Boost versions): the bytes
/// combined as Boost's `hash_combine` did.
pub(crate) fn uuid_hash(bytes: &[u8; 16]) -> u32 {
    let mut seed: u64 = 0;

    for &byte in bytes {
        seed ^= u64::from(byte)
            .wrapping_add(0x9e37_79b9)
            .wrapping_add(seed << 6)
            .wrapping_add(seed >> 2);
    }

    (seed & 0xffff_ffff) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fact<'a>(name: &'a str, number: &'a str) -> PinNameFact<'a> {
        PinNameFact {
            name,
            shown_number: number,
            number,
            pad_number: number,
            no_connect: false,
            duplicate_name: false,
        }
    }

    fn reference<'a>(reference: &'a str, with_unit: &'a str) -> PinNameReference<'a> {
        PinNameReference {
            reference,
            reference_with_unit: with_unit,
            symbol_uuid: "u",
            uuid_hash: 0xabc,
        }
    }

    #[test]
    fn pin_names() {
        assert_eq!(pin_net_name(&fact("", "2"), &reference("R1", "R1"), false), "Net-(R1-Pad2)");
        assert_eq!(
            pin_net_name(&fact("2", "2"), &reference("R1", "R1"), true),
            "unconnected-(R1-Pad2)"
        );
        assert_eq!(
            pin_net_name(&fact("IN+", "3"), &reference("U1", "U1A"), false),
            "Net-(U1A-IN+)"
        );
        assert_eq!(
            pin_net_name(&fact("IN+", "3"), &reference("U1", "U1A"), true),
            "unconnected-(U1A-IN+-Pad3)"
        );
        assert_eq!(
            pin_net_name(&fact("A/B", "3"), &reference("U1", "U1A"), false),
            "Net-(U1A-A{slash}B)"
        );
        assert_eq!(
            pin_net_name(&fact("", "1"), &reference("R?", "R?"), false),
            "Net-(R?-00000abc-Pad1)"
        );
        assert_eq!(pin_net_name(&fact("", "1"), &reference("", ""), false), "Net-(u-Pad1)");
        assert_eq!(escape_net_name("a/b\nc"), "a{slash}bc");
    }
}
