//! Net classes.

use {
    kanga_kicad_common::{Color, LineStyle, PcbCoord, SchCoord},
    kanga_kicad_json::Json,
};

/// The name of the class of nets that are in no other.
pub const DEFAULT_CLASS: &str = "Default";

/// The width of wires where no class sets one.
const WIRE_WIDTH: SchCoord = SchCoord::from_mils(6);

/// The width of buses where no class sets one.
const BUS_WIDTH: SchCoord = SchCoord::from_mils(12);

/// What a net class sets. The rest comes from other classes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClassSettings {
    /// The least distance to other nets.
    pub clearance: Option<PcbCoord>,

    /// The width of tracks.
    pub track_width: Option<PcbCoord>,

    /// The diameter of vias.
    pub via_diameter: Option<PcbCoord>,

    /// The diameter of the holes of vias.
    pub via_drill: Option<PcbCoord>,

    /// The diameter of microvias.
    pub microvia_diameter: Option<PcbCoord>,

    /// The diameter of the holes of microvias.
    pub microvia_drill: Option<PcbCoord>,

    /// The width of the tracks of differential pairs.
    pub diff_pair_width: Option<PcbCoord>,

    /// The gap between the tracks of differential pairs.
    pub diff_pair_gap: Option<PcbCoord>,

    /// The gap between the vias of differential pairs.
    pub diff_pair_via_gap: Option<PcbCoord>,

    /// The width of wires.
    pub wire_width: Option<SchCoord>,

    /// The width of buses.
    pub bus_width: Option<SchCoord>,

    /// The style of wires and buses.
    pub line_style: Option<LineStyle>,

    /// The color on boards.
    pub pcb_color: Option<Color>,

    /// The color in schematics.
    pub schematic_color: Option<Color>,

    /// The name of the tuning profile.
    pub tuning_profile: Option<String>,
}

impl ClassSettings {
    /// KiCad's settings for the default class, unless a project has others.
    pub(crate) fn built_in() -> Self {
        let mm = |mm| Some(PcbCoord::from_mm(mm));
        Self {
            clearance: mm(0.2),
            track_width: mm(0.2),
            via_diameter: mm(0.6),
            via_drill: mm(0.3),
            microvia_diameter: mm(0.3),
            microvia_drill: mm(0.1),
            diff_pair_width: mm(0.2),
            diff_pair_gap: mm(0.25),
            diff_pair_via_gap: mm(0.25),
            wire_width: Some(WIRE_WIDTH),
            bus_width: Some(BUS_WIDTH),
            line_style: Some(LineStyle::Solid),
            pcb_color: None,
            schematic_color: None,
            tuning_profile: None,
        }
    }

    /// Reads what the entry of a class in a project file sets.
    pub(crate) fn read(entry: &Json) -> Self {
        let number = |name: &str| entry.get(name).and_then(Json::as_f64);
        let mm = |name: &str| number(name).map(|mm| PcbCoord(units(mm, PcbCoord::IU_PER_MM)));
        let mils = |name: &str| {
            number(name).map(|mils| SchCoord(units(mils, SchCoord::IU_PER_MIL.into())))
        };
        let text = |name: &str| entry.get(name).and_then(Json::as_str);
        let color = |name: &str| text(name).and_then(parse_color).filter(|c| !c.is_unspecified());

        Self {
            clearance: mm("clearance"),
            track_width: mm("track_width"),
            via_diameter: mm("via_diameter"),
            via_drill: mm("via_drill"),
            microvia_diameter: mm("microvia_diameter"),
            microvia_drill: mm("microvia_drill"),
            diff_pair_width: mm("diff_pair_width"),
            diff_pair_gap: mm("diff_pair_gap"),
            diff_pair_via_gap: mm("diff_pair_via_gap"),
            wire_width: mils("wire_width"),
            bus_width: mils("bus_width"),
            line_style: number("line_style").map(|style| match style as i64 {
                1 => LineStyle::Dash,
                2 => LineStyle::Dot,
                3 => LineStyle::DashDot,
                4 => LineStyle::DashDotDot,
                _ => LineStyle::Solid,
            }),
            pcb_color: color("pcb_color"),
            schematic_color: color("schematic_color"),
            tuning_profile: text("tuning_profile")
                .filter(|name| !name.is_empty())
                .map(str::to_owned),
        }
    }

    /// Takes what this does not set from `other`.
    pub(crate) fn fill(&mut self, other: &Self) {
        self.fill_shared(other);
        fill(&mut self.diff_pair_via_gap, &other.diff_pair_via_gap);
        fill(&mut self.line_style, &other.line_style);
        fill(&mut self.pcb_color, &other.pcb_color);
        fill(&mut self.schematic_color, &other.schematic_color);
    }

    /// Takes what this does not set from `other`, but only what classes take from the default one.
    /// Gives whether there was any.
    pub(crate) fn fill_shared(&mut self, other: &Self) -> bool {
        [
            fill(&mut self.clearance, &other.clearance),
            fill(&mut self.track_width, &other.track_width),
            fill(&mut self.via_diameter, &other.via_diameter),
            fill(&mut self.via_drill, &other.via_drill),
            fill(&mut self.microvia_diameter, &other.microvia_diameter),
            fill(&mut self.microvia_drill, &other.microvia_drill),
            fill(&mut self.diff_pair_width, &other.diff_pair_width),
            fill(&mut self.diff_pair_gap, &other.diff_pair_gap),
            fill(&mut self.wire_width, &other.wire_width),
            fill(&mut self.bus_width, &other.bus_width),
            fill(&mut self.tuning_profile, &other.tuning_profile),
        ]
        .contains(&true)
    }
}

/// Sets `value` to `other` if only that is set. Gives whether it did.
fn fill<T: Clone>(value: &mut Option<T>, other: &Option<T>) -> bool {
    let is_missing = value.is_none() && other.is_some();
    if is_missing {
        value.clone_from(other);
    }
    is_missing
}

fn units(value: f64, per_unit: f64) -> i32 {
    (value * per_unit).round() as i32
}

/// Reads a color like `rgb(255, 0, 0)`, `rgba(255, 0, 0, 0.5)`, or `#FF0000`.
fn parse_color(text: &str) -> Option<Color> {
    let text = text.trim();
    if let Some(digits) = text.strip_prefix('#') {
        if !digits.bytes().all(|digit| digit.is_ascii_hexdigit()) {
            return None;
        }
        let value = u32::from_str_radix(digits, 16).ok()?;
        let [first, second, third, last] = value.to_be_bytes();
        return match digits.len() {
            6 => Some(Color::rgba(second, third, last, 1.0)),
            8 => Some(Color::rgba(first, second, third, f64::from(last) / 255.0)),
            _ => None,
        };
    }

    let (name, rest) = text.split_once('(')?;
    let mut parts = rest.strip_suffix(')')?.split(',').map(str::trim);
    let mut channel = || parts.next()?.parse::<f64>().ok().map(|v| v.clamp(0.0, 255.0) as u8);
    let (r, g, b) = (channel()?, channel()?, channel()?);
    let a = match name {
        "rgba" => parts.next()?.parse::<f64>().ok()?.clamp(0.0, 1.0),
        "rgb" => 1.0,
        _ => return None,
    };
    Some(Color { r, g, b, a })
}

/// A class listed in a project.
#[derive(Clone, Debug, PartialEq)]
pub struct NetClass {
    /// The name.
    pub name: String,

    /// Where the class comes among those of a net: the settings of the one with the lowest number
    /// are used first.
    pub priority: i32,

    /// What it sets.
    pub settings: ClassSettings,
}

/// The classes of a net as one, with the settings to use for it.
#[derive(Clone, Debug, PartialEq)]
pub struct EffectiveClass {
    /// The name KiCad gives it: those of the [classes](Self::classes), separated by commas.
    pub name: String,

    /// The names of the classes that the net is in, by priority. The last one is the default class
    /// if any settings come from it.
    pub classes: Vec<String>,

    /// The settings.
    pub settings: ClassSettings,
}

impl EffectiveClass {
    pub(crate) fn new(classes: Vec<String>, settings: ClassSettings) -> Self {
        Self { name: classes.join(","), classes, settings }
    }

    /// Whether this is the default class alone.
    pub fn is_default(&self) -> bool {
        self.name == DEFAULT_CLASS
    }

    /// The width of wires.
    pub fn wire_width(&self) -> SchCoord {
        self.settings.wire_width.unwrap_or(WIRE_WIDTH)
    }

    /// The width of buses.
    pub fn bus_width(&self) -> SchCoord {
        self.settings.bus_width.unwrap_or(BUS_WIDTH)
    }

    /// The style of wires and buses.
    pub fn line_style(&self) -> LineStyle {
        self.settings.line_style.unwrap_or(LineStyle::Solid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        let red = |a| Some(Color::rgba(255, 0, 1, a));
        assert_eq!(parse_color("rgb(255, 0, 1)"), red(1.0));
        assert_eq!(parse_color(" rgba(255,0,1,0.5) "), red(0.5));
        assert_eq!(parse_color("#FF0001"), red(1.0));
        assert_eq!(parse_color("#ff000100"), red(0.0));
        for text in ["", "red", "#FF", "#+F0001", "rgb(1, 2)", "hsl(1, 2, 3)"] {
            assert_eq!(parse_color(text), None, "{text}");
        }
    }
}
