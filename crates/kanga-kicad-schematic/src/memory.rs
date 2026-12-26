//! How much memory a schematic takes.

use kanga_kicad_sexpr::Value;

/// The most that an atom takes. Some are kept as they were read, or in lists of their own.
const ATOM: u64 = 72;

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
        Value::Atom(atom) => ATOM + 2 * atom.text().len() as u64,
        Value::List(list) => LIST + list.items.iter().map(value_memory).sum::<u64>(),
    }
}
