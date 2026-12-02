//! A pad's drill.

use {
    kanga_kicad_board_item::point_list,
    kanga_kicad_common::{PcbCoord, PcbPoint},
    kanga_kicad_sexpr::{Atom, Context, EncodeError, List, ToSexpr},
};

/// The shape of a drilled hole.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum DrillShape {
    /// A round hole.
    #[default]
    Circle,

    /// A slot. Written `oval`.
    Oblong,
}

/// A pad's hole: `(drill [oval] w [h] [(offset x y)])`.
///
/// The offset written in `(drill ...)` belongs to the pad's copper shape, so it is
/// [`Pad::offset`](crate::Pad::offset) rather than part of the drill.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Drill {
    /// The hole's shape.
    pub shape: DrillShape,

    /// The hole's size: its diameter in both `x` and `y` for a round hole, or the slot's width
    /// and height. Zero for a pad without a hole.
    pub size: PcbPoint,
}

/// Builds `(drill [oval] w [h] [(offset x y)])` as KiCad's pad writer does: the height only when
/// it differs from the width, and sizes only when positive.
pub(crate) fn encode_drill(
    drill: &Drill,
    offset: Option<&PcbPoint>,
    ctx: &Context,
) -> Result<List, EncodeError> {
    let mut list = List::named("drill")?;

    if drill.shape == DrillShape::Oblong {
        list.push(Atom::symbol("oval")?);
    }

    let PcbPoint { x, y } = drill.size;

    if x > PcbCoord::ZERO {
        list.push(x.to_sexpr(ctx)?);
    }

    if y > PcbCoord::ZERO && x != y {
        list.push(y.to_sexpr(ctx)?);
    }

    if let Some(offset) = offset {
        list.push(point_list("offset", offset, ctx)?);
    }

    Ok(list)
}
