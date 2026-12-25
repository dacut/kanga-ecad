//! Compares our text with what KiCad draws.
//!
//! These run `kicad-cli`, at `KICAD_CLI` or where KiCad's installer puts it on macOS, and are
//! skipped, with a message, when it cannot be found.

use {
    kanga_kicad_common::{
        Angle, Font, HorizontalAlign, Justify, SchCoord, TextEffects, TextSize, VerticalAlign,
    },
    kanga_stroke_font::{TextStyle, draw_text},
    std::{
        env,
        fmt::Write as _,
        fs,
        path::{Path, PathBuf},
        process::Command,
    },
};

const MACOS_CLI: &str = "/Applications/KiCad/KiCad.app/Contents/MacOS/kicad-cli";

/// Schematic text is drawn this far above its position, even when rotated.
const SCHEMATIC_TEXT_OFFSET: i32 = 2500;

/// The largest difference between coordinates to allow, in millimeters. KiCad rounds each to
/// 0.0001 mm, and it places lines of text separately, which rounds differently from our way.
const TOLERANCE: f64 = 0.00025;

type Segment = [f64; 4];

struct Case {
    text: &'static str,
    effects: TextEffects,
    angle: i32,
}

fn case(text: &'static str) -> Case {
    let justify = Justify {
        horizontal: HorizontalAlign::Left,
        vertical: VerticalAlign::Bottom,
        mirror: false,
    };
    Case { text, effects: TextEffects { justify, ..TextEffects::default() }, angle: 0 }
}

impl Case {
    fn font(mut self, change: impl FnOnce(&mut Font)) -> Self {
        change(&mut self.effects.font);
        self
    }

    fn justify(mut self, horizontal: HorizontalAlign, vertical: VerticalAlign) -> Self {
        self.effects.justify = Justify { horizontal, vertical, mirror: false };
        self
    }

    fn angle(mut self, angle: i32) -> Self {
        self.angle = angle;
        self
    }
}

/// Leaves out what changed after KiCad 9: schematics ignored line spacing, and marks in web
/// addresses were not treated as text.
fn cases() -> Vec<Case> {
    let mut cases = vec![
        case("The quick brown fox jumps over 1234567890 lazy dogs!"),
        case("@#$%&*()[]|;:,.<>/?`'+-="),
        case("10 kΩ ±5% µF éÅß Жук"),
        case("カタカナ ひらがな ￥"),
        case("~{CS} ~{WR}/RD"),
        case("V_{CC} x^{2} ~{A_{0}^{1}B}"),
        case("~{open _{2} ^{ {slash} ~{a{slash}b}"),
        case("~{} ~{y}"),
        case("a\tbc\tdefgh\ti"),
        case("Tabs in ~{a\tb} marks\tend"),
        case("Two lines\nof ~{text}"),
        case("Trailing break\n"),
        case("Blank\n\nline"),
        case("Italic ~{bar} _{sub}").font(|font| font.italic = true),
        case("Bold").font(|font| font.bold = true),
        case("Thick").font(|font| font.thickness = SchCoord(3000)),
        case("Too thick").font(|font| font.thickness = SchCoord(9000)),
        case("Wide 1/3").font(|font| {
            font.size = TextSize { width: SchCoord(30000), height: SchCoord(12345) };
        }),
        case("Tall ^{up}").font(|font| {
            font.size = TextSize { width: SchCoord(9999), height: SchCoord(25400) };
        }),
    ];

    for horizontal in [HorizontalAlign::Left, HorizontalAlign::Center, HorizontalAlign::Right] {
        for vertical in [VerticalAlign::Top, VerticalAlign::Center, VerticalAlign::Bottom] {
            for angle in [0, 90] {
                cases.push(case("Align").justify(horizontal, vertical).angle(angle));
                cases.push(case("Many\naligned\nlines").justify(horizontal, vertical).angle(angle));
            }
        }
    }

    cases
}

/// Positions the cases in columns, far enough apart not to overlap.
fn position(index: usize) -> (i32, i32) {
    let (column, row) = (index / 16, index % 16);
    (600_000 + 900_000 * column as i32, 150_000 + 120_000 * row as i32)
}

fn schematic(cases: &[Case]) -> String {
    let mut out = String::from(
        "(kicad_sch (version 20250114) (generator \"kanga\")\n\
         (uuid \"00000000-0000-4000-8000-000000000000\") (paper \"A1\") (lib_symbols)\n",
    );

    for (index, case) in cases.iter().enumerate() {
        let (x, y) = position(index);
        let mm = |iu: i32| f64::from(iu) / 10_000.0;
        let font = &case.effects.font;
        let flag = |set: bool| if set { "yes" } else { "no" };

        let text = case.text.replace('\n', "\\n").replace('\t', "\\t");
        writeln!(out, "(text \"{text}\" (exclude_from_sim no)").unwrap();
        writeln!(out, "(at {} {} {}) (effects (font", mm(x), mm(y), case.angle).unwrap();
        let (height, width) = (mm(font.size.height.iu()), mm(font.size.width.iu()));
        writeln!(out, "(size {height} {width})").unwrap();
        if font.thickness.iu() != 0 {
            writeln!(out, "(thickness {})", mm(font.thickness.iu())).unwrap();
        }
        writeln!(out, "(bold {}) (italic {}))", flag(font.bold), flag(font.italic)).unwrap();

        let horizontal = match case.effects.justify.horizontal {
            HorizontalAlign::Left => "left",
            HorizontalAlign::Center => "",
            HorizontalAlign::Right => "right",
        };
        let vertical = match case.effects.justify.vertical {
            VerticalAlign::Top => "top",
            VerticalAlign::Center => "",
            VerticalAlign::Bottom => "bottom",
        };
        if !(horizontal.is_empty() && vertical.is_empty()) {
            write!(out, "(justify {horizontal} {vertical})").unwrap();
        }
        writeln!(out, ") (uuid \"00000000-0000-4000-8000-{:012}\"))", index + 1).unwrap();
    }

    out + "(sheet_instances (path \"/\" (page \"1\"))))\n"
}

fn kicad_segments(cli: &Path, cases: &[Case]) -> Vec<Segment> {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("text");
    fs::create_dir_all(&dir).unwrap();
    let source = dir.join("text.kicad_sch");
    fs::write(&source, schematic(cases)).unwrap();

    let output = Command::new(cli)
        .args(["sch", "export", "svg", "--exclude-drawing-sheet", "--no-background-color", "-o"])
        .args([&dir, &source])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));

    let svg = fs::read_to_string(dir.join("text.svg")).unwrap();
    let mut segments = Vec::new();

    for group in svg.split("<g class=\"stroked-text\">").skip(1) {
        let (group, _) = group.split_once("</g>").unwrap();
        for path in group.split("<path d=\"").skip(1) {
            let (path, _) = path.split_once('"').unwrap();
            let numbers: Vec<f64> = path
                .split(|c: char| c == 'M' || c == 'L' || c.is_whitespace())
                .filter(|word| !word.is_empty())
                .map(|word| word.parse().unwrap())
                .collect();
            let points: Vec<&[f64]> = numbers.chunks(2).collect();
            segments.extend(points.windows(2).map(|p| [p[0][0], p[0][1], p[1][0], p[1][1]]));
        }
    }

    segments
}

fn our_segments(index: usize, case: &Case) -> Vec<Segment> {
    // KiCad 9 widens the pen for bold text only if the text gives no width of its own, but no
    // case has both.
    let mut style = TextStyle::from_effects(&case.effects, SchCoord(1524));
    style.angle = Angle(case.angle.into());
    let (x, y) = position(index);

    // KiCad's schematic text replaces escapes before drawing.
    let text = case.text.replace("{slash}", "/");

    let mut segments = Vec::new();
    draw_text(&text, (x, y - SCHEMATIC_TEXT_OFFSET), &style, |points| {
        segments.extend(
            points.windows(2).map(|p| {
                [p[0][0], p[0][1], p[1][0], p[1][1]].map(|coordinate| coordinate / 10_000.0)
            }),
        );
    });
    segments
}

#[test]
fn text_matches_kicad() {
    let cli = env::var_os("KICAD_CLI").map_or_else(|| PathBuf::from(MACOS_CLI), PathBuf::from);
    if !cli.is_file() {
        eprintln!("skipping: no kicad-cli at {} (set KICAD_CLI)", cli.display());
        return;
    }

    let cases = cases();
    let mut theirs = kicad_segments(&cli, &cases);
    let mut wrong = Vec::new();

    for (index, case) in cases.iter().enumerate() {
        let ours = our_segments(index, case);
        let missing = ours.iter().filter(|segment| {
            let found = theirs.iter().position(|other| {
                segment.iter().zip(other).all(|(a, b)| (a - b).abs() < TOLERANCE)
            });
            if let Some(found) = found {
                theirs.swap_remove(found);
            }
            found.is_none()
        });

        let missing = missing.count();
        if missing > 0 || ours.is_empty() {
            let justify = case.effects.justify;
            wrong.push(format!(
                "{missing} of {} lines differ: {:?} {justify:?} at {}°, {:?}",
                ours.len(),
                case.text,
                case.angle,
                position(index),
            ));
        }
    }

    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(theirs.is_empty(), "KiCad also draws {theirs:?}");
}
