//! Small projects that would take a lot of memory to draw, if that were not limited.

use {
    kanga_kicad_common::OverBudget,
    kanga_kicad_design::DesignOptions,
    kanga_kicad_project::{LoadOptions, MemoryFiles, Project},
    kanga_live::View,
    std::{
        alloc::{GlobalAlloc, Layout, System},
        fmt::Write as _,
        sync::atomic::{AtomicUsize, Ordering},
    },
};

/// Counts the memory in use, so there must be only one test in this file.
struct Counter;

static IN_USE: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static COUNTER: Counter = Counter;

// SAFETY: this is the allocator of the system. Counting does not allocate.
unsafe impl GlobalAlloc for Counter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let in_use = IN_USE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
        MOST.fetch_max(in_use, Ordering::Relaxed);
        // SAFETY: the caller promises what this needs.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, memory: *mut u8, layout: Layout) {
        IN_USE.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller promises what this needs.
        unsafe { System.dealloc(memory, layout) }
    }
}

/// What drawing the projects here may take.
const LIMIT: usize = 8 << 20;

/// What it may take in fact. Not all is counted, such as the room that lists have for more, and some
/// is only there for a short time.
const MOST_ALLOWED: usize = 3 * LIMIT;

const HEADER: &str = r#"(kicad_sch (version 20261123) (generator "eeschema") (paper "A4")"#;

/// A UUID for each number.
fn uuid(number: usize) -> String {
    format!("00000000-0000-0000-0000-{number:012}")
}

/// Text made of parts for each of the numbers below `count`.
fn repeat(count: usize, part: impl Fn(usize) -> String) -> String {
    (0..count).fold(String::new(), |mut all, index| {
        let _ = write!(all, "{}", part(index));
        all
    })
}

/// A schematic with definitions of symbols and other items.
fn schematic(symbols: &str, items: &str) -> String {
    let root = uuid(1);
    format!(
        r#"{HEADER} (uuid "{root}") (lib_symbols {symbols}) {items}
            (sheet_instances (path "/" (page "1"))))"#
    )
}

/// The definition of `Test:U`.
fn definition(reference: &str, extra: &str, items: &str) -> String {
    format!(
        r#"(symbol "Test:U" {extra} (property "Reference" "{reference}" (at 0 0 0))
            (property "Value" "U" (at 0 0 0)) (symbol "U_1_1" {items}))"#
    )
}

/// The use of `Test:U` with a number.
fn symbol(number: usize, value: &str) -> String {
    let id = uuid(1_000_000 + number);
    format!(
        r#"(symbol (lib_id "Test:U") (at {number} 10 0) (unit 1) (uuid "{id}")
            (property "Reference" "" (at 0 0 0)) (property "Value" "{value}" (at 0 0 0)))"#
    )
}

fn pin(number: usize, kind: &str) -> String {
    format!(
        r#"(pin {kind} line (at 0 {number} 0) (length 1.27) (name "P{number}") (number "{number}"))"#
    )
}

fn wire(id: usize, [x1, y1]: [usize; 2], [x2, y2]: [usize; 2]) -> String {
    let id = uuid(id);
    format!(r#"(wire (pts (xy {x1} {y1}) (xy {x2} {y2})) (uuid "{id}"))"#)
}

fn label(kind: &str, number: usize, text: &str) -> String {
    let id = uuid(2_000_000 + number);
    format!(r#"({kind} "{text}" (at {number} 20 0) (uuid "{id}"))"#)
}

/// A sheet in another, with the UUID of a number.
fn sheet(number: usize, name: &str, file: &str, extra: &str) -> String {
    let id = uuid(number);
    format!(
        r#"(sheet (at 50 {number}) (size 10 10) (uuid "{id}")
            (property "Sheetname" "{name}" (at 0 0 0))
            (property "Sheetfile" "{file}" (at 0 0 0)) {extra})"#
    )
}

/// The projects: what is special about them, the project file, the root schematic, and one that it
/// may use.
fn projects() -> Vec<(&'static str, String, String, String)> {
    let long = "x".repeat(50_000);
    let empty = || "{}".to_owned();
    let none = String::new;
    let settings = |text: &str| format!(r#"{{"text_variables": {{"LONG": "{long}"}}{text}}}"#);

    let area = |index: usize, size: usize| {
        let id = uuid(3_000_000 + index);
        format!(
            r#"(rule_area (polyline (pts (xy 0 0) (xy {size} 0) (xy {size} 100) (xy 0 100))
                (stroke (width 0) (type default)) (fill (type none)) (uuid "{id}")))"#
        )
    };
    let directive = |index: usize, x: usize, class: &str| {
        let id = uuid(4_000_000 + index);
        format!(
            r#"(netclass_flag "" (length 1) (shape round) (at {x} 0 0) (uuid "{id}")
                (property "Netclass" "{class}" (at 0 0 0)))"#
        )
    };
    let many_pins = |count| repeat(count, |index| pin(index, "passive"));

    vec![
        (
            "variables in text",
            settings(""),
            schematic("", &repeat(1_000, |index| label("text", index, "${LONG}"))),
            none(),
        ),
        (
            "variables in names",
            settings(""),
            schematic(
                "",
                &repeat(1_000, |index| label("label", index, &format!("{index}${{LONG}}"))),
            ),
            none(),
        ),
        (
            "variables in fields",
            settings(""),
            schematic(
                &definition("U", "", &pin(1, "passive")),
                &repeat(1_000, |index| symbol(index, "${LONG}")),
            ),
            none(),
        ),
        (
            "a large symbol",
            empty(),
            schematic(
                &definition("U", "", &many_pins(500)),
                &repeat(500, |index| symbol(index, "V")),
            ),
            none(),
        ),
        (
            "a symbol with long text",
            empty(),
            schematic(
                &definition("U", "", &format!(r#"(text "{long}" (at 0 0 0))"#)),
                &repeat(500, |index| symbol(index, "V")),
            ),
            none(),
        ),
        (
            "a symbol with long pin names",
            empty(),
            schematic(
                &definition(
                    "U",
                    "",
                    &format!(
                        r#"(pin passive line (at 0 0 0) (length 1) (name "{long}") (number "1"))"#
                    ),
                ),
                &repeat(1_000, |index| symbol(index, "V")),
            ),
            none(),
        ),
        (
            "a symbol with a long reference",
            empty(),
            schematic(&definition(&long, "", ""), &repeat(1_000, |index| symbol(index, "V"))),
            none(),
        ),
        (
            "power pins with a long name",
            empty(),
            schematic(
                &definition("#PWR", "(power)", &repeat(1_000, |index| pin(index, "power_in"))),
                &symbol(1, &long),
            ),
            none(),
        ),
        (
            "jumpers",
            empty(),
            schematic(
                &definition(
                    "U",
                    &format!("(jumper_pin_groups ({}))", repeat(4_000, |i| format!(r#""{i}" "#))),
                    &many_pins(4_000),
                ),
                &symbol(1, "V"),
            ),
            none(),
        ),
        (
            "large buses",
            empty(),
            schematic(
                "",
                &repeat(20, |index| label("label", index, &format!("B{index}[0..9999]"))),
            ),
            none(),
        ),
        (
            "many labels for a bus",
            empty(),
            schematic("", &repeat(500, |index| label("label", index, "B[0..999]"))),
            none(),
        ),
        (
            "wires on top of each other",
            empty(),
            schematic(
                "",
                &repeat(2_500, |index| wire(100 + index, [index, 0], [9_000 - index, 0])),
            ),
            none(),
        ),
        (
            "rule areas on top of each other",
            empty(),
            schematic(
                "",
                &(repeat(2_500, |index| area(index, 100))
                    + &repeat(2_500, |index| wire(100 + index, [10, 1 + index % 90], [20, 5]))),
            ),
            none(),
        ),
        (
            "rule areas in each other, with net classes",
            empty(),
            schematic(
                "",
                &(repeat(2_500, |index| {
                    area(index, 100 + index) + &directive(index, 100 + index, &format!("C{index}"))
                }) + &repeat(2_500, |index| {
                    wire(5_000 + index, [99 + index, 50], [99 + index, 51])
                })),
            ),
            none(),
        ),
        (
            "different net classes for each net",
            format!(
                r#"{{"net_settings": {{"netclass_patterns": [
                    {{"netclass": "{long}", "pattern": "*"}} {}]}}}}"#,
                repeat(1_000, |i| format!(r#",{{"netclass": "C{i}", "pattern": "/N{i}"}}"#)),
            ),
            schematic("", &repeat(1_000, |index| label("label", index, &format!("N{index}")))),
            none(),
        ),
        (
            "hatching",
            empty(),
            schematic("", &{
                let points =
                    |id: usize| repeat(500, |i| format!("(xy {} {})", i % 2 * 200, i + id));
                repeat(100, |index| {
                    let (points, id) = (points(index), uuid(5_000_000 + index));
                    format!(
                        r#"(polyline (pts {points}) (stroke (width 0) (type default))
                            (fill (type cross_hatch)) (uuid "{id}"))"#
                    )
                })
            }),
            none(),
        ),
        (
            "suffixes of references",
            empty(),
            schematic("", &{
                let suffix = format!(r#"(property "Sheet Reference Suffix" "{long}" (at 0 0 0))"#);
                sheet(10, "A", "child.kicad_sch", &suffix)
            }),
            schematic(
                &definition("U", "", ""),
                &repeat(1_000, |index| symbol(index, "V").replace(r#""" (at"#, r#""U1" (at"#)),
            ),
        ),
        (
            "names of sheets",
            empty(),
            schematic("", &sheet(10, &long, "child.kicad_sch", "")),
            schematic("", &repeat(1_000, |index| label("label", index, &format!("N{index}")))),
        ),
        (
            "the pages of global labels",
            r#"{"schematic": {"drawing": {"intersheets_ref_show": true}}}"#.to_owned(),
            schematic(
                "",
                &repeat(1_000, |index| label("global_label", index, &format!("N{index}"))),
            )
            .replace(r#"(page "1")"#, &format!(r#"(page "{long}")"#)),
            none(),
        ),
    ]
}

#[test]
fn memory_is_limited() {
    for (what, project, root, child) in projects() {
        let files: MemoryFiles = [
            ("demo.kicad_pro", project.as_str()),
            ("demo.kicad_sch", root.as_str()),
            ("child.kicad_sch", child.as_str()),
        ]
        .into_iter()
        .collect();
        let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
        assert_eq!(project.problems, [], "{what}");

        let before = IN_USE.load(Ordering::Relaxed);
        MOST.store(before, Ordering::Relaxed);
        let options = DesignOptions::default().max_bytes(LIMIT as u64);
        assert_eq!(
            View::new(&project, &options),
            Err(OverBudget { limit: LIMIT as u64 }),
            "{what}"
        );
        let most = MOST.load(Ordering::Relaxed) - before;
        assert!(most <= MOST_ALLOWED, "{what}: {most} bytes");
    }
}
