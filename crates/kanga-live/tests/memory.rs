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

/// Other limits. With more, it gets further before it stops, or is done, so other parts have to keep to
/// them.
const OTHER_LIMITS: [usize; 3] = [LIMIT / 4, LIMIT / 2, LIMIT * 2];

/// How many times the limit it may take in fact. Not all is counted, such as the room that lists have
/// for more, and some is only there for a short time.
const MOST_ALLOWED: usize = 2;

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

/// A project: what is special about it, the project file, the root schematic, and one that it may use,
/// which can itself use one that is empty.
type Files = (&'static str, String, String, String);

/// A root schematic that uses the other one many times.
fn many_sheets(count: usize) -> String {
    schematic("", &repeat(count, |index| sheet(10 + index, "A", "child.kicad_sch", "")))
}

/// Projects that would take too much.
fn large_projects() -> Vec<Files> {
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
    let patterns =
        |patterns: String| format!(r#"{{"net_settings": {{"netclass_patterns": [{patterns}]}}}}"#);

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
            "many small shapes",
            empty(),
            schematic(
                "",
                &repeat(50_000, |index| {
                    let id = uuid(100 + index);
                    format!(
                        r#"(circle (center {index} 0) (radius 1) (stroke (width 0) (type default))
                            (fill (type none)) (uuid "{id}"))"#
                    )
                }),
            ),
            none(),
        ),
        (
            "a symbol with a lot that is not drawn",
            empty(),
            schematic(
                &definition("U", "", &r#"(text private "A" (at 0 0 0))"#.repeat(150_000)),
                &symbol(1, "V"),
            ),
            none(),
        ),
        (
            "text with many short lines",
            empty(),
            schematic("", &label("text", 1, &"-".repeat(150_000))),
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
            "a bus below a sheet with a long name",
            empty(),
            schematic("", &sheet(10, &long[..32 << 10], "child.kicad_sch", "")),
            schematic("", &label("label", 1, "D[0..99]")),
        ),
        (
            "named groups below a sheet with a long name",
            empty(),
            schematic("", &sheet(10, &long[..32 << 10], "child.kicad_sch", "")),
            schematic(
                "",
                &(label("label", 1, "G{D[0..99]}")
                    + &label("hierarchical_label", 2, "G{D[0..99]}")),
            ),
        ),
        (
            "a global bus on many sheets",
            empty(),
            many_sheets(500),
            schematic("", &label("global_label", 1, "D[0..99]")),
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
        (
            "many wires that nothing joins",
            empty(),
            schematic(
                "",
                &repeat(10_000, |index| {
                    let [x, y] = [10 * (index % 100), 10 * (index / 100)];
                    wire(100 + index, [x, y], [x + 5, y])
                }),
            ),
            none(),
        ),
        (
            "fields of sheets",
            empty(),
            many_sheets(500),
            schematic(
                "",
                &sheet(
                    5,
                    "B",
                    "empty.kicad_sch",
                    &format!(r#"(property "Note" "{long}" (at 0 0 0) (hide yes))"#),
                ),
            ),
        ),
        (
            "an image on many sheets",
            empty(),
            many_sheets(500),
            schematic("", &{
                // The header of a PNG file, and then nothing useful.
                let start = "iVBORw0KGgoAAAANSUhEUgAAAAoAAAAKCAYAAACNMs+9";
                let (data, id) = (start.to_owned() + &"A".repeat(50_000), uuid(100));
                format!(r#"(image (at 10 10) (uuid "{id}") (data "{data}"))"#)
            }),
        ),
        (
            "buses in the patterns of net classes",
            patterns(
                (0..4)
                    .map(|i| format!(r#"{{"netclass": "A", "pattern": "D{i}[0..15999]"}}"#))
                    .collect::<Vec<_>>()
                    .join(","),
            ),
            schematic("", &label("label", 1, "N")),
            none(),
        ),
        (
            "regular expressions in the patterns of net classes",
            patterns(
                (0..5_000)
                    .map(|i| format!(r#"{{"netclass": "A", "pattern": "/(A|B{i})+"}}"#))
                    .collect::<Vec<_>>()
                    .join(","),
            ),
            schematic("", &repeat(100, |index| label("label", index, &format!("N{index}")))),
            none(),
        ),
        (
            "a regular expression with many classes of characters",
            patterns(format!(r#"{{"netclass": "A", "pattern": "{}"}}"#, r"\\h".repeat(150_000))),
            schematic("", &label("label", 1, "N")),
            none(),
        ),
        (
            "a regular expression with many properties of characters",
            patterns(format!(r#"{{"netclass": "A", "pattern": "(?i){}"}}"#, r"\\PL".repeat(2_000))),
            schematic("", &label("label", 1, "N")),
            none(),
        ),
        (
            "long regular expressions",
            patterns(
                [".", "|", "()", "[ab]", "(?:)", "a*"]
                    .map(|part| {
                        let pattern = part.repeat(10_000);
                        format!(r#"{{"netclass": "A", "pattern": "a*{pattern}"}}"#)
                    })
                    .join(","),
            ),
            schematic("", &label("label", 1, "N")),
            none(),
        ),
        (
            "a regular expression that is large once compiled",
            patterns(r#"{"netclass": "A", "pattern": "([a-z]\\p{L}{40}){30}"}"#.to_owned()),
            schematic("", &label("label", 1, "N")),
            none(),
        ),
        (
            "markers on symbols with hatching",
            empty(),
            schematic(
                &definition("U", "", &{
                    let points = repeat(200, |i| format!("(xy {} {i})", i % 2 * 200));
                    format!(
                        r#"(polyline (pts {points}) (stroke (width 0.1) (type default))
                            (fill (type cross_hatch)))"#
                    )
                }),
                &repeat(200, |index| symbol(index, "V").replace("(unit 1)", "(unit 1) (dnp yes)")),
            ),
            none(),
        ),
        (
            "a shape with many points",
            empty(),
            schematic(
                &definition("U", "", &{
                    let points = repeat(5_000, |i| format!("(xy {i} {})", i % 2));
                    format!(
                        r#"(polyline (pts {points}) (stroke (width 0) (type default))
                            (fill (type none)))"#
                    )
                }),
                &repeat(200, |index| symbol(index, "V")),
            ),
            none(),
        ),
        (
            "a net with a long name to escape",
            empty(),
            schematic("", &label("label", 1, &"/".repeat(1_000_000))),
            none(),
        ),
        (
            "a bus with many members",
            empty(),
            schematic("", &label("label", 1, &format!("{{{}}}", "A ".repeat(500_000)))),
            none(),
        ),
        (
            "an alias of a bus with many members",
            format!(
                r#"{{"schematic": {{"bus_aliases": {{"A": ["x"{}]}}}}}}"#,
                r#","x""#.repeat(800_000),
            ),
            schematic("", ""),
            none(),
        ),
        (
            "a long text variable",
            format!(r#"{{"text_variables": {{"LONG": "{}"}}}}"#, long.repeat(400)),
            schematic("", ""),
            none(),
        ),
        (
            "a long prefix for the pages of labels",
            format!(
                r#"{{"schematic": {{"drawing": {{
                    "intersheets_ref_show": true, "intersheets_ref_prefix": "{}"}}}}}}"#,
                long.repeat(400),
            ),
            schematic("", ""),
            none(),
        ),
        (
            "a long reference",
            empty(),
            schematic(
                &definition("U", "", ""),
                &symbol(1, "V").replace(
                    r#""Reference" """#,
                    &format!(r#""Reference" "{}""#, long.repeat(400)),
                ),
            ),
            none(),
        ),
        (
            "text with many escapes",
            empty(),
            schematic("", &label("text", 1, &"{".repeat(1_000_000))),
            none(),
        ),
        (
            "text with many marks",
            empty(),
            schematic("", &label("text", 1, &"a_{b}".repeat(200_000))),
            none(),
        ),
        (
            "a box with many spaces",
            empty(),
            schematic("", &{
                let (id, spaces) = (uuid(100), " ".repeat(1_000_000));
                format!(r#"(text_box "{spaces}" (at 0 0 0) (size 1 1) (uuid "{id}"))"#)
            }),
            none(),
        ),
        (
            "many stacked pins",
            empty(),
            schematic(
                &definition(
                    "U",
                    "",
                    &pin(1, "passive").replace(
                        r#"(number "1")"#,
                        &format!(r#"(number "[{}]")"#, ",".repeat(2_000_000)),
                    ),
                ),
                &symbol(1, "V"),
            ),
            none(),
        ),
    ]
}

/// Projects that would take too much for a single thing that is made for a while.
fn projects_with_long_text() -> Vec<Files> {
    let long = "x".repeat(20_000_000);
    let empty = || "{}".to_owned();
    let none = String::new;
    let with_text = |extra: &str, items: &str, text: &str| {
        let items = format!(r#"{items} (text "{text}" (at 0 0 0))"#);
        schematic(&definition("U", extra, &items), &symbol(1, "V"))
    };
    let unreadable = |name: &str| {
        let symbols = format!(r#"(symbol "{name}" (pin_names (offset "x")))"#);
        schematic(&symbols, "")
    };

    vec![
        (
            "a long prefix of references",
            empty(),
            schematic(&definition(&format!("a~{long}"), "", ""), &symbol(1, "V")),
            none(),
        ),
        (
            "a long name of a unit",
            empty(),
            schematic(
                &definition("U", "", &format!(r#"(unit_name "{long}")) (symbol "U_2_1""#)),
                &symbol(1, "V").replace(r#""Reference" """#, r#""Reference" "U1""#),
            ),
            none(),
        ),
        (
            "long keywords",
            empty(),
            with_text(
                &format!(r#"(property "ki_keywords" "{{lt}}{long}" (at 0 0 0))"#),
                "",
                "${SYMBOL_KEYWORDS}",
            ),
            none(),
        ),
        (
            "a long description",
            empty(),
            with_text(
                &format!(r#"(property "Description" "{{lt}}{long}" (at 0 0 0))"#),
                "",
                "${SYMBOL_DESCRIPTION}",
            ),
            none(),
        ),
        (
            "long names of functions",
            empty(),
            with_text(
                "",
                &pin(1, "passive").replace(
                    r#"(number "1")"#,
                    &format!(
                        r#"(number "1") {}"#,
                        repeat(400, |i| {
                            format!(r#"(alternate "{i}{}" passive line)"#, &long[..50_000])
                        }),
                    ),
                ),
                "${PIN_ALT_LIST(1)}",
            ),
            none(),
        ),
        (
            "a net class with a long name",
            empty(),
            schematic("", &{
                let id = uuid(100);
                format!(
                    r#"(netclass_flag "" (length 1) (shape round) (at 0 0 0) (uuid "{id}")
                        (property "Netclass" "{long}" (at 0 0 0) (hide yes)))"#
                )
            }),
            none(),
        ),
        (
            "groups in groups with long prefixes",
            format!(
                r#"{{"schematic": {{"bus_aliases": {{{}}}}}}}"#,
                (0..60)
                    .map(|i| format!(r#""A{i}": ["{}{{A{}}}"]"#, &long[..10_000], i + 1))
                    .collect::<Vec<_>>()
                    .join(","),
            ),
            schematic("", &label("label", 1, "{A0}")),
            none(),
        ),
        (
            "many aliases of buses in a schematic",
            empty(),
            schematic("", &repeat(150_000, |i| format!(r#"(bus_alias "A{i}" (members "x"))"#))),
            none(),
        ),
        ("a symbol with a long name that cannot be read", empty(), unreadable(&long), none()),
    ]
}

/// Projects with something long or large that is used often, but does not have to be copied for that.
fn small_projects() -> Vec<Files> {
    let long = "x".repeat(50_000);
    let empty = || "{}".to_owned();
    let labels = |count| {
        repeat(count, |index| {
            label("label", 2 * index, &format!("N{index}"))
                + &wire(100 + index, [2 * index, 20], [2 * index, 21])
        })
    };

    vec![
        (
            "a file in a symbol",
            empty(),
            schematic(
                &definition("U", "", &pin(1, "passive")).replace(
                    r#"(symbol "U_1_1""#,
                    &format!(
                        r#"(property "Note" "{long}" (at 0 0 0) (hide yes)) (symbol "U_2_1"
                            (text "{long}" (at 0 0 0))) (symbol "U_1_1""#
                    ),
                ),
                &repeat(1_000, |index| symbol(index, "V")),
            ),
            String::new(),
        ),
        (
            "a tuning profile",
            format!(
                r#"{{"net_settings": {{
                    "classes": [{{"name": "Long", "tuning_profile": "{long}"}}],
                    "netclass_patterns": [{{"netclass": "Long", "pattern": "*"}} {}],
                    "meta": {{"version": 5}}}}}}"#,
                repeat(1_000, |i| format!(r#",{{"netclass": "C{i}", "pattern": "/N{i}"}}"#)),
            ),
            schematic("", &labels(1_000)),
            String::new(),
        ),
        (
            "many labels for a bus",
            empty(),
            schematic("", &repeat(500, |index| label("label", index, "B[0..999]"))),
            String::new(),
        ),
        (
            "a net with a long name",
            empty(),
            schematic(
                "",
                &(label("global_label", 0, &long[..25_000])
                    + &label("label", 1, "N").replace("(at 1 20 0)", "(at 0 21 0)")
                    + &wire(99, [0, 20], [0, 21])
                    + &repeat(500, |index| {
                        // The label is called what it says, but the wire what the net is.
                        let x = 10 + index;
                        label("label", x, "N") + &wire(100 + index, [x, 20], [x, 21])
                    })),
            ),
            String::new(),
        ),
    ]
}

fn load((what, project, root, child): &Files) -> Project {
    let leaf = schematic("", "");
    let files: MemoryFiles = [
        ("demo.kicad_pro", project.as_str()),
        ("demo.kicad_sch", root.as_str()),
        ("child.kicad_sch", child.as_str()),
        ("empty.kicad_sch", leaf.as_str()),
    ]
    .into_iter()
    .collect();
    let options = LoadOptions::default().lenient(true);
    let project = Project::load(&files, "demo.kicad_pro", &options).unwrap();
    assert_eq!(project.problems, [], "{what}");
    for schematic in project.schematics.values() {
        let unreadable = schematic.invalid_lib_symbols.len();
        assert_eq!(unreadable, usize::from(what.contains("cannot be read")), "{what}");
        assert_eq!(schematic.invalid_items().count(), 0, "{what}");
    }
    project
}

/// Draws a project with a limit, which it has to keep to.
fn draw(what: &str, project: &Project, limit: usize) -> Result<View, OverBudget> {
    let before = IN_USE.load(Ordering::Relaxed);
    MOST.store(before, Ordering::Relaxed);
    let view = View::new(project, &DesignOptions::default().max_bytes(limit as u64));
    let most = MOST.load(Ordering::Relaxed) - before;
    assert!(most <= MOST_ALLOWED * limit, "{what}: {most} bytes with a limit of {limit}");
    view
}

#[test]
fn memory_is_limited() {
    let large = large_projects().into_iter().chain(projects_with_long_text());
    let small = small_projects().into_iter();

    for (files, is_large) in large.map(|p| (p, true)).chain(small.map(|p| (p, false))) {
        let (what, project) = (files.0, load(&files));
        assert_eq!(draw(what, &project, LIMIT).is_err(), is_large, "{what}");

        for limit in OTHER_LIMITS {
            // More than enough makes no difference.
            if limit < LIMIT || is_large {
                let _ = draw(what, &project, limit);
            }
        }
    }
}
