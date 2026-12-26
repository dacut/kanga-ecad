//! How schematics are drawn.

use {
    kanga_kicad_common::{Angle, Budget, SchCoord, TextEffects},
    kanga_kicad_project::ProjectFile,
    kanga_kicad_scene_shape::{LineOptions, text_style},
    kanga_stroke_font::TextStyle,
};

/// How schematics are drawn. Most of this comes from the project.
#[derive(Clone, Debug, PartialEq)]
pub struct SheetOptions {
    /// How lines and text are drawn where they do not say.
    pub lines: LineOptions,

    /// The gap between text and the wire or pin it belongs to, as a multiple of the text's height.
    pub text_offset_ratio: f64,

    /// The space around the text of global labels, as a multiple of its height.
    pub label_size_ratio: f64,

    /// Half the size of the decorations of pins, such as circles for inverted ones. If zero, it
    /// follows from the size of the pin's text.
    pub pin_symbol_size: SchCoord,

    /// The diameter of junctions that do not give their own, as a multiple of the default width of
    /// wires. If zero, they are not drawn.
    pub junction_ratio: f64,

    /// Whether parts that are not to be fitted are crossed out.
    pub not_fitted_markers: bool,

    /// How references to other sheets are shown next to global labels, if they are.
    pub sheet_references: Option<SheetReferences>,

    /// Whether hidden pins are drawn.
    pub hidden_pins: bool,

    /// Whether hidden fields are drawn.
    pub hidden_fields: bool,
}

/// How references from global labels to the other sheets they are on are shown.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SheetReferences {
    /// Whether the label's own sheet is one of those listed.
    pub own_page: bool,

    /// Whether more than two pages are shortened to the first and the last.
    pub short: bool,

    /// The text before the list.
    pub prefix: String,

    /// The text after the list.
    pub suffix: String,
}

impl Default for SheetReferences {
    fn default() -> Self {
        Self { own_page: true, short: false, prefix: "[".to_owned(), suffix: "]".to_owned() }
    }
}

impl Default for SheetOptions {
    /// KiCad's defaults.
    fn default() -> Self {
        Self {
            lines: LineOptions::default(),
            text_offset_ratio: 0.15,
            label_size_ratio: 0.375,
            pin_symbol_size: SchCoord::from_mils(25),
            junction_ratio: JUNCTION_RATIOS[3],
            not_fitted_markers: true,
            sheet_references: None,
            hidden_pins: false,
            hidden_fields: false,
        }
    }
}

/// The sizes of junctions to choose from.
const JUNCTION_RATIOS: [f64; 6] = [0.0, 1.7, 4.0, 6.0, 9.0, 12.0];

impl SheetOptions {
    /// The settings in a project's file. Like KiCad, this takes the default for any that is
    /// missing or out of range. It also takes that for text that `budget` is not enough for.
    pub fn from_project_file(file: &ProjectFile, budget: &Budget) -> Self {
        let default = Self::default();
        let setting = |name: &str| file.json.pointer(&["schematic", "drawing", name]);
        let number = |name: &str, default: f64, max: f64| {
            let value = setting(name).and_then(|value| value.as_f64());
            value.filter(|value| (0.0..=max).contains(value)).unwrap_or(default)
        };
        let ratio = |name: &str, default: f64| {
            setting(name).and_then(|value| value.as_f64()).unwrap_or(default)
        };
        let flag = |name: &str, default: bool| {
            setting(name).and_then(|value| value.as_bool()).unwrap_or(default)
        };
        let text = |name: &str, default: String| {
            let text = setting(name).and_then(|value| value.as_str());
            let text = text.filter(|text| budget.spend(text.len()).is_ok());
            text.map_or(default, str::to_owned)
        };
        let length = |name: &str, default: SchCoord, min: f64| {
            let value = setting(name).and_then(|value| value.as_f64());
            value.filter(|mils| (min..=1000.0).contains(mils)).map_or(default, mils)
        };

        let references = SheetReferences::default();
        let choice = setting("junction_size_choice").and_then(|value| value.as_i64());
        let junction_ratio = choice
            .and_then(|choice| JUNCTION_RATIOS.get(usize::try_from(choice).ok()?))
            .copied()
            .unwrap_or(default.junction_ratio);

        Self {
            lines: LineOptions {
                width: length("default_line_thickness", default.lines.width, 5.0),
                min_width: default.lines.min_width,
                dash_ratio: ratio("dashed_lines_dash_length_ratio", default.lines.dash_ratio),
                gap_ratio: ratio("dashed_lines_gap_length_ratio", default.lines.gap_ratio),
            },
            text_offset_ratio: number("text_offset_ratio", default.text_offset_ratio, 2.0),
            label_size_ratio: number("label_size_ratio", default.label_size_ratio, 2.0),
            pin_symbol_size: length("pin_symbol_size", default.pin_symbol_size, 0.0),
            junction_ratio,
            not_fitted_markers: flag("show_dnp_markers", true),
            sheet_references: flag("intersheets_ref_show", false).then(|| SheetReferences {
                own_page: flag("intersheets_ref_own_page", references.own_page),
                short: flag("intersheets_ref_short", references.short),
                prefix: text("intersheets_ref_prefix", references.prefix),
                suffix: text("intersheets_ref_suffix", references.suffix),
            }),
            ..default
        }
    }

    /// The style text is drawn in.
    pub(crate) fn text_style(&self, effects: &TextEffects, angle: Angle) -> TextStyle {
        let mut style = text_style(effects, angle, self.lines.width);
        style.stroke_width = style.stroke_width.max(self.lines.min_width.iu());
        style
    }

    /// The diameter of junctions that do not give their own, or `None` if they are not drawn. Wires
    /// have the width `wire_width` by default.
    pub(crate) fn junction_diameter(&self, wire_width: SchCoord) -> Option<i32> {
        let diameter = (f64::from(wire_width.iu()) * self.junction_ratio).round() as i32;
        (diameter > 1).then_some(diameter)
    }
}

fn mils(value: f64) -> SchCoord {
    SchCoord((value * f64::from(SchCoord::from_mils(1).iu())).round() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_settings() {
        let source = r#"{
            "schematic": { "drawing": {
                "default_line_thickness": 10, "junction_size_choice": 9, "text_offset_ratio": 5,
                "intersheets_ref_show": true, "intersheets_ref_prefix": "<",
                "dashed_lines_gap_length_ratio": 4.0, "pin_symbol_size": 0
            } }
        }"#;
        let options = SheetOptions::from_project_file(
            &ProjectFile::parse(source).unwrap(),
            &Budget::unlimited(),
        );
        assert_eq!(options.lines.width, SchCoord::from_mils(10));
        assert_eq!((options.lines.dash_ratio, options.lines.gap_ratio), (12.0, 4.0));
        assert_eq!((options.junction_ratio, options.text_offset_ratio), (6.0, 0.15));
        assert_eq!(options.pin_symbol_size, SchCoord(0));
        let references = options.sheet_references.unwrap();
        assert_eq!((references.prefix.as_str(), references.suffix.as_str()), ("<", "]"));
    }
}
