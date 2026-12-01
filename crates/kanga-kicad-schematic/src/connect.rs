//! Wires, buses, lines, and connection markers.

use {
    crate::util::{decode_point, decode_stroke, point_list, push_tail},
    kanga_kicad_common::{Color, CustomProperties, Point, SchCoord, Stroke, Uuid},
    kanga_kicad_sexpr::{
        Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr, Value, pair,
    },
    kanga_kicad_symbol::LineEnding,
};

/// What a [`Line`] is.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum LineKind {
    /// An electrical wire. `(wire ...)`.
    #[default]
    Wire,

    /// A bus. `(bus ...)`.
    Bus,

    /// A graphic line with no electrical meaning: a two-point `(polyline ...)`.
    Graphic,
}

impl LineKind {
    fn head(self) -> &'static str {
        match self {
            Self::Wire => "wire",
            Self::Bus => "bus",
            Self::Graphic => "polyline",
        }
    }
}

/// A straight segment: a wire, a bus, or a graphic line.
///
/// Graphic lines are written as two-point polylines; a polyline with more points is a
/// [`Shape`](crate::Shape).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    /// Wire, bus, or graphic line.
    pub kind: LineKind,

    /// The start point.
    pub start: Point,

    /// The end point.
    pub end: Point,

    /// How the line is drawn; a zero width means the default.
    pub stroke: Stroke,

    /// The decoration at the start (graphic lines only).
    pub start_ending: LineEnding,

    /// The decoration at the end (graphic lines only).
    pub end_ending: LineEnding,

    /// The line's UUID.
    pub uuid: Uuid,

    /// Locked against editing.
    pub locked: bool,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl Line {
    /// Reads `(wire ...)` or `(bus ...)` as KiCad's `parseLine` does.
    fn decode_wire(value: &Value, ctx: &Context, kind: LineKind) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, kind.head())?;
        let mut line = Self { kind, ..Self::default() };

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "pts" => {
                    let mut points = Vec::new();

                    for xy in child.children() {
                        let xy = xy?;

                        if xy.head() != "xy" {
                            return Err(xy.unexpected());
                        }

                        points.push(decode_point(xy, ctx)?);
                    }

                    let [start, end] = points[..] else {
                        return Err(DecodeError::invalid(
                            "a wire or bus has exactly two points",
                            child.value(),
                        ));
                    };

                    (line.start, line.end) = (start, end);
                }
                "stroke" => line.stroke = decode_stroke(&child, ctx)?,
                "start_shape" => line.start_ending = LineEnding::decode(child, ctx)?,
                "end_shape" => line.end_ending = LineEnding::decode(child, ctx)?,
                "uuid" => line.uuid = child.single(ctx)?,
                "locked" => line.locked = child.single(ctx)?,
                "custom_property" => line.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(line)
    }

    pub(crate) fn decode_kind(
        value: &Value,
        ctx: &Context,
        kind: LineKind,
    ) -> Result<Self, DecodeError> {
        Self::decode_wire(value, ctx, kind)
    }
}

/// Writes the line as KiCad's `saveLine` does; line endings are written only for graphic lines.
impl ToSexpr for Line {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let pts = List::named("pts")?
            .with(point_list("xy", &self.start, ctx)?)
            .with(point_list("xy", &self.end, ctx)?);
        let mut list = List::named(self.kind.head())?.with(pts).with(self.stroke.to_sexpr(ctx)?);

        if self.kind == LineKind::Graphic {
            self.start_ending.encode_into("start_shape", &mut list, ctx)?;
            self.end_ending.encode_into("end_shape", &mut list, ctx)?;
        }

        push_tail(&mut list, &self.uuid, self.locked, &self.custom_properties, ctx)?;
        Ok(list.into())
    }
}

/// A diagonal entry from a bus to a wire: `(bus_entry (at ...) (size ...) (stroke ...) ...)`.
#[derive(Clone, Debug, PartialEq)]
pub struct BusEntry {
    /// The end on the bus side.
    pub position: Point,

    /// The offset to the other end.
    pub size: Point,

    /// How the entry is drawn.
    pub stroke: Stroke,

    /// The entry's UUID.
    pub uuid: Uuid,

    /// Locked against editing.
    pub locked: bool,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl FromSexpr for BusEntry {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "bus_entry")?;
        let mut entry = Self {
            position: Point::ORIGIN,
            size: Point::new(SchCoord::from_mils(100), SchCoord::from_mils(100)),
            stroke: Stroke::default(),
            uuid: Uuid::NIL,
            locked: false,
            custom_properties: CustomProperties::default(),
        };

        for child in d.children() {
            let child = child?;

            match child.head() {
                "at" => entry.position = decode_point(child, ctx)?,
                "size" => entry.size = decode_point(child, ctx)?,
                "stroke" => entry.stroke = decode_stroke(&child, ctx)?,
                "uuid" => entry.uuid = child.single(ctx)?,
                "locked" => entry.locked = child.single(ctx)?,
                "custom_property" => entry.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(entry)
    }
}

impl ToSexpr for BusEntry {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("bus_entry")?
            .with(point_list("at", &self.position, ctx)?)
            .with(point_list("size", &self.size, ctx)?)
            .with(self.stroke.to_sexpr(ctx)?);
        push_tail(&mut list, &self.uuid, self.locked, &self.custom_properties, ctx)?;
        Ok(list.into())
    }
}

/// A dot joining crossing wires: `(junction (at ...) (diameter 0) (color 0 0 0 0) ...)`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Junction {
    /// The position.
    pub position: Point,

    /// The diameter; zero for the default.
    pub diameter: SchCoord,

    /// The color, or `None` for the default.
    pub color: Option<Color>,

    /// The junction's UUID.
    pub uuid: Uuid,

    /// Locked against editing.
    pub locked: bool,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl FromSexpr for Junction {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "junction")?;
        let mut junction = Self::default();

        for child in d.children() {
            let child = child?;

            match child.head() {
                "at" => junction.position = decode_point(child, ctx)?,
                "diameter" => junction.diameter = child.single(ctx)?,
                "color" => {
                    let color: Color = child.decode(ctx)?;
                    junction.color = (!color.is_unspecified()).then_some(color);
                }
                "uuid" => junction.uuid = child.single(ctx)?,
                "locked" => junction.locked = child.single(ctx)?,
                "custom_property" => junction.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(junction)
    }
}

impl ToSexpr for Junction {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("junction")?
            .with(point_list("at", &self.position, ctx)?)
            .with(pair("diameter", &self.diameter, ctx)?)
            .with(self.color.unwrap_or(Color::UNSPECIFIED).to_sexpr(ctx)?);
        push_tail(&mut list, &self.uuid, self.locked, &self.custom_properties, ctx)?;
        Ok(list.into())
    }
}

/// A marker for a pin deliberately left unconnected: `(no_connect (at ...) (uuid ...))`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NoConnect {
    /// The position.
    pub position: Point,

    /// The marker's UUID.
    pub uuid: Uuid,

    /// Locked against editing.
    pub locked: bool,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl FromSexpr for NoConnect {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "no_connect")?;
        let mut marker = Self::default();

        for child in d.children() {
            let child = child?;

            match child.head() {
                "at" => marker.position = decode_point(child, ctx)?,
                "uuid" => marker.uuid = child.single(ctx)?,
                "locked" => marker.locked = child.single(ctx)?,
                "custom_property" => marker.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(marker)
    }
}

impl ToSexpr for NoConnect {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("no_connect")?.with(point_list("at", &self.position, ctx)?);
        push_tail(&mut list, &self.uuid, self.locked, &self.custom_properties, ctx)?;
        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_sexpr::{FileFormat, parse},
    };

    const CTX: Context =
        Context::for_format(FileFormat::Schematic, kanga_kicad_common::SCHEMATIC_VERSION);
    const UUID: &str = "(uuid \"5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e\")";

    #[test]
    fn round_trips() {
        let wire =
            format!("(wire (pts (xy 0 0) (xy 2.54 0)) (stroke (width 0) (type default)) {UUID})");
        let value = parse(&wire).unwrap();
        let line = Line::decode_kind(&value, &CTX, LineKind::Wire).unwrap();
        assert_eq!(line.to_sexpr(&CTX).unwrap(), value);

        let entry = format!(
            "(bus_entry (at 0 0) (size 2.54 2.54) (stroke (width 0) (type default)) {UUID})"
        );
        let value = parse(&entry).unwrap();
        assert_eq!(BusEntry::from_sexpr(&value, &CTX).unwrap().to_sexpr(&CTX).unwrap(), value);

        let junction =
            format!("(junction (at 1 2) (diameter 0) (color 0 0 0 0) {UUID} (locked yes))");
        let value = parse(&junction).unwrap();
        assert_eq!(Junction::from_sexpr(&value, &CTX).unwrap().to_sexpr(&CTX).unwrap(), value);

        let marker = format!("(no_connect (at 1 2) {UUID})");
        let value = parse(&marker).unwrap();
        assert_eq!(NoConnect::from_sexpr(&value, &CTX).unwrap().to_sexpr(&CTX).unwrap(), value);
    }

    #[test]
    fn wire_endings_are_dropped() {
        let src = "(wire (pts (xy 0 0) (xy 1 0)) (start_shape arrow))";
        let line = Line::decode_kind(&parse(src).unwrap(), &CTX, LineKind::Wire).unwrap();
        assert_eq!(
            line.to_sexpr(&CTX).unwrap().to_string(),
            "(wire (pts (xy 0 0) (xy 1 0)) (stroke (width 0) (type default)) (uuid \"00000000-0000-0000-0000-000000000000\"))"
        );

        let three = "(wire (pts (xy 0 0) (xy 1 0) (xy 2 0)))";
        assert!(Line::decode_kind(&parse(three).unwrap(), &CTX, LineKind::Wire).is_err());
    }
}
