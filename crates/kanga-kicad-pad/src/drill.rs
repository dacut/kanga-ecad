//! Holes: a pad's drill, back drills, and counterbores and countersinks.

use {
    kanga_kicad_board_item::point_list,
    kanga_kicad_common::{Angle, PcbCoord, PcbPoint},
    kanga_kicad_layer::Layer,
    kanga_kicad_sexpr::{
        Atom, Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr, pair,
    },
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

/// A hole drilled from one layer to another, for back drilling: `(backdrill (size d) (layers
/// "start" "end"))`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct LayerDrill {
    /// The hole's diameter.
    pub size: PcbCoord,

    /// The layer the hole starts from.
    pub start: Layer,

    /// The layer the hole ends at.
    pub end: Layer,
}

impl LayerDrill {
    /// Reads `(backdrill ...)` or `(tertiary_drill ...)` as KiCad's pad parser does. A drill with
    /// no size, or between layers that are `UNDEFINED`, is none, as KiCad does not write it.
    pub(crate) fn decode(
        mut d: ListDecoder<'_>,
        ctx: &Context,
    ) -> Result<Option<Self>, DecodeError> {
        let mut size = PcbCoord::ZERO;
        let mut layers = None;

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "size" => size = child.single(ctx)?,
                "layers" => {
                    let mut layer = || -> Result<Option<Layer>, DecodeError> {
                        let value = child.next_value().ok_or_else(|| child.missing("a layer"))?;

                        if value.as_atom().is_some_and(|atom| atom.text() == "UNDEFINED") {
                            return Ok(None);
                        }

                        Layer::from_sexpr(value, ctx).map(Some)
                    };
                    let start = layer()?;
                    let end = layer()?;
                    child.finish()?;
                    layers = start.zip(end);
                }
                _ => return Err(child.unexpected()),
            }
        }

        Ok(layers.filter(|_| size > PcbCoord::ZERO).map(|(start, end)| Self { size, start, end }))
    }

    /// Builds `(name (size d) (layers "start" "end"))`.
    pub(crate) fn encode(&self, name: &str, ctx: &Context) -> Result<List, EncodeError> {
        Ok(List::named(name)?.with(pair("size", &self.size, ctx)?).with(
            List::named("layers")?.with(self.start.to_sexpr(ctx)?).with(self.end.to_sexpr(ctx)?),
        ))
    }
}

/// How the top of a hole is machined.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PostMachiningMode {
    /// A flat-bottomed widening. `counterbore`.
    Counterbore,

    /// A conical widening. `countersink`.
    Countersink,
}

/// A counterbore or countersink on one side of a hole: `(front_post_machining counterbore (size
/// d) (depth d) (angle a))`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PostMachining {
    /// What is machined.
    pub mode: PostMachiningMode,

    /// The diameter; zero if not set. Written when positive.
    pub size: PcbCoord,

    /// The depth; zero if not set. Written when positive.
    pub depth: PcbCoord,

    /// A countersink's angle, kept to a tenth of a degree as KiCad does; zero if not set.
    /// Written when positive.
    pub angle: Angle,
}

/// Rounds an angle to the tenths of a degree KiCad keeps, returning the tenths.
fn tenths(angle: Angle) -> f64 {
    (angle.degrees() * 10.0).round()
}

impl PostMachining {
    /// Reads `(front_post_machining ...)` or `(back_post_machining ...)` as KiCad's
    /// `parsePostMachining` does. Values that are not positive are read as zero, as KiCad does
    /// not write them.
    pub(crate) fn decode(mut d: ListDecoder<'_>, ctx: &Context) -> Result<Self, DecodeError> {
        let value = d.next_value().ok_or_else(|| d.missing("counterbore or countersink"))?;
        let mode = match value.as_symbol() {
            Some("counterbore") => PostMachiningMode::Counterbore,
            Some("countersink") => PostMachiningMode::Countersink,
            _ => return Err(DecodeError::expected("counterbore or countersink", value)),
        };
        let mut machining =
            Self { mode, size: PcbCoord::ZERO, depth: PcbCoord::ZERO, angle: Angle::ZERO };

        for child in d.children() {
            let child = child?;

            match child.head() {
                "size" => machining.size = child.single(ctx)?,
                "depth" => machining.depth = child.single(ctx)?,
                "angle" => machining.angle = Angle(tenths(child.single(ctx)?) / 10.0),
                _ => return Err(child.unexpected()),
            }
        }

        machining.size = machining.size.max(PcbCoord::ZERO);
        machining.depth = machining.depth.max(PcbCoord::ZERO);

        if tenths(machining.angle) <= 0.0 {
            machining.angle = Angle::ZERO;
        }

        Ok(machining)
    }

    /// Builds `(name mode ...)`.
    pub(crate) fn encode(&self, name: &str, ctx: &Context) -> Result<List, EncodeError> {
        let mode = match self.mode {
            PostMachiningMode::Counterbore => "counterbore",
            PostMachiningMode::Countersink => "countersink",
        };
        let mut list = List::named(name)?.with(Atom::symbol(mode)?);

        if self.size > PcbCoord::ZERO {
            list.push(pair("size", &self.size, ctx)?);
        }

        if self.depth > PcbCoord::ZERO {
            list.push(pair("depth", &self.depth, ctx)?);
        }

        let angle = tenths(self.angle);

        if angle > 0.0 {
            list.push(pair("angle", &(angle / 10.0), ctx)?);
        }

        Ok(list)
    }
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

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_common::BOARD_VERSION,
        kanga_kicad_sexpr::{FileFormat, parse},
    };

    const BOARD: Context = Context::for_format(FileFormat::Board, BOARD_VERSION);

    #[test]
    fn layer_drills() {
        let decode = |src: &str| {
            let value = parse(src).unwrap();
            LayerDrill::decode(ListDecoder::new(&value, "backdrill").unwrap(), &BOARD)
        };
        let drill = decode("(backdrill (size 0.3) (layers \"B.Cu\" \"In2.Cu\"))").unwrap().unwrap();
        assert_eq!((drill.start, drill.end), (Layer::B_CU, Layer::inner_copper(2).unwrap()));
        assert_eq!(
            drill.encode("backdrill", &BOARD).unwrap().to_string(),
            "(backdrill (size 0.3) (layers \"B.Cu\" \"In2.Cu\"))"
        );

        assert_eq!(decode("(backdrill (size 0.3) (layers \"UNDEFINED\" \"B.Cu\"))").unwrap(), None);
        assert_eq!(decode("(backdrill (size 0) (layers \"F.Cu\" \"B.Cu\"))").unwrap(), None);
        assert_eq!(decode("(backdrill (layers \"F.Cu\" \"B.Cu\"))").unwrap(), None);
        assert!(decode("(backdrill (layers \"F.Cu\"))").is_err());
        assert!(decode("(backdrill (layers \"F.Cu\" \"Nowhere\"))").is_err());
        assert!(decode("(backdrill (depth 1))").is_err());
    }

    #[test]
    fn post_machining() {
        let decode = |src: &str| {
            let value = parse(src).unwrap();
            PostMachining::decode(ListDecoder::new(&value, "front_post_machining").unwrap(), &BOARD)
        };
        let src = "(front_post_machining countersink (size 1.2) (depth 0.4) (angle 82.5))";
        let machining = decode(src).unwrap();
        assert_eq!(machining.mode, PostMachiningMode::Countersink);
        assert_eq!(machining.encode("front_post_machining", &BOARD).unwrap().to_string(), src);

        // Angles are kept to a tenth of a degree; values that are not positive are not written.
        let machining =
            decode("(front_post_machining counterbore (size -1) (angle 89.96))").unwrap();
        assert_eq!(machining.angle, Angle(90.0));
        assert_eq!(machining.size, PcbCoord::ZERO);
        assert_eq!(
            machining.encode("front_post_machining", &BOARD).unwrap().to_string(),
            "(front_post_machining counterbore (angle 90))"
        );
        assert!(decode("(front_post_machining (size 1))").is_err());
        assert!(decode("(front_post_machining drill)").is_err());
    }
}
