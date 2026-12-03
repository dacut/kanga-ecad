//! Netlists of small designs held in memory.

use {
    super::*,
    kanga_kicad_design::DesignOptions,
    kanga_kicad_project::{LoadOptions, MemoryFiles, Project},
};

const ROOT: &str = "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e";

/// A resistor at `x` with `attributes` and the instance extras `instance` (such as variants).
fn resistor(uuid: &str, x: u32, reference: &str, attributes: &str, instance: &str) -> String {
    format!(
        r#"(symbol (lib_id "Device:R") (at {x} 50 90) (unit 1) {attributes} (uuid "{uuid}")
            (property "Reference" "{reference}") (property "Value" "10k")
            (property "MPN" "RC0603")
            (instances (project "demo" (path "/{ROOT}" (reference "{reference}") (unit 1) {instance}))))"#
    )
}

/// R1 (with a variant `Lite` that does not populate it and changes its value) and R2 (not on the
/// board, not in the bill of materials) wired together, and a group holding R1.
fn project() -> Project {
    let variant = r#"(variant (name "Lite") (dnp yes) (field (name "Value") (value "22k")))"#;
    let schematic = format!(
        r#"(kicad_sch (version 20261123) (generator "eeschema") (uuid "{ROOT}") (paper "A4")
            (lib_symbols (symbol "Device:R" (property "Reference" "R") (property "Value" "R")
                (property "Description" "Resistor") (property "Datasheet" "~")
                (symbol "R_1_1"
                    (pin passive line (at 0 3.81 270) (length 1.27) (name "") (number "1"))
                    (pin passive line (at 0 -3.81 90) (length 1.27) (name "") (number "2")))))
            {} {}
            (wire (pts (xy 53.81 50) (xy 66.19 50)) (uuid "00000000-0000-0000-0000-0000000000a1"))
            (label "MID" (at 60 50 0) (uuid "00000000-0000-0000-0000-0000000000a2"))
            (group "G" (uuid "00000000-0000-0000-0000-0000000000a3")
                (members "00000000-0000-0000-0000-000000000001"))
            (sheet_instances (path "/" (page "1"))))"#,
        resistor("00000000-0000-0000-0000-000000000001", 50, "R1", "", variant),
        resistor("00000000-0000-0000-0000-000000000002", 70, "R2", "(in_bom no) (on_board no)", ""),
    );
    let files: MemoryFiles =
        [("demo.kicad_pro", "{}"), ("demo.kicad_sch", schematic.as_str())].into_iter().collect();
    Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap()
}

fn netlist(project: &Project, variant: Option<&str>, flavor: Flavor) -> Netlist {
    let mut options = DesignOptions::default();

    if let Some(variant) = variant {
        options = options.variant(variant);
    }

    let design = Design::new(project, &options);
    let connectivity = Connectivity::new(&design);
    Netlist::new(&design, &connectivity, &NetlistOptions::default().flavor(flavor))
}

fn references(netlist: &Netlist) -> Vec<&str> {
    netlist.components.iter().map(|c| c.reference.as_str()).collect()
}

#[test]
fn board_netlists_list_variants_and_groups() {
    let project = project();
    let board = netlist(&project, None, Flavor::Board);

    // R2 is not on the board.
    assert_eq!(references(&board), ["R1"]);
    let r1 = &board.components[0];
    assert_eq!(r1.value, "10k");
    assert_eq!(
        r1.lib_source,
        LibSource {
            lib: "Device".to_owned(),
            part: "R".to_owned(),
            description: "Resistor".to_owned()
        }
    );
    assert_eq!(r1.fields[0], NameValue { name: "MPN".to_owned(), value: "RC0603".to_owned() });
    assert_eq!(
        r1.variants,
        [ComponentVariant {
            name: "Lite".to_owned(),
            properties: vec![Property { name: "dnp".to_owned(), value: Some("1".to_owned()) }],
            fields: vec![NameValue { name: "Value".to_owned(), value: "22k".to_owned() }],
        }]
    );

    assert_eq!(
        board.variants,
        [VariantInfo { name: "Lite".to_owned(), description: String::new() }]
    );
    assert_eq!(board.groups.len(), 1);
    assert_eq!(board.groups[0].uuid, "/00000000-0000-0000-0000-0000000000a3");
    assert_eq!(board.groups[0].members, ["/00000000-0000-0000-0000-000000000001"]);

    // R2's pin is left out of the net.
    let nodes: Vec<&str> =
        board.nets.iter().flat_map(|n| &n.nodes).map(|n| n.reference.as_str()).collect();
    assert!(!nodes.contains(&"R2"));

    let text = board.to_kicad_sexpr();
    assert!(
        text.contains("\t\t\t(variants\n\t\t\t\t(variant\n\t\t\t\t\t(name \"Lite\")\n"),
        "{text}"
    );
    assert!(text.contains("\t(groups\n\t\t(group\n\t\t\t(name \"G\")\n"), "{text}");

    // The board netlist lists the design without the variant, even when made from the variant.
    let in_variant = netlist(&project, Some("Lite"), Flavor::Board);
    assert_eq!(in_variant.components[0].value, "10k");
    assert_eq!(in_variant.components[0].variants, r1.variants);
}

#[test]
fn generic_netlists_list_every_symbol_in_the_variant() {
    let project = project();
    let generic = netlist(&project, Some("Lite"), Flavor::Generic);

    assert_eq!(references(&generic), ["R1", "R2"]);
    assert!(generic.groups.is_empty() && generic.variants.is_empty());

    let r1 = &generic.components[0];
    assert_eq!(r1.value, "22k");
    assert!(r1.properties.contains(&Property { name: "dnp".to_owned(), value: None }));
    assert!(r1.variants.is_empty());

    let xml = generic.to_xml();
    assert!(xml.starts_with(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<export version=\"E\">\n  <design>\n"
    ));
    assert!(xml.contains("\n    <comp ref=\"R1\">\n      <value>22k</value>\n"), "{xml}");
    assert!(xml.contains("<property name=\"dnp\"/>"), "{xml}");
    assert!(!xml.contains("<groups"), "{xml}");
    assert!(xml.ends_with("</export>\n"));
}

#[test]
fn bom_netlists_leave_out_symbols_not_in_the_bom() {
    let project = project();
    let bom = netlist(&project, None, Flavor::Bom);
    assert_eq!(references(&bom), ["R1"]);
}

#[test]
fn title_blocks_resolve_project_variables() {
    let schematic = format!(
        r#"(kicad_sch (version 20261123) (generator "eeschema") (uuid "{ROOT}") (paper "A4")
            (title_block (title "${{PROJECTNAME}} ${{REV}}") (date "${{CURRENT_DATE}}")
                (comment 1 "${{UNKNOWN}}"))
            (lib_symbols)
            (sheet_instances (path "/" (page "1"))))"#
    );
    let files: MemoryFiles = [
        ("demo.kicad_pro", r#"{"text_variables": {"REV": "B"}}"#),
        ("demo.kicad_sch", schematic.as_str()),
    ]
    .into_iter()
    .collect();
    let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
    let design = Design::new(&project, &DesignOptions::default().current_date("2026-12-02"));
    let connectivity = Connectivity::new(&design);
    let netlist = Netlist::new(&design, &connectivity, &NetlistOptions::default());

    let block = &netlist.design.sheets[0].title_block;
    assert_eq!((block.title.as_str(), block.date.as_str()), ("demo B", "2026-12-02"));
    assert_eq!(block.comments[0], "${UNKNOWN}");
    assert_eq!(
        netlist.design.text_variables,
        [NameValue { name: "REV".to_owned(), value: "B".to_owned() }]
    );
}

#[test]
fn unit_names_and_part_pins() {
    let schematic = format!(
        r#"(kicad_sch (version 20261123) (generator "eeschema") (uuid "{ROOT}") (paper "A4")
            (lib_symbols
                (symbol "Amp:Named" (body_styles demorgan) (property "Reference" "U")
                    (property "Value" "Named")
                    (symbol "Named_1_1" (unit_name "Left")
                        (pin input line (at 0 0 0) (length 1.27) (name "A") (number "1"))
                        (pin input line (at 0 2.54 0) (length 1.27) (name "B") (number "01")))
                    (symbol "Named_1_2" (unit_name "Right")
                        (pin input line (at 0 0 0) (length 1.27) (name "A") (number "1")))))
            (symbol (lib_id "Amp:Named") (at 50 50 0) (unit 1)
                (uuid "00000000-0000-0000-0000-000000000001")
                (property "Reference" "U1") (property "Value" "Named")
                (instances (project "demo" (path "/{ROOT}" (reference "U1") (unit 1)))))
            (sheet_instances (path "/" (page "1"))))"#
    );
    let files: MemoryFiles =
        [("demo.kicad_pro", "{}"), ("demo.kicad_sch", schematic.as_str())].into_iter().collect();
    let project = Project::load(&files, "demo.kicad_pro", &LoadOptions::default()).unwrap();
    let netlist = netlist(&project, None, Flavor::Board);

    // The last body style's name for the unit, as KiCad keeps it.
    let units = &netlist.components[0].units;
    assert_eq!(
        units,
        &[UnitPins { name: "Right".to_owned(), pins: vec!["01".to_owned(), "1".to_owned()] }]
    );

    let pins: Vec<&str> = netlist.lib_parts[0].pins.iter().map(|pin| pin.num.as_str()).collect();
    assert_eq!(pins, ["1", "01"]);
}
