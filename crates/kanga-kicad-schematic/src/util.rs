//! Helpers shared by the schematic items.

use {
    kanga_kicad_common::{CustomProperties, Point, Stroke, Uuid},
    kanga_kicad_sexpr::{Context, DecodeError, EncodeError, List, ListDecoder, pair},
};

/// A stroke read from a `(stroke ...)` list starts from KiCad's 6 mil default line. (Without
/// the list, items keep a zero width.)
pub(crate) fn decode_stroke(d: &ListDecoder<'_>, ctx: &Context) -> Result<Stroke, DecodeError> {
    let mut stroke =
        Stroke { width: kanga_kicad_common::SchCoord::from_mils(6), ..Stroke::default() };
    stroke.update_from(d.value(), ctx)?;
    Ok(stroke)
}

/// Reads `(name x y)`.
pub(crate) fn decode_point(mut d: ListDecoder<'_>, ctx: &Context) -> Result<Point, DecodeError> {
    let point = Point::decode_from(&mut d, ctx)?;
    d.finish()?;
    Ok(point)
}

/// Builds `(name x y)`.
pub(crate) fn point_list(name: &str, point: &Point, ctx: &Context) -> Result<List, EncodeError> {
    let mut list = List::named(name)?;
    point.encode_into(&mut list, ctx)?;
    Ok(list)
}

/// Appends `(uuid ...)`, `(locked yes)` (if locked), and the custom properties: the tail most
/// schematic items share. (KiCad writes the UUID even when it is nil, except on shapes.)
pub(crate) fn push_tail(
    list: &mut List,
    uuid: &Uuid,
    locked: bool,
    custom: &CustomProperties,
    ctx: &Context,
) -> Result<(), EncodeError> {
    list.push(pair("uuid", uuid, ctx)?);

    if locked {
        list.push(pair("locked", &true, ctx)?);
    }

    custom.encode_into(list, ctx)
}
