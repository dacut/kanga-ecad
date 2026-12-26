//! Small files that take a lot of memory to read, if that is not limited.

use {
    kanga_kicad_project::{DesignLimits, LoadError, LoadOptions, MemoryFiles, Project},
    std::{
        alloc::{GlobalAlloc, Layout, System},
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

/// How long the texts are, in bytes.
const BYTES: usize = 100_000;

fn schematic(symbols: &str, items: &str) -> String {
    format!(
        r#"(kicad_sch (version 20261123) (generator "eeschema")
            (uuid "00000000-0000-0000-0000-000000000001") (paper "A4") (lib_symbols {symbols})
            {items} (sheet_instances (path "/" (page "1"))))"#
    )
}

fn load(what: &str, project_file: &str, schematic: &str) -> u64 {
    load_files(what, &[("a.kicad_pro", project_file), ("a.kicad_sch", schematic)])
}

/// Loads the project within ever higher limits, until one is enough. Gives that limit.
fn load_files(what: &str, files: &[(&str, &str)]) -> u64 {
    let text = files.iter().map(|(_, text)| text.len()).sum::<usize>();
    let files: MemoryFiles = files.iter().copied().collect();
    let mut memory = 200_000;

    loop {
        let limits = DesignLimits { bytes: u64::MAX, sheets: 100_000, depth: 10, memory };
        let before = IN_USE.load(Ordering::Relaxed);
        MOST.store(before, Ordering::Relaxed);
        let options = LoadOptions::default().lenient(true).limits(limits);
        let project = Project::load(&files, "a.kicad_pro", &options);
        let taken = MOST.load(Ordering::Relaxed) - before;

        // The text is not counted, of which there can be two copies.
        assert!(taken <= memory as usize + 2 * text, "{what}: {taken} of {memory} bytes");

        match project {
            Ok(_) => return memory,
            Err(LoadError::TooLarge(_)) => memory += memory / 10,
            Err(error) => panic!("{what}: {error}"),
        }
    }
}

#[test]
fn limited_memory() {
    let repeat = |text: &str| text.repeat(BYTES / text.len());
    // Something in what is repeated many times.
    let within = |start: &str, text: &str, end: &str| format!("{start}{}{end}", repeat(text));

    // What is on a sheet. Most of it cannot be read, and is kept as it is.
    let deep = format!("{}{}", "(".repeat(100), ")".repeat(100));
    let uuid = r#"(uuid "00000000-0000-0000-0000-000000000002")"#;
    for item in [
        "a ",
        r#""" "#,
        "()",
        "(a)",
        "(a a a a a)",
        &deep,
        "(wire)",
        &format!("(wire (pts (xy 1 2) (xy 3 4)) {uuid})"),
        "(junction)",
        "(junction (at 1 2))",
        "(bus_entry)",
        "(no_connect)",
        "(text)",
        r#"(text "a")"#,
        r#"(text_box "a")"#,
        r#"(label "a")"#,
        r#"(global_label "a")"#,
        r#"(symbol)"#,
        r#"(symbol (lib_id "a"))"#,
        "(sheet)",
        "(table)",
        "(image)",
        "(group)",
        "(rule_area)",
        "(polyline)",
        "(rectangle)",
        r#"(bus_alias "" (members))"#,
        "(net_chain)",
        "(lib_symbols)",
        r#"(lib_symbols (symbol "a"))"#,
        "(sheet_instances (path \"\"))",
        "(symbol_instances (path \"\"))",
    ] {
        load(item, "{}", &schematic("", &repeat(item)));
    }

    // The same in others that hold many.
    for (start, text, end) in [
        ("(a ", "a ", ")"),
        ("(polyline (pts ", "(xy 1 2)", "))"),
        ("(group \"\" (members ", "a ", "))"),
        ("(symbol (lib_id \"a\") ", r#"(property "a" "")"#, ")"),
        ("(symbol (lib_id \"a\") ", "(pin \"\")", ")"),
        ("(symbol (lib_id \"a\") (instances (project \"\" ", "(path \"\")", ")))"),
        ("(symbol (lib_id \"a\") (instances ", "(project \"\")", "))"),
        (
            "(symbol (lib_id \"a\") (instances (project \"\" ",
            "(path \"\" (variant (field)))",
            ")))",
        ),
        ("(symbol (lib_id \"a\") (instances (project \"\" (path \"", "/a", "\"))))"),
        ("(symbol (lib_id \"a\") (instances (project \"\" (path \"", "\\x2fa", "\"))))"),
        ("(symbol (lib_id \"a\") (pin_map_override ", "(edit \"\" \"\")", "))"),
        ("(symbol_instances (path \"", "/a", "\"))"),
        ("(sheet_instances (path \"", "/a", "\"))"),
        ("(text \"", "a", "\")"),
        ("(junction (uuid \"", "\x7f", "\"))"),
        ("(junction (uuid ", "\x7f", "))"),
        ("(junction (at ", "1", " 1) (diameter 0) (color 1 1 1 1) (uuid x))"),
        ("(symbol (unit ", "1", "))"),
        ("(junction (", "a", "))"),
        ("(junction (at (", "a", " 1)))"),
        ("(symbol (lib_id \"a\") (instances (project \"\" (path \"/", "\x7f", "\"))))"),
        ("(text \"", "a", ""),
        ("(sheet ", "(pin \"\" input)", ")"),
        ("(sheet ", r#"(property "a" "")"#, ")"),
        ("(table (cells ", "(table_cell \"\")", "))"),
    ] {
        load(start, "{}", &schematic("", &within(start, text, end)));
    }

    for (start, text, end) in [
        ("", "(symbol \"a\")", ""),
        ("", "()", ""),
        ("(symbol \"a\" ", "(symbol \"a_1_1\")", ")"),
        ("(symbol \"a\" (symbol \"a_1_1\" ", "(pin input line)", "))"),
        ("(symbol \"a\" (symbol \"a_1_1\" ", "(rectangle)", "))"),
        ("(symbol \"a\" (symbol \"a_1_1\" ", "(text \"\")", "))"),
        ("(symbol \"a\" ", r#"(property "a" "")"#, ")"),
        ("(symbol \"a\" (property \"ki_fp_filters\" \"", "a ", "\"))"),
        ("(symbol \"a\" (property \"ki_fp_filters\" \"", "a\\t", "\"))"),
        ("(symbol \"a\" (property ki_fp_filters \"", "a ", "\"))"),
        ("(symbol \"a\" (property private \"ki_fp_filters\" \"", "a ", "\"))"),
        ("(symbol \"a\" (pin_maps ", "(pin_map \"\")", "))"),
        ("(symbol \"a\" (pin_maps (pin_map \"\" ", "(entry \"\" \"\")", ")))"),
        ("(symbol \"a\" (jumper_pin_groups ", "(\"a\")", "))"),
        ("(symbol \"a\" (symbol \"a", "_a", "\"))"),
    ] {
        load(start, "{}", &schematic(&within(start, text, end), ""));
    }

    let names = |start: &str, name: &dyn Fn(usize) -> String, end: &str| {
        format!("{start}{}{end}", (0..BYTES / 15).map(name).collect::<String>())
    };
    let fields = names("(symbol \"a\" ", &|n| format!(r#"(property "{n}" "")"#), ")");
    load("fields with names", "{}", &schematic(&fields, ""));
    let fields = names("(symbol (lib_id \"a\") ", &|n| format!(r#"(property "{n}" "")"#), ")");
    load("placed fields with names", "{}", &schematic("", &fields));
    let maps = names("(symbol \"a\" (pin_maps ", &|n| format!(r#"(pin_map "{n}")"#), "))");
    load("pin maps with names", "{}", &schematic(&maps, ""));
    let entries =
        names("(symbol \"a\" (pin_maps (pin_map \"\" ", &|n| format!(r#"(entry "{n}" "")"#), ")))");
    load("pin map entries with names", "{}", &schematic(&entries, ""));

    // Settings of the project, and sheets that it lists.
    let empty = schematic("", "");
    let keys: String = (0..BYTES / 10).map(|key| format!(r#""{key}":"","#)).collect();
    for json in [
        within("[", "0,", "0]"),
        within("[", "{},", "0]"),
        within("[", "[],", "0]"),
        within("[", "[0],", "0]"),
        within("[", r#"{"":0},"#, "0]"),
        within("[", r#"{"":{"":{"":0}}},"#, "0]"),
        within("[", r#""","#, "0]"),
        format!(r#"{{{keys}"":""}}"#),
    ] {
        load(&json[..20], &format!(r#"{{"a": {json}}}"#), &empty);
        load(&json[..20], &format!(r#"{{"text_variables": {json}}}"#), &empty);
        load(&json[..20], &format!(r#"{{"schematic": {{"bus_aliases": {json}}}}}"#), &empty);
        load(&json[..20], &format!(r#"{{"schematic": {{"top_level_sheets": {json}}}}}"#), &empty);
    }

    // What is copied to each use of a sheet, or made for each, or said about each.
    const USES: usize = 300;
    let some_sheets = |uses: usize, file: &str| -> String {
        let sheet = |use_: usize| {
            format!(
                r#"(sheet (uuid "00000000-0000-0000-0001-{use_:012}")
                    (property "Sheetname" "") (property "Sheetfile" "{file}"))"#
            )
        };
        (0..uses).map(sheet).collect()
    };
    let sheets = |file: &str| some_sheets(USES, file);
    let root = schematic("", &sheets("b.kicad_sch"));
    let long = "a".repeat(BYTES);
    let symbol_uuid = r#"(uuid "00000000-0000-0000-0000-000000000003")"#;
    for (what, item) in [
        ("references", format!(r#"(property "Reference" "{long}")"#)),
        ("instances", format!(r#"(instances (project "" (path "" (reference "{long}"))))"#)),
        ("variants", {
            let start = r#"(instances (project "" (path "" "#;
            let variants = (0..BYTES / 50).map(|n| format!(r#"(variant (name "{n}") (field))"#));
            format!("{start}{})))", variants.collect::<String>())
        }),
    ] {
        let item = schematic("", &format!(r#"(symbol (lib_id "a") {symbol_uuid} {item})"#));
        load_files(what, &[("a.kicad_pro", "{}"), ("a.kicad_sch", &root), ("b.kicad_sch", &item)]);
    }
    let symbols: String = (0..300)
        .map(|n| format!(r#"(symbol (lib_id "a") (uuid "00000000-0000-0000-0002-{n:012}"))"#))
        .collect();
    for (what, file) in [
        ("symbols", schematic("", &symbols)),
        ("invalid", format!("(kicad_sch (version 20261123) (uuid {long}))")),
        ("invalid number", format!("(kicad_sch (version {long}))")),
        ("sheets in sheets", schematic("", &some_sheets(10, "c.kicad_sch"))),
        ("sheets that contain themselves", schematic("", &sheets("b.kicad_sch"))),
    ] {
        load_files(what, &[("a.kicad_pro", "{}"), ("a.kicad_sch", &root), ("b.kicad_sch", &file)]);
    }
    let variables = format!(r#"{{"text_variables": {{"X": "{}"}}}}"#, "a".repeat(30_000));
    load("long paths", &variables, &schematic("", &sheets("${X}")));

    // Lists in old roots, for each of the symbols and sheets, and for each sheet with the root.
    let old = |items: &str, lists: &str| {
        let text = schematic("", items).replace("20261123", "20220914");
        text.replace("(sheet_instances", &format!("{lists} (sheet_instances"))
    };
    let paths: String = (0..USES)
        .map(|n| {
            format!(
                r#"(path "/00000000-0000-0000-0001-{n:012}/00000000-0000-0000-0000-000000000003"
                    (reference "{}") (unit 1) (value "b") (footprint "c"))"#,
                "a".repeat(n)
            )
        })
        .collect();
    let lists = format!("(symbol_instances {paths})");
    let root = old(&sheets("b.kicad_sch"), &lists);
    let symbol = schematic("", &format!(r#"(symbol (lib_id "a") {symbol_uuid})"#));
    load_files(
        "old lists",
        &[("a.kicad_pro", "{}"), ("a.kicad_sch", &root), ("b.kicad_sch", &symbol)],
    );
    let roots = |n| {
        format!(
            r#"{{"uuid": "00000000-0000-0000-0003-{n:012}", "name": "", "filename": "a.kicad_sch"}}"#
        )
    };
    let roots = (0..100).map(roots).collect::<Vec<_>>().join(",");
    let project_file = format!(r#"{{"schematic": {{"top_level_sheets": [{roots}]}}}}"#);
    load("old lists of many roots", &project_file, &old("", &lists));

    // What KiCad writes takes much less than any of these.
    let wire = |index: usize| {
        format!(
            r#"(wire (pts (xy {index}.27 20.32) (xy {index}.27 25.4)) (stroke (width 0)
                (type default)) (uuid "00000000-0000-0000-0000-{index:012}"))"#
        )
    };
    let text = schematic("", &(0..BYTES / 150).map(wire).collect::<String>());
    let memory = load("wires", "{}", &text);
    assert!(memory < 100 * text.len() as u64, "{memory} for {}", text.len());
}
