//! The project file (`.kicad_pro`).

use {
    kanga_kicad_common::Uuid,
    kanga_kicad_json::{Json, ParseError},
    std::collections::BTreeMap,
};

/// A root schematic listed in the project file.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TopLevelSheet {
    /// The sheet's UUID; nil for the default single root.
    pub uuid: Uuid,

    /// The name shown for the sheet.
    pub name: String,

    /// The schematic file, relative to the project directory.
    pub filename: String,
}

/// The strings in a list.
pub(crate) fn strings(list: &[Json]) -> impl Iterator<Item = &str> + Clone {
    list.iter().filter_map(Json::as_str)
}

/// A `.kicad_pro` file.
///
/// The whole file is kept as JSON, so settings this crate does not interpret are preserved;
/// accessors read and write the parts it does. KiCad also fills in every setting it knows when
/// it saves, which this crate does not do.
#[derive(Clone, Debug, PartialEq)]
pub struct ProjectFile {
    /// The file's contents.
    pub json: Json,
}

impl Default for ProjectFile {
    fn default() -> Self {
        Self { json: Json::object() }
    }
}

impl ProjectFile {
    /// Parses a project file.
    pub fn parse(source: &str) -> Result<Self, ParseError> {
        Ok(Self { json: Json::parse(source)? })
    }

    /// Formats the file as KiCad writes it.
    pub fn to_kicad_string(&self) -> String {
        self.json.to_kicad_string()
    }

    /// The file format version (`meta.version`).
    pub fn version(&self) -> Option<i64> {
        self.json.pointer(&["meta", "version"]).and_then(Json::as_i64)
    }

    /// The project file's own name, as recorded (`meta.filename`).
    pub fn filename(&self) -> Option<&str> {
        self.json.pointer(&["meta", "filename"]).and_then(Json::as_str)
    }

    /// Sets `meta.filename`.
    pub fn set_filename(&mut self, filename: &str) {
        self.json.set(&["meta", "filename"], filename.into());
    }

    /// The sheet names by UUID (`sheets`), which KiCad refreshes from the hierarchy on save.
    pub fn sheets(&self) -> Vec<(Uuid, String)> {
        let Some(sheets) = self.json.get("sheets").and_then(Json::as_array) else {
            return Vec::new();
        };

        sheets
            .iter()
            .filter_map(|entry| {
                let [uuid, name] = entry.as_array()?.as_slice() else { return None };
                Some((uuid.as_str()?.parse().ok()?, name.as_str()?.to_owned()))
            })
            .collect()
    }

    /// Sets `sheets`.
    pub fn set_sheets(&mut self, sheets: &[(Uuid, String)]) {
        let entries = sheets
            .iter()
            .map(|(uuid, name)| Json::Array(vec![uuid.to_string().into(), name.as_str().into()]))
            .collect();
        self.json.set(&["sheets"], Json::Array(entries));
    }

    /// The root schematics (`schematic.top_level_sheets`); empty if not recorded.
    pub fn top_level_sheets(&self) -> Vec<TopLevelSheet> {
        let Some(sheets) =
            self.json.pointer(&["schematic", "top_level_sheets"]).and_then(Json::as_array)
        else {
            return Vec::new();
        };

        sheets
            .iter()
            .filter(|entry| entry.as_object().is_some())
            .map(|entry| {
                let text = |key: &str| {
                    entry.get(key).and_then(Json::as_str).unwrap_or_default().to_owned()
                };
                TopLevelSheet {
                    uuid: text("uuid").parse().unwrap_or_default(),
                    name: text("name"),
                    filename: text("filename"),
                }
            })
            .collect()
    }

    /// Sets `schematic.top_level_sheets`.
    pub fn set_top_level_sheets(&mut self, sheets: &[TopLevelSheet]) {
        let entries = sheets
            .iter()
            .map(|sheet| {
                let mut entry = Json::object();
                entry.set(&["uuid"], sheet.uuid.to_string().into());
                entry.set(&["name"], sheet.name.as_str().into());
                entry.set(&["filename"], sheet.filename.as_str().into());
                entry
            })
            .collect();
        self.json.set(&["schematic", "top_level_sheets"], Json::Array(entries));
    }

    /// The project's text variables (`text_variables`).
    pub fn text_variables(&self) -> BTreeMap<String, String> {
        let variables = self.text_variable_entries();
        variables.map(|(name, text)| (name.to_owned(), text.to_owned())).collect()
    }

    /// The names and values of the project's text variables, without copying them.
    pub fn text_variable_entries(&self) -> impl Iterator<Item = (&str, &str)> {
        let variables = self.json.get("text_variables").and_then(Json::as_object);
        variables.into_iter().flatten().filter_map(|(k, v)| Some((k.as_str(), v.as_str()?)))
    }

    /// The project's bus aliases (`schematic.bus_aliases`), or `None` if the project has not
    /// defined any (in which case KiCad imports them from the schematics).
    pub fn bus_aliases(&self) -> Option<BTreeMap<String, Vec<String>>> {
        let copy = |(name, members): (&str, &[Json])| {
            (name.to_owned(), strings(members).map(str::to_owned).collect())
        };
        Some(self.bus_alias_entries()?.map(copy).collect())
    }

    /// The names of the project's bus aliases with their members, of which only [`strings`] count.
    pub(crate) fn bus_alias_entries(&self) -> Option<impl Iterator<Item = (&str, &[Json])>> {
        let aliases = self.json.pointer(&["schematic", "bus_aliases"])?.as_object()?;
        Some(
            aliases.iter().filter_map(|(name, members)| {
                Some((name.as_str(), members.as_array()?.as_slice()))
            }),
        )
    }

    /// Sets `schematic.bus_aliases`.
    pub fn set_bus_aliases(&mut self, aliases: &BTreeMap<String, Vec<String>>) {
        let mut object = Json::object();

        for (name, members) in aliases {
            object.set(
                &[name.as_str()],
                Json::Array(members.iter().map(|m| m.as_str().into()).collect()),
            );
        }

        self.json.set(&["schematic", "bus_aliases"], object);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = r#"{
  "meta": {
    "filename": "demo.kicad_pro",
    "version": 3
  },
  "schematic": {
    "bus_aliases": {
      "DATA": [
        "D0",
        "D1"
      ]
    },
    "top_level_sheets": [
      {
        "filename": "demo.kicad_sch",
        "name": "demo",
        "uuid": "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e"
      }
    ]
  },
  "sheets": [
    [
      "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e",
      "Root"
    ]
  ],
  "text_variables": {
    "REV": "B"
  }
}
"#;

    #[test]
    fn accessors_round_trip() {
        let mut file = ProjectFile::parse(SRC).unwrap();
        assert_eq!(file.version(), Some(3));
        assert_eq!(file.filename(), Some("demo.kicad_pro"));
        assert_eq!(file.sheets()[0].1, "Root");
        assert_eq!(file.top_level_sheets()[0].filename, "demo.kicad_sch");
        assert_eq!(file.text_variables()["REV"], "B");
        assert_eq!(file.bus_aliases().unwrap()["DATA"], ["D0", "D1"]);

        // Writing the same values back changes nothing.
        let sheets = file.sheets();
        file.set_sheets(&sheets);
        let top = file.top_level_sheets();
        file.set_top_level_sheets(&top);
        let aliases = file.bus_aliases().unwrap();
        file.set_bus_aliases(&aliases);
        file.set_filename("demo.kicad_pro");
        assert_eq!(file.to_kicad_string(), SRC);
    }

    #[test]
    fn missing_parts() {
        let file = ProjectFile::default();
        assert!(file.sheets().is_empty() && file.top_level_sheets().is_empty());
        assert!(file.bus_aliases().is_none());
        assert_eq!(file.to_kicad_string(), "{}\n");
    }
}
