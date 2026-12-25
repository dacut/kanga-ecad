//! Tests that our glyphs are those in KiCad's sources.
//!
//! These need a KiCad checkout, at `KICAD_SOURCE_DIR` or in a `kicad` directory next to this
//! workspace, and are skipped, with a message, when it cannot be found.
//!
//! Run with `UPDATE_NEWSTROKE=1` to write `data/newstroke.txt`; see `data/README.md`.

mod generate;

use {
    kanga_stroke_font::glyph,
    std::{
        env, fs,
        path::{Path, PathBuf},
    },
};

fn kicad_dir() -> Option<PathBuf> {
    let dir = match env::var_os("KICAD_SOURCE_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../kicad"),
    };

    if dir.join("tools/newstroke").is_dir() {
        Some(dir)
    } else {
        eprintln!("skipping: no KiCad checkout at {} (set KICAD_SOURCE_DIR)", dir.display());
        None
    }
}

#[test]
fn data_matches_sources() {
    let Some(kicad) = kicad_dir() else { return };
    let data = generate::data_file(&generate::characters(&kicad.join("tools/newstroke")));
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("data/newstroke.txt");

    if env::var_os("UPDATE_NEWSTROKE").is_some() {
        fs::write(path, data).unwrap();
    } else {
        // Not assert_eq, which would print both.
        assert!(data == fs::read_to_string(path).unwrap(), "data/newstroke.txt is out of date");
    }
}

/// Compares every glyph with the table KiCad compiles in, which is only read here.
#[test]
fn glyphs_match_kicad() {
    let Some(kicad) = kicad_dir() else { return };
    let source = fs::read_to_string(kicad.join("common/newstroke_font.cpp")).unwrap();
    let (_, table) = source.split_once("newstroke_font[] =").unwrap();

    let shapes = table.lines().filter_map(|line| {
        let literal = line.trim_start().strip_prefix('"')?;
        let mut shape = Vec::new();
        let mut bytes = literal.bytes();
        loop {
            match bytes.next()? {
                b'"' => return Some(shape),
                b'\\' => shape.push(bytes.next()?),
                byte => shape.push(byte),
            }
        }
    });

    let mut last = 0;

    for (code, shape) in (0x20..).zip(shapes) {
        last = code;
        let glyph = glyph(char::from_u32(code).unwrap_or(' '));
        let number = |byte: u8| i32::from(byte) - i32::from(b'R');
        let left = number(shape[0]);

        if (0xd800..0xe000).contains(&code) {
            continue; // Not characters.
        }

        assert_eq!(glyph.width(), number(shape[1]) - left, "U+{code:04X}");

        if !generate::IDEOGRAPHS.contains(&code) {
            let expected: Vec<Vec<_>> = shape[2..]
                .chunks(2)
                .collect::<Vec<_>>()
                .split(|pair| pair == b" R")
                .filter(|stroke| !stroke.is_empty())
                .map(|stroke| {
                    stroke.iter().map(|p| (number(p[0]) - left, number(p[1]) - 8)).collect()
                })
                .collect();
            let strokes: Vec<Vec<_>> = glyph.strokes().map(Iterator::collect).collect();
            assert_eq!(strokes, expected, "U+{code:04X}");
        }
    }

    assert_eq!(last, 0xffee);
}
