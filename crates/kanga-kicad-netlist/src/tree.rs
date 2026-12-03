//! The element tree KiCad builds for a netlist (its `XNODE` tree), and the two ways KiCad writes
//! it: as S-expressions (`XNODE::Format`, then `KICAD_FORMAT::Prettify`) and as XML
//! (`wxXmlDocument::Save` with an indent of 2).

use {
    crate::{Component, Flavor, Netlist},
    kanga_kicad_sexpr::{FormatMode, prettify},
    kanga_kicad_symbol::unescape,
};

/// An element: a name, attributes, and children.
struct Element {
    name: &'static str,
    attributes: Vec<(&'static str, String)>,
    children: Vec<Child>,
}

/// An element's child.
enum Child {
    Element(Element),
    Text(String),
}

impl Element {
    fn new(name: &'static str) -> Self {
        Self { name, attributes: Vec::new(), children: Vec::new() }
    }

    /// An element holding `text`, if it is not empty (KiCad's `node( name, text )`).
    fn text(name: &'static str, text: &str) -> Self {
        let mut element = Self::new(name);

        if !text.is_empty() {
            element.children.push(Child::Text(text.to_owned()));
        }

        element
    }

    fn attribute(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.attributes.push((name, value.into()));
        self
    }

    fn child(mut self, child: Element) -> Self {
        self.children.push(Child::Element(child));
        self
    }

    fn push(&mut self, child: Element) {
        self.children.push(Child::Element(child));
    }
}

/// The netlist in KiCad's S-expression format.
pub(crate) fn to_kicad_sexpr(netlist: &Netlist) -> String {
    let mut out = String::new();
    format_sexpr(&root(netlist, false), false, &mut out);
    prettify(&out, FormatMode::Normal)
}

/// The netlist in KiCad's XML format.
pub(crate) fn to_xml(netlist: &Netlist) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    format_xml(&root(netlist, true), 0, &mut out);
    out.push('\n');
    out
}

/// KiCad's `XNODE::Format`.
fn format_sexpr(element: &Element, has_next: bool, out: &mut String) {
    out.push('(');
    out.push_str(element.name);

    for (name, value) in &element.attributes {
        out.push_str(" (");
        out.push_str(name);
        out.push(' ');
        quote(value, out);
        out.push(')');
    }

    let count = element.children.len();

    for (index, child) in element.children.iter().enumerate() {
        match child {
            Child::Element(child) => {
                if index == 0 {
                    out.push('\n');
                }

                format_sexpr(child, index + 1 < count, out);
            }
            Child::Text(text) => {
                out.push(' ');
                quote(text, out);
            }
        }
    }

    out.push(')');

    if has_next {
        out.push('\n');
    }
}

/// KiCad's `OUTPUTFORMATTER::Quotes`.
fn quote(text: &str, out: &mut String) {
    out.push('"');

    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(c),
        }
    }

    out.push('"');
}

/// wxWidgets' `OutputNode`, with an indent step of 2.
fn format_xml(element: &Element, indent: usize, out: &mut String) {
    out.push('<');
    out.push_str(element.name);

    for (name, value) in &element.attributes {
        out.push(' ');
        out.push_str(name);
        out.push_str("=\"");
        escape_xml(value, true, out);
        out.push('"');
    }

    if element.children.is_empty() {
        out.push_str("/>");
        return;
    }

    out.push('>');

    for child in &element.children {
        match child {
            Child::Element(child) => {
                newline(indent + 2, out);
                format_xml(child, indent + 2, out);
            }
            Child::Text(text) => escape_xml(text, false, out),
        }
    }

    if matches!(element.children.last(), Some(Child::Element(_))) {
        newline(indent, out);
    }

    out.push_str("</");
    out.push_str(element.name);
    out.push('>');
}

fn newline(indent: usize, out: &mut String) {
    out.push('\n');
    out.extend(std::iter::repeat_n(' ', indent));
}

/// wxWidgets' `OutputEscapedString`.
fn escape_xml(text: &str, attribute: bool, out: &mut String) {
    for c in text.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '\r' => out.push_str("&#xD;"),
            '"' if attribute => out.push_str("&quot;"),
            '\t' if attribute => out.push_str("&#x9;"),
            '\n' if attribute => out.push_str("&#xA;"),
            _ => out.push(c),
        }
    }
}

/// The tree of `netlist` (KiCad's `makeRoot`). `xml` is whether it is for the XML writer, which
/// writes a component's UUIDs as one text separated by spaces.
fn root(netlist: &Netlist, xml: bool) -> Element {
    let board = netlist.flavor == Flavor::Board;
    let mut root = Element::new("export").attribute("version", "E");

    root.push(design(netlist));

    let mut components = Element::new("components");

    for component in &netlist.components {
        components.push(comp(component, board, xml));
    }

    root.push(components);

    if board {
        let mut groups = Element::new("groups");

        for group in &netlist.groups {
            let mut members = Element::new("members");

            for member in &group.members {
                members.push(Element::new("member").attribute("uuid", member.clone()));
            }

            groups.push(
                Element::new("group")
                    .attribute("name", group.name.clone())
                    .attribute("uuid", group.uuid.clone())
                    .attribute("lib_id", group.lib_id.clone())
                    .child(members),
            );
        }

        root.push(groups);

        let mut variants = Element::new("variants");

        for variant in &netlist.variants {
            let mut element = Element::new("variant").attribute("name", variant.name.clone());

            if !variant.description.is_empty() {
                element = element.attribute("description", variant.description.clone());
            }

            variants.push(element);
        }

        root.push(variants);
    }

    let mut lib_parts = Element::new("libparts");

    for part in &netlist.lib_parts {
        let mut element = Element::new("libpart")
            .attribute("lib", part.lib.clone())
            .attribute("part", part.part.clone());

        if !part.description.is_empty() {
            element.push(Element::text("description", &part.description));
        }

        if !part.docs.is_empty() {
            element.push(Element::text("docs", &part.docs));
        }

        if !part.footprints.is_empty() {
            let mut footprints = Element::new("footprints");

            for filter in &part.footprints {
                footprints.push(Element::text("fp", filter));
            }

            element.push(footprints);
        }

        let mut fields = Element::new("fields");

        for field in &part.fields {
            fields.push(Element::text("field", &field.value).attribute("name", field.name.clone()));
        }

        element.push(fields);

        if !part.pins.is_empty() {
            let mut pins = Element::new("pins");

            for pin in &part.pins {
                pins.push(
                    Element::new("pin")
                        .attribute("num", pin.num.clone())
                        .attribute("name", pin.name.clone())
                        .attribute("type", pin.pin_type.clone()),
                );
            }

            element.push(pins);
        }

        lib_parts.push(element);
    }

    root.push(lib_parts);

    let mut libraries = Element::new("libraries");

    for library in &netlist.libraries {
        libraries.push(
            Element::new("library")
                .attribute("logical", library.logical.clone())
                .child(Element::text("uri", &library.uri)),
        );
    }

    root.push(libraries);

    let mut nets = Element::new("nets");

    for net in &netlist.nets {
        let mut element = Element::new("net")
            .attribute("code", net.code.to_string())
            .attribute("name", net.name.clone())
            .attribute("class", net.class.clone());

        for node in &net.nodes {
            let mut child = Element::new("node")
                .attribute("ref", node.reference.clone())
                .attribute("pin", node.pin.clone());

            if let Some(function) = &node.pin_function {
                child = child.attribute("pinfunction", function.clone());
            }

            element.push(child.attribute("pintype", node.pin_type.clone()));
        }

        nets.push(element);
    }

    root.push(nets);
    root
}

/// The header (KiCad's `makeDesignHeader`).
fn design(netlist: &Netlist) -> Element {
    let header = &netlist.design;
    let mut design = Element::new("design")
        .child(Element::text("source", &header.source))
        .child(Element::text("date", &header.date))
        .child(Element::text("tool", &header.tool));

    for variable in &header.text_variables {
        design.push(
            Element::text("textvar", &variable.value).attribute("name", variable.name.clone()),
        );
    }

    for sheet in &header.sheets {
        let block = &sheet.title_block;
        let mut title_block = Element::new("title_block")
            .child(Element::text("title", &block.title))
            .child(Element::text("company", &block.company))
            .child(Element::text("rev", &block.rev))
            .child(Element::text("date", &block.date))
            .child(Element::text("source", &block.source));

        for (index, comment) in block.comments.iter().enumerate() {
            title_block.push(
                Element::new("comment")
                    .attribute("number", (index + 1).to_string())
                    .attribute("value", comment.clone()),
            );
        }

        design.push(
            Element::new("sheet")
                .attribute("number", sheet.number.to_string())
                .attribute("name", sheet.name.clone())
                .attribute("tstamps", sheet.tstamps.clone())
                .child(title_block),
        );
    }

    design
}

/// A component (KiCad's `makeSymbols`, for one symbol).
fn comp(component: &Component, board: bool, xml: bool) -> Element {
    let value = if component.value.is_empty() { "~" } else { component.value.as_str() };
    let mut comp = Element::new("comp")
        .attribute("ref", component.reference.clone())
        .child(Element::text("value", value));

    for (name, text) in [
        ("footprint", &component.footprint),
        ("datasheet", &component.datasheet),
        ("description", &component.description),
    ] {
        if !text.is_empty() {
            comp.push(Element::text(name, text));
        }
    }

    let mut fields = Element::new("fields");

    for field in &component.fields {
        fields.push(Element::text("field", &field.value).attribute("name", field.name.clone()));
    }

    comp.push(fields);

    let source = &component.lib_source;
    comp.push(
        Element::new("libsource")
            .attribute("lib", source.lib.clone())
            .attribute("part", source.part.clone())
            .attribute("description", source.description.clone()),
    );

    for property in &component.properties {
        let mut element = Element::new("property").attribute("name", property.name.clone());

        if let Some(value) = &property.value {
            element = element.attribute("value", value.clone());
        }

        comp.push(element);
    }

    if board && !component.variants.is_empty() {
        let mut variants = Element::new("variants");

        for variant in &component.variants {
            let mut element = Element::new("variant").attribute("name", variant.name.clone());

            for property in &variant.properties {
                let mut child = Element::new("property").attribute("name", property.name.clone());

                if let Some(value) = &property.value {
                    child = child.attribute("value", value.clone());
                }

                element.push(child);
            }

            if !variant.fields.is_empty() {
                let mut fields = Element::new("fields");

                for field in &variant.fields {
                    fields.push(
                        Element::text("field", &field.value).attribute("name", field.name.clone()),
                    );
                }

                element.push(fields);
            }

            variants.push(element);
        }

        comp.push(variants);
    }

    if !component.keywords.is_empty() {
        comp.push(
            Element::new("property")
                .attribute("name", "ki_keywords")
                .attribute("value", component.keywords.clone()),
        );
    }

    if !component.footprint_filters.is_empty() {
        comp.push(
            Element::new("property")
                .attribute("name", "ki_fp_filters")
                .attribute("value", component.footprint_filters.clone()),
        );
    }

    if component.duplicate_pin_numbers_are_jumpers {
        comp.push(Element::text("duplicate_pin_numbers_are_jumpers", "1"));
    }

    if !component.jumper_pin_groups.is_empty() {
        let mut groups = Element::new("jumper_pin_groups");

        for group in &component.jumper_pin_groups {
            let mut element = Element::new("group");

            for pin in group {
                element.push(Element::text("pin", pin));
            }

            groups.push(element);
        }

        comp.push(groups);
    }

    comp.push(
        Element::new("sheetpath")
            .attribute("names", component.sheet_names.clone())
            .attribute("tstamps", component.sheet_tstamps.clone()),
    );

    if !component.component_classes.is_empty() {
        let mut classes = Element::new("component_classes");

        for class in &component.component_classes {
            classes.push(Element::text("class", &unescape(class)));
        }

        comp.push(classes);
    }

    let mut tstamps = Element::new("tstamps");

    if xml {
        tstamps.children.push(Child::Text(component.tstamps.join(" ")));
    } else {
        for uuid in &component.tstamps {
            tstamps.children.push(Child::Text(uuid.clone()));
        }
    }

    comp.push(tstamps);

    let mut units = Element::new("units");

    for unit in &component.units {
        let mut pins = Element::new("pins");

        for pin in &unit.pins {
            pins.push(Element::new("pin").attribute("num", pin.clone()));
        }

        units.push(Element::new("unit").attribute("name", unit.name.clone()).child(pins));
    }

    comp.push(units);
    comp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sexpr_quoting() {
        let mut out = String::new();
        quote("a\"b\\c\nd", &mut out);
        assert_eq!(out, r#""a\"b\\c\nd""#);
    }

    #[test]
    fn xml_layout() {
        let element = Element::new("a")
            .attribute("x", "<\"&\n>")
            .child(Element::text("b", "1 < 2"))
            .child(Element::new("c"));
        let mut out = String::new();
        format_xml(&element, 0, &mut out);
        assert_eq!(out, "<a x=\"&lt;&quot;&amp;&#xA;&gt;\">\n  <b>1 &lt; 2</b>\n  <c/>\n</a>");
    }

    #[test]
    fn sexpr_layout() {
        let element = Element::new("a")
            .attribute("x", "1")
            .child(Element::text("b", "t").attribute("n", "v"))
            .child(Element::new("c"));
        let mut out = String::new();
        format_sexpr(&element, false, &mut out);
        assert_eq!(out, "(a (x \"1\")\n(b (n \"v\") \"t\")\n(c))");
        assert_eq!(
            prettify(&out, FormatMode::Normal),
            "(a\n\t(x \"1\")\n\t(b\n\t\t(n \"v\") \"t\")\n\t(c)\n)\n"
        );
    }
}
