//! Helpers shared by the encoders and decoders.

use {
    kanga_kicad_common::{PcbCoord, Point, Uuid},
    kanga_kicad_sexpr::{
        Context, DecodeError, EncodeError, Entry, FileFormat, List, ListDecoder, Value, pair,
    },
};

/// A point in board units.
pub(crate) type Pt = Point<PcbCoord>;

/// Reads `(name x y)`.
pub(crate) fn decode_point(mut d: ListDecoder<'_>, ctx: &Context) -> Result<Pt, DecodeError> {
    let point = Pt::decode_from(&mut d, ctx)?;
    d.finish()?;
    Ok(point)
}

/// Builds `(name x y)`.
pub(crate) fn point_list(name: &str, point: &Pt, ctx: &Context) -> Result<List, EncodeError> {
    let mut list = List::named(name)?;
    point.encode_into(&mut list, ctx)?;
    Ok(list)
}

/// Reads `(uuid "...")`, or the legacy `(tstamp ...)`.
///
/// KiCad gives an item whose UUID it cannot read a random one instead, so a malformed UUID is read
/// as none: the item gets a new UUID when KiCad next loads it, as it would have anyway.
pub(crate) fn decode_uuid(d: ListDecoder<'_>, ctx: &Context) -> Result<Option<Uuid>, DecodeError> {
    let text: String = d.single(ctx)?;
    Ok(text.parse().ok())
}

/// Appends `(uuid "...")` if there is a UUID.
pub(crate) fn push_uuid(
    list: &mut List,
    uuid: Option<Uuid>,
    ctx: &Context,
) -> Result<(), EncodeError> {
    if let Some(uuid) = uuid {
        list.push(pair("uuid", &uuid, ctx)?);
    }

    Ok(())
}

/// Reads one of KiCad's "maybe absent" booleans in the board parser's form
/// (`parseMaybeAbsentBool`): a bare flag or `(flag)` is `default`, and `(flag yes)`,
/// `(flag true)`, `(flag no)`, and `(flag false)` are explicit.
pub(crate) fn maybe_absent_bool(
    entry: Entry<'_>,
    default: bool,
    ctx: &Context,
) -> Result<bool, DecodeError> {
    if let Entry::List(d) = &entry {
        match d.peek().and_then(Value::as_symbol) {
            Some("true") => return d.clone().finish_after_one().map(|()| true),
            Some("false") => return d.clone().finish_after_one().map(|()| false),
            _ => {}
        }
    }

    entry.bool_or(default, ctx)
}

/// Appends `(name yes)` when `value` is set, as KiCad does for flags that default to off.
pub(crate) fn push_flag(
    list: &mut List,
    name: &str,
    value: bool,
    ctx: &Context,
) -> Result<(), EncodeError> {
    if value {
        list.push(pair(name, &true, ctx)?);
    }

    Ok(())
}

/// Whether items are being written inside a footprint, where KiCad prefixes graphic items with
/// `fp_` rather than `gr_`.
pub(crate) fn in_footprint(ctx: &Context) -> bool {
    ctx.format == FileFormat::Footprint
}

/// The head of a graphic item, `fp_{name}` in footprints and `gr_{name}` on boards.
pub(crate) fn prefixed(name: &str, ctx: &Context) -> String {
    format!("{}_{name}", if in_footprint(ctx) { "fp" } else { "gr" })
}

/// Finishing a list after skipping its one expected value.
trait FinishAfterOne {
    fn finish_after_one(self) -> Result<(), DecodeError>;
}

impl FinishAfterOne for ListDecoder<'_> {
    fn finish_after_one(mut self) -> Result<(), DecodeError> {
        self.next_value();
        self.finish()
    }
}
