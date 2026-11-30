//! Helpers shared by the encoders and decoders.

use kanga_kicad_sexpr::{
    Atom, Context, DecodeError, EncodeError, Entry, FromSexpr, List, ListDecoder, Value,
};

pub(crate) use kanga_kicad_sexpr::pair;

/// Whether the content being decoded predates format `version` (see [`Context::is_before`]).
pub(crate) fn is_before(ctx: &Context, version: u32) -> bool {
    ctx.is_before(version)
}

/// A "maybe absent" boolean (see [`Entry::bool_or`]).
pub(crate) fn maybe_absent_bool(
    entry: Entry<'_>,
    default: bool,
    ctx: &Context,
) -> Result<bool, DecodeError> {
    entry.bool_or(default, ctx)
}

/// Like [`maybe_absent_bool`], for a child list that cannot be a bare flag.
pub(crate) fn maybe_absent_bool_list(
    d: ListDecoder<'_>,
    default: bool,
    ctx: &Context,
) -> Result<bool, DecodeError> {
    Entry::List(d).bool_or(default, ctx)
}

/// Builds `(name yes)` or `(name no)`, as KiCad's `FormatBool` does.
pub(crate) fn bool_pair(name: &str, value: bool, ctx: &Context) -> Result<List, EncodeError> {
    pair(name, &value, ctx)
}

/// A bare symbol.
pub(crate) fn symbol(text: &str) -> Result<Value, EncodeError> {
    Ok(Atom::symbol(text)?.into())
}

/// Decodes the single value in a child list, e.g. the `"x"` in `(title "x")`.
pub(crate) fn single<T: FromSexpr>(d: ListDecoder<'_>, ctx: &Context) -> Result<T, DecodeError> {
    d.single(ctx)
}
