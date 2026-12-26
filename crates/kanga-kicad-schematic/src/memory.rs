//! How much memory a schematic takes.

use kanga_kicad_sexpr::{Atom, Value};

/// The most that an atom takes. Some are kept as they were read, or in lists of their own.
const ATOM: u64 = 72;

/// The most that a step takes in the path of a sheet or symbol, which starts with a `/`: its UUID,
/// in a list that is growing.
const STEP: u64 = 48;

/// The most that a filter for footprints takes besides its text. A field has any number of them,
/// with spaces in between.
const FILTER: u64 = 80;

/// The most that a list takes, besides what is in it: a pin, a field, a point, and so on.
const LIST: u64 = 400;

/// The most that an item or a symbol definition takes, besides what is in it. All of them have
/// room for everything that they can have.
const ITEM: u64 = 2_200;

/// The most memory that the schematic read from `(kicad_sch ...)` takes, in bytes, roughly.
pub(crate) fn schematic_memory(value: &Value) -> u64 {
    let lists = value.as_list().into_iter().flat_map(|list| &list.items).filter_map(Value::as_list);
    let items = lists.map(|item| {
        let symbols = if item.is("lib_symbols") { &item.items } else { [].as_slice() };
        1 + symbols.iter().filter(|symbol| symbol.as_list().is_some()).count() as u64
    });

    items.sum::<u64>() * ITEM + value_memory(value)
}

fn value_memory(value: &Value) -> u64 {
    match value {
        // Twice for texts that end up in a list that is growing.
        Value::Atom(atom) => {
            ATOM + 2 * atom.text().len() as u64 + STEP * count(atom.text(), |byte| byte == b'/')
        }
        Value::List(list) => {
            // The name and the value can be quoted or not, and come after `private`.
            let texts = || list.items.iter().filter_map(Value::as_atom).map(Atom::text);
            let filters = if texts().any(|text| text == "ki_fp_filters") {
                texts().map(|text| count(text, |byte| byte.is_ascii_whitespace())).sum()
            } else {
                0
            };
            LIST + FILTER * filters + list.items.iter().map(value_memory).sum::<u64>()
        }
    }
}

/// How many bytes of `text` are such.
fn count(text: &str, is_such: impl Fn(u8) -> bool) -> u64 {
    text.bytes().filter(|&byte| is_such(byte)).count() as u64
}
