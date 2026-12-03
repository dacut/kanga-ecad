//! Netlists as JSON, in this crate's own format.

use {crate::Netlist, serde::Serialize};

/// The name of the JSON format, in its `format` member.
pub const JSON_FORMAT: &str = "kanga-netlist";

/// The version of the JSON format, in its `version` member. It changes when the format changes
/// in a way readers would notice.
pub const JSON_VERSION: u32 = 1;

/// The document: the format's name and version, then the netlist's members.
#[derive(Serialize)]
struct Document<'a> {
    format: &'static str,
    version: u32,
    #[serde(flatten)]
    netlist: &'a Netlist,
}

/// `netlist` as pretty-printed JSON.
pub(crate) fn to_json(netlist: &Netlist) -> String {
    let document = Document { format: JSON_FORMAT, version: JSON_VERSION, netlist };

    // The netlist holds only strings, numbers, booleans, and lists, which always serialize.
    serde_json::to_string_pretty(&document).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use {super::*, crate::Flavor};

    #[test]
    fn header() {
        let netlist = Netlist {
            flavor: Flavor::Generic,
            design: Default::default(),
            components: Vec::new(),
            groups: Vec::new(),
            variants: Vec::new(),
            lib_parts: Vec::new(),
            libraries: Vec::new(),
            nets: Vec::new(),
        };
        let json = to_json(&netlist);
        assert!(json.starts_with(
            "{\n  \"format\": \"kanga-netlist\",\n  \"version\": 1,\n  \"flavor\": \"generic\","
        ));
    }
}
