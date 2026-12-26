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

/// Loads the project within ever higher limits, until one is enough. Gives that limit.
fn load(what: &str, project_file: &str, schematic: &str) -> u64 {
    let files: MemoryFiles =
        [("a.kicad_pro", project_file), ("a.kicad_sch", schematic)].into_iter().collect();
    let text = project_file.len() + schematic.len();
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
    ] {
        load(start, "{}", &schematic(&within(start, text, end), ""));
    }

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
