//! The transfer format.
//!
//! A scene is the bytes `KSCN` and the format's version, followed by [`Scene::units_per_mm`], the
//! layers, the images, and the items. In it:
//!
//! - *Numbers* are variable-length: seven bits to a byte, lowest first, with the high bit set on
//!   all bytes but the last. Lists and text start with their length.
//! - *Colors* are four bytes: red, green, blue, and opacity.
//! - A *layer* is its name, in UTF-8, and its color.
//! - An *image* is its media type, in UTF-8, its width and height, and the bytes of the file, after
//!   their count.
//! - An *item* is its ID, a byte that is the sum of 1 if it has a parent and 2 if it is faded, the
//!   parent's ID if it has one, and its shapes.
//! - A *shape* is a byte of flags (below), its layer, what the flags say is there of the line
//!   width, line color, dashes, and fill color, and its points. For [`Geometry::Lines`], that is a
//!   list of lists of points; for a circle, the center and the radius; and for an image, its index,
//!   a byte for its opacity, and three corners.
//! - A *point* is its distance from the point before it in the same item, across and down. The
//!   first is measured from zero. Each distance is a 32-bit number that wraps around, stored with
//!   its sign in the lowest bit (0, -1, 1, -2, ... as 0, 1, 2, 3, ...).
//!
//! | Bits | Meaning |
//! |---|---|
//! | 0–2 | Polyline (0), closed polyline (1), lines (2), circle (3), arc (4), or image (5) |
//! | 3 | Has a stroke |
//! | 4 | The stroke has its own color |
//! | 5 | The stroke has dashes |
//! | 6 | Has a fill |
//! | 7 | The fill has its own color |
//!
//! A [change](SceneChange) to a scene is the bytes `KSCC` and the format's version, followed by the new
//! [`Scene::units_per_mm`], all the new layers, the new images, and the changes to the items. Each
//! image is a byte, which is 0 for one that is kept and 1 for a new one, and then its old index or the
//! image. Each change to the items is how many are kept, how many are removed, and those added.
//!
//! It is meant to be sent with ordinary compression, such as gzip, on top.

use {
    crate::{
        Color, Geometry, Image, ImageSource, Item, ItemId, ItemsChange, Layer, Paint, Point, Scene,
        SceneChange, Shape, Stroke,
    },
    std::{
        error::Error,
        fmt::{self, Display, Formatter},
    },
};

/// The version of the transfer format, for scenes and changes. Only this version can be decoded.
pub const VERSION: u8 = 3;

const MAGIC: [u8; 4] = *b"KSCN";
const CHANGE_MAGIC: [u8; 4] = *b"KSCC";

const KEPT_IMAGE: u8 = 0;
const NEW_IMAGE: u8 = 1;

const POLYLINE: u8 = 0;
const CLOSED_POLYLINE: u8 = 1;
const LINES: u8 = 2;
const CIRCLE: u8 = 3;
const ARC: u8 = 4;
const IMAGE: u8 = 5;
const GEOMETRY_MASK: u8 = 0b111;

const STROKE: u8 = 1 << 3;
const STROKE_COLOR: u8 = 1 << 4;
const DASHES: u8 = 1 << 5;
const FILL: u8 = 1 << 6;
const FILL_COLOR: u8 = 1 << 7;

/// Why bytes could not be decoded as a scene.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecodeError {
    /// They do not start like a scene.
    NotAScene,

    /// They do not start like a change to a scene.
    NotAChange,

    /// They are in another version of the format.
    UnsupportedVersion(u8),

    /// They end too early.
    Truncated,

    /// They contain something that is not allowed, which is described.
    Invalid(&'static str),
}

impl Display for DecodeError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAScene => f.write_str("not a scene"),
            Self::NotAChange => f.write_str("not a change to a scene"),
            Self::UnsupportedVersion(version) => {
                write!(f, "scene format version {version} is not supported (expected {VERSION})")
            }
            Self::Truncated => f.write_str("scene ends too early"),
            Self::Invalid(what) => write!(f, "invalid scene: {what}"),
        }
    }
}

impl Error for DecodeError {}

impl Scene {
    /// Turns the scene into bytes to send to a viewer.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.encoded_len());
        self.encode_into(&mut out);
        out
    }

    /// How many bytes [`encode`](Self::encode) gives, without making them.
    pub fn encoded_len(&self) -> usize {
        let mut length = Length(0);
        self.encode_into(&mut length);
        length.0
    }

    fn encode_into(&self, out: &mut impl Sink) {
        out.put(&MAGIC);
        out.put(&[VERSION]);
        number(out, self.units_per_mm);
        list(out, &self.layers, encode_layer);
        list(out, &self.images, encode_image);
        list(out, &self.items, encode_item);
    }

    /// Reads what [`encode`](Self::encode) wrote. The bytes may come from anywhere: bad ones are an
    /// error.
    ///
    /// The scene can take up to about a hundred times as much memory as the bytes. Limit how many
    /// bytes to accept accordingly.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut input = Input::new(bytes, MAGIC, DecodeError::NotAScene)?;
        let units_per_mm = input.number()?;
        let layers = input.list(decode_layer)?;
        let images = input.list(decode_image)?;
        let items = input.list(|input| decode_item(input, layers.len(), images.len()))?;
        input.end()?;
        Ok(Self { units_per_mm, layers, images, items })
    }
}

impl SceneChange {
    /// Turns the change into bytes to send to a viewer.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        out.put(&CHANGE_MAGIC);
        out.put(&[VERSION]);
        number(&mut out, self.units_per_mm);
        list(&mut out, &self.layers, encode_layer);
        list(&mut out, &self.images, |out, source| match source {
            ImageSource::Kept(index) => {
                out.put(&[KEPT_IMAGE]);
                number(out, *index);
            }
            ImageSource::New(image) => {
                out.put(&[NEW_IMAGE]);
                encode_image(out, image);
            }
        });
        list(&mut out, &self.items, |out, change| {
            number(out, change.kept);
            number(out, change.removed);
            list(out, &change.added, encode_item);
        });
        out
    }

    /// Reads what [`encode`](Self::encode) wrote. As with [`Scene::decode`], the bytes may come from
    /// anywhere, and the change can take up to about a hundred times as much memory.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        let mut input = Input::new(bytes, CHANGE_MAGIC, DecodeError::NotAChange)?;
        let units_per_mm = input.number()?;
        let layers = input.list(decode_layer)?;
        let images = input.list(|input| match input.byte()? {
            KEPT_IMAGE => input.number().map(ImageSource::Kept),
            NEW_IMAGE => decode_image(input).map(ImageSource::New),
            _ => Err(DecodeError::Invalid("unknown source of an image")),
        })?;
        let items = input.list(|input| {
            Ok(ItemsChange {
                kept: input.number()?,
                removed: input.number()?,
                added: input.list(|input| decode_item(input, layers.len(), images.len()))?,
            })
        })?;
        input.end()?;
        Ok(Self { units_per_mm, layers, images, items })
    }
}

/// Where encoded bytes go.
trait Sink {
    fn put(&mut self, bytes: &[u8]);
}

impl Sink for Vec<u8> {
    fn put(&mut self, bytes: &[u8]) {
        self.extend_from_slice(bytes);
    }
}

/// Only counts the bytes.
struct Length(usize);

impl Sink for Length {
    fn put(&mut self, bytes: &[u8]) {
        self.0 += bytes.len();
    }
}

fn number(out: &mut impl Sink, mut value: u32) {
    while value >= 0x80 {
        out.put(&[value as u8 | 0x80]);
        value >>= 7;
    }
    out.put(&[value as u8]);
}

fn length(out: &mut impl Sink, length: usize) {
    number(out, u32::try_from(length).expect("scenes have fewer than 2^32 of anything"));
}

fn byte_string(out: &mut impl Sink, bytes: &[u8]) {
    length(out, bytes.len());
    out.put(bytes);
}

fn color(out: &mut impl Sink, color: Color) {
    out.put(&[color.r, color.g, color.b, color.a]);
}

fn list<S: Sink, T>(out: &mut S, elements: &[T], mut encode: impl FnMut(&mut S, &T)) {
    length(out, elements.len());
    for element in elements {
        encode(out, element);
    }
}

fn encode_layer(out: &mut impl Sink, layer: &Layer) {
    byte_string(out, layer.name.as_bytes());
    color(out, layer.color);
}

fn encode_image(out: &mut impl Sink, image: &Image) {
    byte_string(out, image.media_type.as_bytes());
    number(out, image.width);
    number(out, image.height);
    byte_string(out, &image.data);
}

fn encode_item(out: &mut impl Sink, item: &Item) {
    out.put(&item.id.0);
    out.put(&[u8::from(item.parent.is_some()) | u8::from(item.faded) << 1]);
    if let Some(parent) = item.parent {
        out.put(&parent.0);
    }

    length(out, item.shapes.len());
    let mut last = Point::default();
    for shape in &item.shapes {
        encode_shape(out, shape, &mut last);
    }
}

fn encode_shape<S: Sink>(out: &mut S, shape: &Shape, last: &mut Point) {
    let mut flags = match &shape.geometry {
        Geometry::Polyline { closed: false, .. } => POLYLINE,
        Geometry::Polyline { closed: true, .. } => CLOSED_POLYLINE,
        Geometry::Lines(_) => LINES,
        Geometry::Circle { .. } => CIRCLE,
        Geometry::Arc { .. } => ARC,
        Geometry::Image { .. } => IMAGE,
    };

    if let Some(stroke) = &shape.stroke {
        flags |= STROKE;
        if let Paint::Color(_) = stroke.paint {
            flags |= STROKE_COLOR;
        }
        if !stroke.dashes.is_empty() {
            flags |= DASHES;
        }
    }

    match shape.fill {
        Some(Paint::Color(_)) => flags |= FILL | FILL_COLOR,
        Some(Paint::Layer) => flags |= FILL,
        None => {}
    }

    out.put(&[flags]);
    number(out, shape.layer);

    if let Some(stroke) = &shape.stroke {
        number(out, stroke.width);
        if let Paint::Color(own) = stroke.paint {
            color(out, own);
        }
        if !stroke.dashes.is_empty() {
            length(out, stroke.dashes.len());
            for &dash in &stroke.dashes {
                number(out, dash);
            }
        }
    }

    if let Some(Paint::Color(own)) = shape.fill {
        color(out, own);
    }

    let mut points = |out: &mut S, points: &[Point]| {
        for &point in points {
            for (from, to) in [(last.x, point.x), (last.y, point.y)] {
                let distance = to.wrapping_sub(from);
                number(out, ((distance << 1) ^ (distance >> 31)) as u32);
            }
            *last = point;
        }
    };

    match &shape.geometry {
        Geometry::Polyline { points: corners, .. } => {
            length(out, corners.len());
            points(out, corners);
        }
        Geometry::Lines(lines) => {
            length(out, lines.len());
            for line in lines {
                length(out, line.len());
                points(out, line);
            }
        }
        Geometry::Circle { center, radius } => {
            points(out, &[*center]);
            number(out, *radius);
        }
        Geometry::Arc { start, mid, end } => points(out, &[*start, *mid, *end]),
        Geometry::Image { image, corners, opacity } => {
            number(out, *image);
            out.put(&[*opacity]);
            points(out, corners);
        }
    }
}

/// Bytes still to be decoded.
struct Input<'a> {
    bytes: &'a [u8],
}

impl<'a> Input<'a> {
    /// Reads what every format starts with. `other` is the error if it is not `magic`.
    fn new(bytes: &'a [u8], magic: [u8; 4], other: DecodeError) -> Result<Self, DecodeError> {
        let bytes = bytes.strip_prefix(&magic).ok_or(other)?;
        let mut input = Self { bytes };
        match input.byte()? {
            VERSION => Ok(input),
            version => Err(DecodeError::UnsupportedVersion(version)),
        }
    }

    /// Checks that nothing is left.
    fn end(&self) -> Result<(), DecodeError> {
        let is_end = self.bytes.is_empty();
        is_end.then_some(()).ok_or(DecodeError::Invalid("bytes after the end"))
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], DecodeError> {
        let (taken, rest) = self.bytes.split_at_checked(count).ok_or(DecodeError::Truncated)?;
        self.bytes = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        let (&taken, rest) = self.bytes.split_first_chunk().ok_or(DecodeError::Truncated)?;
        self.bytes = rest;
        Ok(taken)
    }

    fn byte(&mut self) -> Result<u8, DecodeError> {
        self.array().map(|[byte]| byte)
    }

    fn number(&mut self) -> Result<u32, DecodeError> {
        let mut value = 0;
        for shift in (0..35).step_by(7) {
            let byte = self.byte()?;
            value |= u64::from(byte & 0x7f) << shift;
            if byte < 0x80 {
                return u32::try_from(value).map_err(|_| DecodeError::Invalid("number too large"));
            }
        }
        Err(DecodeError::Invalid("number too long"))
    }

    fn byte_string(&mut self) -> Result<&'a [u8], DecodeError> {
        let length = self.number()? as usize;
        self.take(length)
    }

    fn text(&mut self) -> Result<String, DecodeError> {
        let text = str::from_utf8(self.byte_string()?);
        text.map(str::to_owned).map_err(|_| DecodeError::Invalid("text is not UTF-8"))
    }

    fn color(&mut self) -> Result<Color, DecodeError> {
        self.array().map(|[r, g, b, a]| Color { r, g, b, a })
    }

    /// Reads a list. Memory is only set aside as elements are read, since the length may be a lie.
    fn list<T>(
        &mut self,
        mut element: impl FnMut(&mut Self) -> Result<T, DecodeError>,
    ) -> Result<Vec<T>, DecodeError> {
        (0..self.number()?).map(|_| element(self)).collect()
    }

    fn point(&mut self, last: &mut Point) -> Result<Point, DecodeError> {
        for coordinate in [&mut last.x, &mut last.y] {
            let stored = self.number()?;
            let distance = (stored >> 1) as i32 ^ -((stored & 1) as i32);
            *coordinate = coordinate.wrapping_add(distance);
        }
        Ok(*last)
    }
}

fn decode_layer(input: &mut Input<'_>) -> Result<Layer, DecodeError> {
    Ok(Layer { name: input.text()?, color: input.color()? })
}

fn decode_image(input: &mut Input<'_>) -> Result<Image, DecodeError> {
    Ok(Image {
        media_type: input.text()?,
        width: input.number()?,
        height: input.number()?,
        data: input.byte_string()?.to_vec(),
    })
}

fn decode_item(
    input: &mut Input<'_>,
    layer_count: usize,
    image_count: usize,
) -> Result<Item, DecodeError> {
    let id = ItemId(input.array()?);
    let flags = input.byte()?;
    if flags > 0b11 {
        return Err(DecodeError::Invalid("unknown kind of item"));
    }
    let parent = if flags & 1 != 0 { Some(ItemId(input.array()?)) } else { None };

    let mut last = Point::default();
    let shapes = input.list(|input| {
        let shape = decode_shape(input, &mut last)?;
        if shape.layer as usize >= layer_count {
            return Err(DecodeError::Invalid("shape is on a layer that does not exist"));
        }
        if let Geometry::Image { image, .. } = shape.geometry
            && image as usize >= image_count
        {
            return Err(DecodeError::Invalid("shape shows an image that does not exist"));
        }
        Ok(shape)
    })?;

    Ok(Item { id, parent, faded: flags & 2 != 0, shapes })
}

fn decode_shape(input: &mut Input<'_>, last: &mut Point) -> Result<Shape, DecodeError> {
    let flags = input.byte()?;
    let has = |flag: u8| flags & flag != 0;
    let layer = input.number()?;

    let stroke = if has(STROKE) {
        Some(Stroke {
            width: input.number()?,
            paint: if has(STROKE_COLOR) { Paint::Color(input.color()?) } else { Paint::Layer },
            dashes: if has(DASHES) { input.list(Input::number)? } else { Vec::new() },
        })
    } else if has(STROKE_COLOR | DASHES) {
        return Err(DecodeError::Invalid("color or dashes without a stroke"));
    } else {
        None
    };

    let fill = match (has(FILL), has(FILL_COLOR)) {
        (true, true) => Some(Paint::Color(input.color()?)),
        (true, false) => Some(Paint::Layer),
        (false, true) => return Err(DecodeError::Invalid("color without a fill")),
        (false, false) => None,
    };

    let geometry = match flags & GEOMETRY_MASK {
        kind @ (POLYLINE | CLOSED_POLYLINE) => Geometry::Polyline {
            points: input.list(|input| input.point(last))?,
            closed: kind == CLOSED_POLYLINE,
        },
        LINES => Geometry::Lines(input.list(|input| input.list(|input| input.point(last)))?),
        CIRCLE => Geometry::Circle { center: input.point(last)?, radius: input.number()? },
        ARC => Geometry::Arc {
            start: input.point(last)?,
            mid: input.point(last)?,
            end: input.point(last)?,
        },
        IMAGE => Geometry::Image {
            image: input.number()?,
            opacity: input.byte()?,
            corners: [input.point(last)?, input.point(last)?, input.point(last)?],
        },
        _ => return Err(DecodeError::Invalid("unknown kind of shape")),
    };

    Ok(Shape { layer, stroke, fill, geometry })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn points(points: &[[i32; 2]]) -> Vec<Point> {
        points.iter().map(|&[x, y]| Point { x, y }).collect()
    }

    fn scene() -> Scene {
        let red = Paint::Color(Color { r: 255, g: 0, b: 1, a: 128 });
        let stroke = |paint, dashes| Some(Stroke { width: 1524, paint, dashes });
        let shape = |stroke, fill, geometry| Shape { layer: 1, stroke, fill, geometry };

        Scene {
            units_per_mm: 1_000_000,
            layers: vec![
                Layer { name: "Größe".to_owned(), color: Color::rgb(1, 2, 3) },
                Layer::default(),
            ],
            images: vec![Image {
                media_type: "image/png".to_owned(),
                width: u32::MAX,
                height: 0,
                data: vec![0, 255, 1],
            }],
            items: vec![
                Item {
                    id: ItemId([7; 16]),
                    parent: None,
                    faded: false,
                    shapes: vec![
                        shape(
                            stroke(Paint::Layer, Vec::new()),
                            None,
                            Geometry::Polyline {
                                points: points(&[
                                    [i32::MIN, i32::MAX],
                                    [i32::MAX, i32::MIN],
                                    [0, -1],
                                ]),
                                closed: false,
                            },
                        ),
                        shape(
                            stroke(red, vec![10, u32::MAX]),
                            Some(red),
                            Geometry::Polyline { points: Vec::new(), closed: true },
                        ),
                    ],
                },
                Item {
                    id: ItemId([8; 16]),
                    parent: Some(ItemId([7; 16])),
                    faded: true,
                    shapes: vec![
                        shape(
                            None,
                            Some(Paint::Layer),
                            Geometry::Circle { center: Point { x: 64, y: -64 }, radius: u32::MAX },
                        ),
                        shape(
                            stroke(red, Vec::new()),
                            None,
                            Geometry::Lines(vec![
                                points(&[[1, 2], [3, 4]]),
                                Vec::new(),
                                points(&[[5, 6]]),
                            ]),
                        ),
                        shape(
                            stroke(Paint::Layer, Vec::new()),
                            None,
                            Geometry::Arc {
                                start: Point { x: 1, y: 0 },
                                mid: Point { x: 0, y: 1 },
                                end: Point { x: -1, y: 0 },
                            },
                        ),
                        shape(
                            None,
                            None,
                            Geometry::Image {
                                image: 0,
                                corners: [[i32::MIN; 2], [i32::MAX; 2], [3, 4]]
                                    .map(|[x, y]| Point { x, y }),
                                opacity: 77,
                            },
                        ),
                    ],
                },
            ],
        }
    }

    #[test]
    fn round_trip() {
        assert_eq!(Scene::decode(&scene().encode()), Ok(scene()));
        assert_eq!(scene().encode().len(), scene().encoded_len());
        assert_eq!(Scene::decode(&Scene::default().encode()), Ok(Scene::default()));
    }

    fn image() -> Image {
        Image { media_type: "B".to_owned(), width: 6, height: 128, data: vec![4, 5] }
    }

    /// The exact bytes, since other programs read them. A change here needs a new [`VERSION`].
    #[test]
    fn format() {
        let scene = Scene {
            units_per_mm: 300,
            layers: vec![Layer { name: "A".to_owned(), color: Color::rgb(1, 2, 3) }],
            images: vec![image()],
            items: vec![Item {
                id: ItemId([9; 16]),
                parent: None,
                faded: false,
                shapes: vec![Shape {
                    layer: 0,
                    stroke: Some(Stroke { width: 5, paint: Paint::Layer, dashes: vec![6, 7] }),
                    fill: Some(Paint::Color(Color { r: 8, g: 9, b: 10, a: 11 })),
                    geometry: Geometry::Polyline {
                        points: points(&[[100, -1], [99, 1]]),
                        closed: true,
                    },
                }],
            }],
        };

        let mut expected = b"KSCN\x03".to_vec();
        expected.extend([0xac, 0x02]);
        expected.extend([1, 1, b'A', 1, 2, 3, 255]);
        expected.extend([1, 1, b'B', 6, 0x80, 0x01, 2, 4, 5]);
        expected.push(1);
        expected.extend([9; 16]);
        expected.extend([0, 1]);
        expected.extend([0b1110_1001, 0, 5, 2, 6, 7, 8, 9, 10, 11]);
        expected.extend([2, 0xc8, 0x01, 1, 1, 4]);
        assert_eq!(scene.encode(), expected);
        assert_eq!(scene.encoded_len(), expected.len());
    }

    /// The exact bytes of a change, for the same reason.
    #[test]
    fn change_format() {
        let item = Item { id: ItemId([9; 16]), parent: None, faded: true, shapes: Vec::new() };
        let change = SceneChange {
            units_per_mm: 300,
            layers: vec![Layer { name: "A".to_owned(), color: Color::rgb(1, 2, 3) }],
            images: vec![ImageSource::Kept(7), ImageSource::New(image())],
            items: vec![
                ItemsChange { kept: 128, removed: 2, added: vec![item] },
                ItemsChange { kept: 1, removed: 3, added: Vec::new() },
            ],
        };

        let mut expected = b"KSCC\x03".to_vec();
        expected.extend([0xac, 0x02]);
        expected.extend([1, 1, b'A', 1, 2, 3, 255]);
        expected.extend([2, 0, 7, 1, 1, b'B', 6, 0x80, 0x01, 2, 4, 5]);
        expected.extend([2, 0x80, 0x01, 2, 1]);
        expected.extend([9; 16]);
        expected.extend([2, 0]);
        expected.extend([1, 3, 0]);
        assert_eq!(change.encode(), expected);
        assert_eq!(SceneChange::decode(&expected), Ok(change));
        assert_eq!(Scene::decode(&expected), Err(DecodeError::NotAScene));
        assert_eq!(SceneChange::decode(&scene().encode()), Err(DecodeError::NotAChange));
        for end in CHANGE_MAGIC.len()..expected.len() {
            assert_eq!(SceneChange::decode(&expected[..end]), Err(DecodeError::Truncated));
        }
    }

    #[test]
    fn rejects_bad_input() {
        let bytes = scene().encode();
        assert_eq!(Scene::decode(b"KSC"), Err(DecodeError::NotAScene));
        assert_eq!(Scene::decode(b"KSCN\x01"), Err(DecodeError::UnsupportedVersion(1)));

        for end in MAGIC.len()..bytes.len() {
            assert_eq!(Scene::decode(&bytes[..end]), Err(DecodeError::Truncated));
        }

        let extra = [&bytes[..], &[0]].concat();
        assert_eq!(Scene::decode(&extra), Err(DecodeError::Invalid("bytes after the end")));

        // A list said to have four billion elements.
        let huge = b"KSCN\x03\x01\xff\xff\xff\xff\x0f";
        assert_eq!(Scene::decode(huge), Err(DecodeError::Truncated));
        let long = b"KSCN\x03\xff\xff\xff\xff\xff\x01";
        assert_eq!(Scene::decode(long), Err(DecodeError::Invalid("number too long")));
        let large = b"KSCN\x03\xff\xff\xff\xff\x7f";
        assert_eq!(Scene::decode(large), Err(DecodeError::Invalid("number too large")));
    }

    #[test]
    fn changed_bytes_do_not_panic() {
        let bytes = scene().encode();
        for at in MAGIC.len()..bytes.len() {
            for value in 0..=255 {
                let mut changed = bytes.clone();
                changed[at] = value;
                if let Ok(scene) = Scene::decode(&changed) {
                    scene.bounds();
                }
            }
        }

        let change = SceneChange::between(&Scene::default(), &scene()).unwrap().encode();
        for at in CHANGE_MAGIC.len()..change.len() {
            for value in 0..=255 {
                let mut changed = change.clone();
                changed[at] = value;
                if let Ok(change) = SceneChange::decode(&changed) {
                    let _ = change.apply(&mut scene());
                }
            }
        }
    }
}
