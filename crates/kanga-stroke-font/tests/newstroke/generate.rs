//! Makes `data/newstroke.txt` from the font's sources in a KiCad checkout.
//!
//! The sources are symbol libraries, in which each symbol is a glyph or a part of one: polylines
//! are strokes, unnamed pins mark the left and right edges, and named pins are anchors where parts
//! are joined. `charlist.txt` says which glyphs make up each character.

use {
    kanga_kicad_common::SchPoint,
    kanga_kicad_symbol::{DrawItem, Symbol, SymbolLib},
    std::{
        collections::{BTreeMap, HashMap},
        fmt::Write as _,
        fs,
        ops::{Add, RangeInclusive, Sub},
        path::Path,
    },
};

/// The libraries under CC0. When a glyph is in several, the last one counts.
const LIBRARIES: [&str; 6] = ["symbol", "font", "hiragana", "katakana", "half_full", "CJK_symbol"];

/// Characters whose glyphs are under another license.
pub const IDEOGRAPHS: RangeInclusive<u32> = 0x4e00..=0x9fff;

/// Characters from here on with no glyph are empty instead of a box.
const EMPTY_FROM: u32 = 0x9000;

/// The vertical position in the output of the line that letters stand on.
const BASELINE: i32 = 9;

#[derive(Clone, Copy, Default, PartialEq)]
struct Point {
    x: i32,
    y: i32,
}

impl Add for Point {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self { x: self.x + other.x, y: self.y + other.y }
    }
}

impl Sub for Point {
    type Output = Self;

    fn sub(self, other: Self) -> Self {
        Self { x: self.x - other.x, y: self.y - other.y }
    }
}

impl From<SchPoint> for Point {
    /// Converts to font units of 50 mils, rounding down after rounding to a mil.
    fn from(point: SchPoint) -> Self {
        let units = |mm: f64| ((mm / 0.0254 - 0.1).round_ties_even() as i32).div_euclid(50);
        Self { x: units(point.x.to_mm()), y: units(-point.y.to_mm()) }
    }
}

/// How a glyph is flipped and moved, given by a character before its name.
#[derive(Clone, Copy)]
struct Transform {
    flip_x: bool,
    flip_y: bool,
    down: i32,
}

impl Transform {
    const NONE: Self = Self { flip_x: false, flip_y: false, down: 0 };

    fn from_prefix(prefix: char) -> Option<Self> {
        // The heights are those of small letters, capitals, and symbols.
        let (flip_x, flip_y, down) = match prefix {
            '!' => (true, false, 0),
            '-' => (false, true, -14),
            '=' => (false, true, -21),
            '~' => (false, true, -16),
            '+' => (true, true, -14),
            '%' => (true, true, -21),
            '*' => (true, true, -16),
            '^' => (false, false, -13),
            '`' => (true, false, -13),
            '.' => (false, false, 6),
            ',' => (true, false, 6),
            _ => return None,
        };
        Some(Self { flip_x, flip_y, down })
    }

    fn apply(self, point: Point) -> Point {
        Point {
            x: if self.flip_x { -point.x } else { point.x },
            y: if self.flip_y { -point.y } else { point.y } + self.down,
        }
    }
}

/// A glyph, or part of one, from the libraries.
#[derive(Default)]
struct Part {
    strokes: Vec<Vec<Point>>,
    anchors: HashMap<String, Point>,
}

impl Part {
    fn new(symbol: &Symbol) -> Self {
        let mut part = Self::default();
        part.anchors.insert("-".to_owned(), Point::default());

        for item in symbol.units.iter().flat_map(|unit| &unit.items) {
            match item {
                DrawItem::Polyline(line) => {
                    part.strokes.push(line.points.iter().map(|&point| point.into()).collect());
                }
                DrawItem::Pin(pin) => {
                    let point = Point::from(pin.position);
                    let name = match pin.name.as_str() {
                        "" | "~" if point.x <= 0 => "P",
                        "" | "~" => "S",
                        name => name,
                    };
                    part.anchors.insert(name.to_owned(), point);
                }
                _ => {}
            }
        }

        part
    }

    fn anchor(&self, name: &str) -> Point {
        *self.anchors.get(name).unwrap_or_else(|| panic!("no anchor {name}"))
    }

    fn edge(&self, name: &str) -> i32 {
        self.anchors.get(name).map_or(0, |point| point.x)
    }
}

/// A character put together from parts.
#[derive(Default)]
struct Character {
    left: i32,
    right: i32,
    strokes: Vec<Vec<Point>>,
}

impl Character {
    fn add(&mut self, part: &Part, transform: Transform, offset: Point, widen: bool) {
        self.strokes.extend(part.strokes.iter().map(|stroke| {
            stroke.iter().map(|&point| transform.apply(point) + offset).collect::<Vec<_>>()
        }));

        if widen {
            let edges = ["P", "S"].map(|name| {
                let edge = Point { x: part.edge(name), y: 0 };
                transform.apply(edge).x + offset.x
            });
            let (left, right) = (edges[0].min(edges[1]), edges[0].max(edges[1]));

            if self.left == self.right {
                (self.left, self.right) = (left, right);
            } else if left != right {
                self.left = self.left.min(left);
                self.right = self.right.max(right);
            }
        }
    }

    fn encode(&self) -> String {
        // Strokes that continue from the end of the one before are joined to it.
        let mut strokes: Vec<Vec<Point>> = Vec::new();
        for stroke in &self.strokes {
            match strokes.last_mut() {
                Some(last) if !stroke.is_empty() && last.last() == stroke.first() => {
                    last.extend(&stroke[1..]);
                }
                _ => strokes.push(stroke.clone()),
            }
        }

        // KiCad's program removes the last repeated point, but only that one. Doing the same keeps
        // the result identical, so that it can be checked against KiCad's.
        for stroke in strokes.iter_mut().rev() {
            if let Some(at) = stroke.windows(2).rposition(|pair| pair[0] == pair[1]) {
                stroke.remove(at);
                break;
            }
        }

        let mut out = String::new();
        let mut push = |x: i32, y: i32| {
            for value in [x, y] {
                out.push(u8::try_from(value + i32::from(b'R')).expect("in range").into());
            }
        };

        push(self.left, self.right);
        for (index, stroke) in strokes.iter().enumerate() {
            if index > 0 {
                push(i32::from(b' ') - i32::from(b'R'), 0);
            }
            for point in stroke {
                push(point.x, point.y + BASELINE);
            }
        }

        out
    }
}

/// Reads the sources in `dir` and returns the shapes of all characters but ideographs.
pub fn characters(dir: &Path) -> BTreeMap<u32, String> {
    let mut parts = HashMap::new();

    for library in LIBRARIES {
        let source = fs::read_to_string(dir.join(library).with_extension("kicad_sym")).unwrap();
        for symbol in &SymbolLib::parse(&source).unwrap().symbols {
            // Some names have the character's code point after two underscores.
            let name = symbol.name.split("__").next().unwrap_or_default();
            parts.insert(name.to_owned(), Part::new(symbol));
        }
    }

    let find = |name: &str| {
        let transform = name.chars().next().and_then(Transform::from_prefix);
        let name = if transform.is_some() { &name[1..] } else { name };
        let part = parts.get(name).unwrap_or(&parts["DEL"]);
        (part, transform.unwrap_or(Transform::NONE))
    };

    let mut characters: BTreeMap<u32, Character> = BTreeMap::new();
    let mut next = 0;

    // Where the next part goes in a character made of several entries, after the first.
    let mut position: Option<i32> = None;

    for line in fs::read_to_string(dir.join("charlist.txt")).unwrap().lines() {
        let line = line.split('#').next().unwrap_or_default();
        let mut words = line.split_whitespace();

        match words.next() {
            Some("startchar") => next = words.next().unwrap().parse().unwrap(),
            Some("skipcodes") => {
                let count: u32 = words.next().unwrap().parse().unwrap();
                let filler = if next - 1 < EMPTY_FROM { "DEL" } else { "0" };
                for code in next..next + count {
                    let character = characters.entry(code).or_default();
                    character.add(&parts[filler], Transform::NONE, Point::default(), true);
                }
                next += count;
            }
            Some(command @ ("+" | "+w" | "+p" | "+(" | "+|" | "+)")) => {
                if !matches!(command, "+|" | "+)") {
                    next += 1;
                    position = None;
                }

                let character = characters.entry(next - 1).or_default();
                let (base, base_transform) = find(words.next().unwrap());
                let x = position.map_or(0, |x| x - base.edge("P"));
                let offset = Point { x, y: 0 };
                character.add(base, base_transform, offset, true);

                while let Some(name) = words.next() {
                    let (part, transform) = find(name);
                    let joint = words.next().and_then(|anchors| anchors.split_once('='));
                    let shift = joint.map_or(Point::default(), |(from, to)| {
                        base_transform.apply(base.anchor(from)) - transform.apply(part.anchor(to))
                    });
                    character.add(part, transform, offset + shift, matches!(command, "+w" | "+p"));
                }

                position = Some(x + base.edge("S"));
            }
            Some("font") | None => {}
            Some(comment) if comment.starts_with("//") => {}
            Some(command) => panic!("unknown command {command}"),
        }
    }

    characters
        .into_iter()
        .filter(|(code, _)| !IDEOGRAPHS.contains(code))
        .map(|(code, character)| (code, character.encode()))
        .collect()
}

/// The contents of `data/newstroke.txt`.
pub fn data_file(characters: &BTreeMap<u32, String>) -> String {
    let mut out = String::new();

    for (&code, shape) in characters {
        let filler = if code < EMPTY_FROM { "F^K[KFYFY[K[" } else { "RR" };
        if shape != filler {
            writeln!(out, "{code:04X} {shape}").unwrap();
        }
    }

    out
}
