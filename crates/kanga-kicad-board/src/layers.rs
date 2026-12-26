//! The board's layers: `(layers (0 "F.Cu" signal) ... (25 "Edge.Cuts" user) ...)`.

use {
    kanga_kicad_layer::{Layer, LayerSet},
    kanga_kicad_sexpr::{
        Atom, AtomKind, Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, Value,
        shorten,
    },
};

/// What a board layer is used for (KiCad's `LAYER_T`).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum LayerType {
    /// Copper for signals. `signal`.
    #[default]
    Signal,

    /// Copper for power planes. `power`.
    Power,

    /// Copper for both. `mixed`.
    Mixed,

    /// Copper for jumpers. `jumper`.
    Jumper,

    /// An auxiliary layer. `auxiliary`.
    Auxiliary,

    /// A user layer on the front. `front`.
    Front,

    /// A user layer on the back. `back`.
    Back,

    /// Any other layer. `user`.
    User,
}

impl LayerType {
    /// The keyword for the type.
    pub const fn keyword(self) -> &'static str {
        match self {
            Self::Signal => "signal",
            Self::Power => "power",
            Self::Mixed => "mixed",
            Self::Jumper => "jumper",
            Self::Auxiliary => "auxiliary",
            Self::Front => "front",
            Self::Back => "back",
            Self::User => "user",
        }
    }

    /// Whether the type is one of copper layers: signal, power, mixed, or jumper.
    pub const fn is_copper(self) -> bool {
        matches!(self, Self::Signal | Self::Power | Self::Mixed | Self::Jumper)
    }

    /// The type for `keyword`, as KiCad's `LAYER::ParseType` reads it: anything else is
    /// [`User`](Self::User).
    pub fn from_keyword(keyword: &str) -> Self {
        match keyword {
            "signal" => Self::Signal,
            "power" => Self::Power,
            "mixed" => Self::Mixed,
            "jumper" => Self::Jumper,
            "auxiliary" => Self::Auxiliary,
            "front" => Self::Front,
            "back" => Self::Back,
            _ => Self::User,
        }
    }
}

/// One of the board's layers: `(0 "F.Cu" signal "Top")`.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct BoardLayer {
    /// The layer.
    pub layer: Layer,

    /// What it is used for. KiCad writes the type of copper layers, and of user layers on the
    /// front or back; other layers are `user`.
    pub layer_type: LayerType,

    /// The name the user gave the layer, if any. KiCad writes it only when it differs from the
    /// layer's own name.
    pub user_name: Option<String>,
}

impl BoardLayer {
    /// The layer with `layer_type` and no name of its own.
    pub const fn new(layer: Layer, layer_type: LayerType) -> Self {
        Self { layer, layer_type, user_name: None }
    }

    /// The name shown for the layer: its user name, or its own name.
    pub fn display_name(&self) -> String {
        self.user_name.clone().unwrap_or_else(|| self.layer.name())
    }
}

/// The non-copper layers in the order KiCad writes them (`LSET::TechAndUserUIOrder`), before the
/// user layers.
const TECHNICAL_ORDER: [Layer; 18] = [
    Layer::F_ADHES,
    Layer::B_ADHES,
    Layer::F_PASTE,
    Layer::B_PASTE,
    Layer::F_SILKS,
    Layer::B_SILKS,
    Layer::F_MASK,
    Layer::B_MASK,
    Layer::DWGS_USER,
    Layer::CMTS_USER,
    Layer::ECO1_USER,
    Layer::ECO2_USER,
    Layer::EDGE_CUTS,
    Layer::MARGIN,
    Layer::F_CRTYD,
    Layer::B_CRTYD,
    Layer::F_FAB,
    Layer::B_FAB,
];

/// Where KiCad writes `layer` in the list, or `None` if it does not write it.
fn write_order(layer: Layer) -> Option<usize> {
    if layer == Layer::F_CU {
        Some(0)
    } else if layer.is_inner_copper() {
        Some(usize::from(layer.id()))
    } else if layer == Layer::B_CU {
        Some(1000)
    } else if let Some(index) = TECHNICAL_ORDER.iter().position(|&l| l == layer) {
        Some(2000 + index)
    } else if layer.is_user() {
        Some(3000 + usize::from(layer.id()))
    } else {
        None
    }
}

/// One entry as written: its name, type, and user name.
struct Entry {
    name: String,
    layer_type: LayerType,
    user_name: Option<String>,
    value: Value,
}

/// Reads `(number "name" type ["user name" | hide])` as KiCad's `parseLayer` does. The number is
/// not used, and `hide` is no longer kept.
fn decode_entry(value: &Value, ctx: &Context) -> Result<Entry, DecodeError> {
    let Value::List(list) = value else {
        return Err(DecodeError::expected("a layer", value));
    };
    let mut items = list.items.iter();
    let missing = || DecodeError::expected("`(number \"name\" type)`", value);

    let number = items.next().ok_or_else(missing)?;
    i64::from_sexpr(number, ctx)?;
    let name = String::from_sexpr(items.next().ok_or_else(missing)?, ctx)?;
    let kind = items.next().ok_or_else(missing)?;
    let layer_type = match kind.as_symbol() {
        Some(keyword) => LayerType::from_keyword(keyword),
        None => return Err(DecodeError::expected("a layer type", kind)),
    };

    let user_name = match items.next() {
        None => None,
        Some(Value::Atom(atom)) if atom.kind() == AtomKind::String => Some(atom.text().to_owned()),
        Some(Value::Atom(atom)) if atom.kind() == AtomKind::Symbol && atom.text() == "hide" => None,
        Some(other) => return Err(DecodeError::expected("hide or a user name", other)),
    };

    if let Some(extra) = items.next() {
        return Err(DecodeError::expected("the end of the layer", extra));
    }

    Ok(Entry { name, layer_type, user_name, value: value.clone() })
}

/// Reads `(layers ...)` as KiCad's `parseLayers` does, giving the layers in the order KiCad
/// writes them.
///
/// The copper layers come first, up to the first layer whose type is not a copper type (KiCad
/// stops only at `user`, so that it reads a user layer on the front or back that it writes there
/// as copper, and then rejects the board); the first is front copper, the last back copper, and those between are the inner layers they name (or, if
/// they name none, the inner layers in turn). There must be an even number of them, at least two.
/// The other layers must have their own names.
pub(crate) fn decode_layers(
    mut d: ListDecoder<'_>,
    ctx: &Context,
) -> Result<Vec<BoardLayer>, DecodeError> {
    let mut entries = Vec::new();

    while let Some(value) = d.next_value() {
        entries.push(decode_entry(value, ctx)?);
    }

    let copper_count =
        entries.iter().position(|entry| !entry.layer_type.is_copper()).unwrap_or(entries.len());

    check_copper_count(copper_count, d.value())?;

    let mut layers: Vec<BoardLayer> = Vec::new();

    for (index, entry) in entries.into_iter().enumerate() {
        let layer = if index == 0 {
            Layer::F_CU
        } else if index + 1 == copper_count {
            Layer::B_CU
        } else if index < copper_count {
            Layer::from_name(&entry.name)
                .filter(|&layer| LayerSet::INNER_COPPER.contains(layer))
                .or_else(|| u8::try_from(index).ok().and_then(Layer::inner_copper))
                .ok_or_else(|| DecodeError::invalid("too many copper layers", &entry.value))?
        } else {
            Layer::from_name(&entry.name).ok_or_else(|| {
                DecodeError::invalid(
                    format!("unknown layer `{}`", shorten(&entry.name)),
                    &entry.value,
                )
            })?
        };

        let user_name = entry.user_name.filter(|name| !name.is_empty() && *name != layer.name());

        // KiCad writes the type only of copper layers and of user layers on a side.
        let layer_type = if layer.is_copper()
            || (layer.is_user() && matches!(entry.layer_type, LayerType::Front | LayerType::Back))
        {
            entry.layer_type
        } else {
            LayerType::User
        };

        // A layer given again replaces the first.
        layers.retain(|existing| existing.layer != layer);
        layers.push(BoardLayer { layer, layer_type, user_name });
    }

    layers.retain(|layer| write_order(layer.layer).is_some());
    layers.sort_by_key(|layer| write_order(layer.layer));

    // A copper layer given twice leaves fewer than were counted.
    check_copper_count(layers.iter().filter(|layer| layer.layer.is_copper()).count(), d.value())?;
    Ok(layers)
}

/// Fails unless a board may have `count` copper layers: an even number from 2 to 32.
fn check_copper_count(count: usize, value: &Value) -> Result<(), DecodeError> {
    if count < 2 || !count.is_multiple_of(2) || count > usize::from(Layer::MAX_COPPER) {
        return Err(DecodeError::invalid(
            format!("{count} is not a valid number of copper layers"),
            value,
        ));
    }

    Ok(())
}

/// Builds `(layers ...)` as KiCad's `formatBoardLayers` does, in KiCad's order.
pub(crate) fn encode_layers(layers: &[BoardLayer]) -> Result<List, EncodeError> {
    let mut sorted: Vec<&BoardLayer> =
        layers.iter().filter(|layer| write_order(layer.layer).is_some()).collect();
    sorted.sort_by_key(|layer| write_order(layer.layer));
    let mut list = List::named("layers")?;

    for layer in sorted {
        let printed_type = if layer.layer.is_copper() && !layer.layer_type.is_copper() {
            LayerType::Signal
        } else if layer.layer.is_copper()
            || (layer.layer.is_user()
                && matches!(layer.layer_type, LayerType::Front | LayerType::Back))
        {
            layer.layer_type
        } else {
            LayerType::User
        };

        let mut entry = List::new()
            .with(Atom::number(layer.layer.id().to_string())?)
            .with(Atom::string(layer.layer.name()))
            .with(Atom::symbol(printed_type.keyword())?);

        if let Some(name) = layer.user_name.as_ref().filter(|name| **name != layer.layer.name()) {
            entry.push(Atom::string(name.as_str()));
        }

        list.push(entry);
    }

    Ok(list)
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_common::BOARD_VERSION,
        kanga_kicad_sexpr::{FileFormat, parse},
    };

    const BOARD: Context = Context::for_format(FileFormat::Board, BOARD_VERSION);

    fn decode(src: &str) -> Result<Vec<BoardLayer>, DecodeError> {
        let value = parse(src).unwrap();
        decode_layers(ListDecoder::new(&value, "layers").unwrap(), &BOARD)
    }

    fn encode(layers: &[BoardLayer]) -> String {
        Value::from(encode_layers(layers).unwrap()).to_string()
    }

    #[test]
    fn round_trips() {
        let src = "(layers (0 \"F.Cu\" signal) (4 \"In1.Cu\" power \"GND\") (6 \"In2.Cu\" mixed) \
                   (2 \"B.Cu\" signal) (9 \"F.Adhes\" user \"F.Adhesive\") (25 \"Edge.Cuts\" user) \
                   (39 \"User.1\" front \"Top\"))";
        let layers = decode(src).unwrap();
        assert_eq!(layers.len(), 7);
        assert_eq!(layers[1].user_name.as_deref(), Some("GND"));
        assert_eq!(encode(&layers), src);
    }

    #[test]
    fn normalized() {
        // Copper layers are front and back by position, up to the first `user` layer; the other
        // layers are written in KiCad's order, with their types as KiCad writes them, without
        // user names equal to their own.
        let layers = decode(
            "(layers (31 \"Top\" signal) (0 \"Bottom\" signal) (9 \"F.Adhes\" user hide) (25 \
             \"Edge.Cuts\" front \"Edge.Cuts\") (41 \"User.2\" aux))",
        )
        .unwrap();
        assert_eq!(
            encode(&layers),
            "(layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal) (9 \"F.Adhes\" user) (25 \
             \"Edge.Cuts\" user) (41 \"User.2\" user))"
        );

        // A user layer on a side ends the copper layers, as written without technical layers.
        let src = "(layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal) (39 \"User.1\" front) (41 \
                   \"User.2\" back))";
        let layers = decode(src).unwrap();
        assert_eq!(layers[2].layer_type, LayerType::Front);
        assert_eq!(encode(&layers), src);

        // Inner layers past In30.Cu are taken in turn.
        let layers = decode(
            "(layers (0 \"F.Cu\" signal) (102 \"In50.Cu\" signal) (104 \"In51.Cu\" signal) (2 \
             \"B.Cu\" signal))",
        )
        .unwrap();
        assert_eq!(
            encode(&layers),
            "(layers (0 \"F.Cu\" signal) (4 \"In1.Cu\" signal) (6 \"In2.Cu\" signal) (2 \
             \"B.Cu\" signal))"
        );
    }

    #[test]
    fn errors() {
        for src in [
            "(layers (0 \"F.Cu\" signal))",
            "(layers (0 \"F.Cu\" signal) (4 \"In1.Cu\" signal) (2 \"B.Cu\" signal))",
            // A copper layer given twice leaves three.
            "(layers (0 \"F.Cu\" signal) (4 \"In1.Cu\" signal) (4 \"In1.Cu\" signal) (2 \"B.Cu\" \
             signal))",
            "(layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal) (99 \"Nowhere\" user))",
            "(layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal) (9 \"F.Adhes\" user extra))",
            "(layers (0 \"F.Cu\"))",
            "(layers (\"F.Cu\" 0 signal))",
            "(layers x)",
        ] {
            assert!(decode(src).is_err(), "{src}");
        }
    }
}
