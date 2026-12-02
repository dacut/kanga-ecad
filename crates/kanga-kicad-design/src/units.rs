//! How units are named in references (`U1A`, `U1.2`).

use kanga_kicad_project::ProjectFile;

/// The project's settings for naming units in references: `schematic.subpart_id_separator` and
/// `schematic.subpart_first_id` in the project file (KiCad's `SCHEMATIC_SETTINGS::SubReference`).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct UnitNaming {
    /// The character between a reference and its unit, if any (`.` gives `U1.A`).
    pub separator: Option<char>,

    /// The first unit's name: a letter (`A` or `a`) names units with letters, and a digit names
    /// them with numbers.
    pub first_id: char,
}

impl Default for UnitNaming {
    /// No separator, and units named from `A`: `U1A`, `U1B`.
    fn default() -> Self {
        Self { separator: None, first_id: 'A' }
    }
}

impl UnitNaming {
    /// The settings in `file`. A setting that is missing or out of KiCad's range (0 to 126 for
    /// the separator, `1` to `z` for the first ID) gets its default, as KiCad reads it.
    pub fn from_project_file(file: &ProjectFile) -> Self {
        let setting = |name: &str, min: i64, max: i64| {
            file.json
                .pointer(&["schematic", name])
                .and_then(|value| value.as_i64())
                .filter(|value| (min..=max).contains(value))
                .and_then(|value| u32::try_from(value).ok())
                .and_then(char::from_u32)
        };

        Self {
            separator: setting("subpart_id_separator", 0, 126).filter(|c| *c != '\0'),
            first_id: setting("subpart_first_id", i64::from(b'1'), i64::from(b'z')).unwrap_or('A'),
        }
    }

    /// The name of `unit`, with the separator before it if `separator` is set: `A` for unit 1
    /// by default. Units below 1 have no name.
    pub fn unit_name(&self, unit: i32, with_separator: bool) -> String {
        let mut name = String::new();

        if unit < 1 {
            return name;
        }

        if let Some(separator) = self.separator.filter(|_| with_separator) {
            name.push(separator);
        }

        if self.first_id.is_ascii_digit() {
            name.push_str(&unit.to_string());
        } else {
            name.push_str(&letter_name(unit, self.first_id));
        }

        name
    }
}

/// KiCad's `LIB_SYMBOL::LetterSubReference`: `A` to `Z` for units 1 to 26, then `AA`, `AB`, and
/// so on, starting from `first` (`A` or `a`).
pub(crate) fn letter_name(unit: i32, first: char) -> String {
    let mut letters = Vec::new();
    let mut unit = unit;

    loop {
        let offset = (unit - 1).rem_euclid(26);
        letters.push(char::from_u32(u32::from(first) + offset.unsigned_abs()).unwrap_or(first));
        unit = (unit - offset) / 26;

        if unit <= 0 {
            break;
        }
    }

    letters.iter().rev().collect()
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_project::ProjectFile};

    #[test]
    fn letters() {
        assert_eq!(letter_name(1, 'A'), "A");
        assert_eq!(letter_name(26, 'A'), "Z");
        assert_eq!(letter_name(27, 'A'), "AA");
        assert_eq!(letter_name(28, 'A'), "AB");
        assert_eq!(letter_name(2, 'a'), "b");
    }

    #[test]
    fn settings() {
        let file = ProjectFile::parse(
            r#"{"schematic": {"subpart_id_separator": 46, "subpart_first_id": 49}}"#,
        )
        .unwrap();
        let naming = UnitNaming::from_project_file(&file);
        assert_eq!(naming, UnitNaming { separator: Some('.'), first_id: '1' });
        assert_eq!(naming.unit_name(3, true), ".3");
        assert_eq!(naming.unit_name(3, false), "3");
        assert_eq!(naming.unit_name(0, true), "");

        // Out of range: the defaults.
        let file = ProjectFile::parse(
            r#"{"schematic": {"subpart_id_separator": 200, "subpart_first_id": 48}}"#,
        )
        .unwrap();
        assert_eq!(UnitNaming::from_project_file(&file), UnitNaming::default());
        assert_eq!(UnitNaming::default().unit_name(2, true), "B");
    }
}
