//! KiCad board layers ([`Layer`]) and sets of them ([`LayerSet`]), with the names, wildcards,
//! and hexadecimal masks that board and footprint files use for them.
//!
//! ```
//! use kanga_kicad_layer::{Layer, LayerSet};
//!
//! let silk: Layer = "F.SilkS".parse().unwrap();
//! assert_eq!(silk, Layer::F_SILKS);
//! assert_eq!(Layer::inner_copper(2).unwrap().to_string(), "In2.Cu");
//!
//! let pad = LayerSet::from_names(["*.Cu", "*.Mask"]).unwrap();
//! assert!(pad.contains(Layer::B_CU) && pad.contains(Layer::F_MASK));
//! assert_eq!(pad.names(false, false), ["*.Cu", "*.Mask"]);
//! ```
//!
//! Layers are identified as KiCad 9 and later number them (`PCB_LAYER_ID`): copper layers have
//! even numbers and all other layers odd ones.
//!
//! # Differences from KiCad
//!
//! KiCad reads a layer name it does not know as its `Rescue` layer and warns about it. Here it is
//! an error, so that nothing is moved without the caller knowing.

use {
    kanga_kicad_sexpr::{Atom, Context, DecodeError, EncodeError, FromSexpr, ToSexpr, Value},
    std::{
        error::Error,
        fmt,
        ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, Not, Sub},
        str::FromStr,
    },
};

/// A board layer (KiCad's `PCB_LAYER_ID`).
///
/// Copper layers have even IDs: front copper is 0, back copper 2, and inner layer *n* is `2n + 2`.
/// Every other layer has an odd ID.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Layer(u8);

/// The names of the layers that are neither inner copper nor user-defined, by ID.
const FIXED_NAMES: [(Layer, &str); 21] = [
    (Layer::F_CU, "F.Cu"),
    (Layer::B_CU, "B.Cu"),
    (Layer::F_MASK, "F.Mask"),
    (Layer::B_MASK, "B.Mask"),
    (Layer::F_SILKS, "F.SilkS"),
    (Layer::B_SILKS, "B.SilkS"),
    (Layer::F_ADHES, "F.Adhes"),
    (Layer::B_ADHES, "B.Adhes"),
    (Layer::F_PASTE, "F.Paste"),
    (Layer::B_PASTE, "B.Paste"),
    (Layer::DWGS_USER, "Dwgs.User"),
    (Layer::CMTS_USER, "Cmts.User"),
    (Layer::ECO1_USER, "Eco1.User"),
    (Layer::ECO2_USER, "Eco2.User"),
    (Layer::EDGE_CUTS, "Edge.Cuts"),
    (Layer::MARGIN, "Margin"),
    (Layer::B_CRTYD, "B.CrtYd"),
    (Layer::F_CRTYD, "F.CrtYd"),
    (Layer::B_FAB, "B.Fab"),
    (Layer::F_FAB, "F.Fab"),
    (Layer::RESCUE, "Rescue"),
];

impl Layer {
    /// The number of layer IDs (`PCB_LAYER_ID_COUNT`).
    pub const COUNT: usize = 128;

    /// The number of copper layers a board can have (`MAX_CU_LAYERS`).
    pub const MAX_COPPER: u8 = 32;

    /// The number of user-defined layers (`MAX_USER_DEFINED_LAYERS`).
    pub const MAX_USER: u8 = 45;

    /// Front copper, `F.Cu`.
    pub const F_CU: Self = Self(0);
    /// Back copper, `B.Cu`.
    pub const B_CU: Self = Self(2);
    /// Front solder mask, `F.Mask`.
    pub const F_MASK: Self = Self(1);
    /// Back solder mask, `B.Mask`.
    pub const B_MASK: Self = Self(3);
    /// Front silkscreen, `F.SilkS`.
    pub const F_SILKS: Self = Self(5);
    /// Back silkscreen, `B.SilkS`.
    pub const B_SILKS: Self = Self(7);
    /// Front adhesive, `F.Adhes`.
    pub const F_ADHES: Self = Self(9);
    /// Back adhesive, `B.Adhes`.
    pub const B_ADHES: Self = Self(11);
    /// Front solder paste, `F.Paste`.
    pub const F_PASTE: Self = Self(13);
    /// Back solder paste, `B.Paste`.
    pub const B_PASTE: Self = Self(15);
    /// User drawings, `Dwgs.User`.
    pub const DWGS_USER: Self = Self(17);
    /// User comments, `Cmts.User`.
    pub const CMTS_USER: Self = Self(19);
    /// User ECO 1, `Eco1.User`.
    pub const ECO1_USER: Self = Self(21);
    /// User ECO 2, `Eco2.User`.
    pub const ECO2_USER: Self = Self(23);
    /// The board outline, `Edge.Cuts`.
    pub const EDGE_CUTS: Self = Self(25);
    /// The board margin, `Margin`.
    pub const MARGIN: Self = Self(27);
    /// Back courtyard, `B.CrtYd`.
    pub const B_CRTYD: Self = Self(29);
    /// Front courtyard, `F.CrtYd`.
    pub const F_CRTYD: Self = Self(31);
    /// Back fabrication, `B.Fab`.
    pub const B_FAB: Self = Self(33);
    /// Front fabrication, `F.Fab`.
    pub const F_FAB: Self = Self(35);
    /// The layer KiCad moves items to when their layer is unknown, `Rescue`.
    pub const RESCUE: Self = Self(37);

    /// The layer with KiCad ID `id`, if there is one.
    pub const fn from_id(id: u8) -> Option<Self> {
        if (id as usize) < Self::COUNT { Some(Self(id)) } else { None }
    }

    /// The layer's KiCad ID.
    pub const fn id(self) -> u8 {
        self.0
    }

    /// Inner copper layer `n` (`In{n}.Cu`), for `n` from 1 to 30.
    pub const fn inner_copper(n: u8) -> Option<Self> {
        if n >= 1 && n <= Self::MAX_COPPER - 2 { Some(Self(2 * n + 2)) } else { None }
    }

    /// User-defined layer `n` (`User.{n}`), for `n` from 1 to 45.
    pub const fn user(n: u8) -> Option<Self> {
        if n >= 1 && n <= Self::MAX_USER { Some(Self(Self::RESCUE.0 + 2 * n)) } else { None }
    }

    /// Whether this is a copper layer.
    #[allow(clippy::manual_is_multiple_of)]
    pub const fn is_copper(self) -> bool {
        self.0 % 2 == 0
    }

    /// Whether this is an inner copper layer.
    pub const fn is_inner_copper(self) -> bool {
        self.is_copper() && self.0 != Self::F_CU.0 && self.0 != Self::B_CU.0
    }

    /// Whether this is a user-defined layer (`User.{n}`).
    pub const fn is_user(self) -> bool {
        !self.is_copper() && self.0 > Self::RESCUE.0
    }

    /// The layer's canonical name, as files write it: `F.Cu`, `In1.Cu`, `F.SilkS`, `User.1`.
    pub fn name(self) -> String {
        self.to_string()
    }

    /// The layer with canonical name `name`.
    pub fn from_name(name: &str) -> Option<Self> {
        if let Some((layer, _)) = FIXED_NAMES.iter().find(|(_, fixed)| *fixed == name) {
            return Some(*layer);
        }

        let number = |digits: &str| -> Option<u8> {
            // Only plain decimal digits, as KiCad writes them (no sign or leading zeros).
            let plain = !digits.is_empty()
                && digits.bytes().all(|b| b.is_ascii_digit())
                && !(digits.len() > 1 && digits.starts_with('0'));
            if plain { digits.parse().ok() } else { None }
        };

        // Every ID has a name, including the copper IDs past `In30.Cu` that no board uses; KiCad
        // reads all of them.
        let id = if let Some(n) = name.strip_prefix("In").and_then(|r| r.strip_suffix(".Cu")) {
            number(n).filter(|&n| n >= 1)?.checked_mul(2)?.checked_add(Self::B_CU.0)?
        } else {
            let n = number(name.strip_prefix("User.")?).filter(|&n| n >= 1)?;
            n.checked_mul(2)?.checked_add(Self::RESCUE.0)?
        };

        Self::from_id(id)
    }
}

/// The canonical name (KiCad's `LSET::Name`).
impl fmt::Display for Layer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some((_, name)) = FIXED_NAMES.iter().find(|(layer, _)| layer == self) {
            f.write_str(name)
        } else if self.is_copper() {
            write!(f, "In{}.Cu", (self.0 - Self::B_CU.0) / 2)
        } else {
            write!(f, "User.{}", (self.0 - Self::RESCUE.0) / 2)
        }
    }
}

/// Parses a canonical layer name.
impl FromStr for Layer {
    type Err = UnknownLayer;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::from_name(s).ok_or_else(|| UnknownLayer(s.to_owned()))
    }
}

/// Reads a layer name, as KiCad's `lookUpLayer` does, from any atom. Unknown names are errors.
impl FromSexpr for Layer {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let name = String::from_sexpr(value, ctx)?;
        name.parse().map_err(|e: UnknownLayer| DecodeError::invalid(e.to_string(), value))
    }
}

/// Writes the canonical name, quoted.
impl ToSexpr for Layer {
    fn to_sexpr(&self, _ctx: &Context) -> Result<Value, EncodeError> {
        Ok(Atom::string(self.name()).into())
    }
}

/// A layer name that is not one of KiCad's canonical names (or, for sets, wildcards).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnknownLayer(String);

impl UnknownLayer {
    /// The name.
    pub fn name(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for UnknownLayer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown layer {:?}", self.0)
    }
}

impl Error for UnknownLayer {}

/// A set of layers (KiCad's `LSET`).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct LayerSet(u128);

/// The wildcards KiCad reads in `(layers ...)` and writes for complete pairs, in the order it
/// writes them (after the copper wildcard).
const PAIR_WILDCARDS: [(&str, LayerSet); 6] = [
    ("*.Adhes", LayerSet::of(&[Layer::B_ADHES, Layer::F_ADHES])),
    ("*.Paste", LayerSet::of(&[Layer::B_PASTE, Layer::F_PASTE])),
    ("*.SilkS", LayerSet::of(&[Layer::B_SILKS, Layer::F_SILKS])),
    ("*.Mask", LayerSet::of(&[Layer::B_MASK, Layer::F_MASK])),
    ("*.CrtYd", LayerSet::of(&[Layer::B_CRTYD, Layer::F_CRTYD])),
    ("*.Fab", LayerSet::of(&[Layer::B_FAB, Layer::F_FAB])),
];

impl LayerSet {
    /// No layers.
    pub const EMPTY: Self = Self(0);

    /// Every copper layer a board can have (`LSET::AllCuMask`), written `*.Cu`.
    pub const ALL_COPPER: Self = Self::copper(Layer::MAX_COPPER);

    /// The inner copper layers (`LSET::InternalCuMask`), written `*In.Cu`.
    pub const INNER_COPPER: Self =
        Self(Self::ALL_COPPER.0 & !(1 << Layer::F_CU.0) & !(1 << Layer::B_CU.0));

    /// Front and back copper, written `F&B.Cu`.
    pub const FRONT_AND_BACK_COPPER: Self = Self::of(&[Layer::F_CU, Layer::B_CU]);

    /// The set of `layers`.
    pub const fn of(layers: &[Layer]) -> Self {
        let mut bits = 0;
        let mut i = 0;

        while i < layers.len() {
            bits |= 1 << layers[i].0;
            i += 1;
        }

        Self(bits)
    }

    /// The copper layers of a board with `count` of them (`LSET::AllCuMask(count)`): front and
    /// back copper, and `count - 2` inner layers. A count below 2 gives front copper alone (and
    /// zero, none); counts above 32 are treated as 32.
    pub const fn copper(count: u8) -> Self {
        let count = if count > Layer::MAX_COPPER { Layer::MAX_COPPER } else { count };

        match count {
            0 => Self::EMPTY,
            1 => Self::of(&[Layer::F_CU]),
            _ => {
                let mut bits = (1 << Layer::F_CU.0) | (1 << Layer::B_CU.0);
                let mut n = 1;

                while n <= count - 2 {
                    bits |= 1 << (2 * n + 2);
                    n += 1;
                }

                Self(bits)
            }
        }
    }

    /// The set with the bits of a 128-bit mask, bit *n* being layer ID *n*.
    pub const fn from_bits(bits: u128) -> Self {
        Self(bits)
    }

    /// The set as a 128-bit mask, bit *n* being layer ID *n*.
    pub const fn bits(self) -> u128 {
        self.0
    }

    /// Whether the set has no layers.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The number of layers in the set.
    pub const fn len(self) -> usize {
        self.0.count_ones() as usize
    }

    /// Whether `layer` is in the set.
    pub const fn contains(self, layer: Layer) -> bool {
        self.0 & (1 << layer.0) != 0
    }

    /// Adds `layer`.
    pub fn insert(&mut self, layer: Layer) {
        self.0 |= 1 << layer.0;
    }

    /// Removes `layer`.
    pub fn remove(&mut self, layer: Layer) {
        self.0 &= !(1 << layer.0);
    }

    /// The layers, in ID order (KiCad's `LSET::Seq`).
    pub fn iter(self) -> impl Iterator<Item = Layer> {
        (0..Layer::COUNT as u8).map(Layer).filter(move |layer| self.contains(*layer))
    }

    /// The layers a name in `(layers ...)` stands for (KiCad's `m_layerMasks`): a canonical layer
    /// name; a wildcard (`*.Cu`, `*In.Cu`, `F&B.Cu`, `*.Adhes`, `*.Paste`, `*.Mask`, `*.SilkS`,
    /// `*.Fab`, `*.CrtYd`); or a legacy inner-layer name (`Inner1.Cu` to `Inner14.Cu`, which
    /// KiCad's earliest files numbered from the back).
    pub fn from_name(name: &str) -> Option<Self> {
        if let Some(layer) = Layer::from_name(name) {
            return Some(Self::of(&[layer]));
        }

        match name {
            "*.Cu" => return Some(Self::ALL_COPPER),
            "*In.Cu" => return Some(Self::INNER_COPPER),
            "F&B.Cu" => return Some(Self::FRONT_AND_BACK_COPPER),
            _ => {}
        }

        if let Some((_, set)) = PAIR_WILDCARDS.iter().find(|(wildcard, _)| *wildcard == name) {
            return Some(*set);
        }

        // `In15_Cu - 2 * i`, so `Inner1.Cu` is `In14.Cu`.
        (1..=14u8)
            .find(|i| name == format!("Inner{i}.Cu"))
            .and_then(|i| Layer::inner_copper(15 - i))
            .map(|layer| Self::of(&[layer]))
    }

    /// The union of the sets that `names` stand for (see [`from_name`](Self::from_name)).
    pub fn from_names<'a>(names: impl IntoIterator<Item = &'a str>) -> Result<Self, UnknownLayer> {
        names.into_iter().try_fold(Self::EMPTY, |set, name| {
            Self::from_name(name).map(|named| set | named).ok_or_else(|| UnknownLayer(name.into()))
        })
    }

    /// Reads the positional values of `(layers ...)`, as KiCad's `parseBoardItemLayersAsMask`
    /// does.
    pub fn decode_names<'a>(
        values: impl IntoIterator<Item = &'a Value>,
        ctx: &Context,
    ) -> Result<Self, DecodeError> {
        values.into_iter().try_fold(Self::EMPTY, |set, value| {
            let name = String::from_sexpr(value, ctx)?;
            let named = Self::from_name(&name)
                .ok_or_else(|| DecodeError::invalid(UnknownLayer(name).to_string(), value))?;
            Ok(set | named)
        })
    }

    /// The names KiCad's `formatLayers` writes for the set, as for a footprint library (whose
    /// boards can have any number of copper layers).
    ///
    /// Unless `enumerate`, complete groups are written as wildcards: all 32 copper layers as
    /// `*.Cu`, front and back copper alone as `F&B.Cu` for a zone (`zone`) and `*.Cu` otherwise
    /// (which reads back as all copper layers, as in KiCad), then `*.Adhes`, `*.Paste`,
    /// `*.SilkS`, `*.Mask`, `*.CrtYd`, and `*.Fab`. The remaining layers follow in ID order.
    pub fn names(self, enumerate: bool, zone: bool) -> Vec<String> {
        self.names_for_board(Layer::MAX_COPPER, enumerate, zone)
    }

    /// Like [`names`](Self::names), for a board with `copper_layers` copper layers: the copper
    /// wildcard is written when the set has all of the board's copper layers.
    pub fn names_for_board(self, copper_layers: u8, enumerate: bool, zone: bool) -> Vec<String> {
        let mut rest = self;
        let mut names = Vec::new();

        if !enumerate {
            let board = Self::copper(copper_layers);
            let copper = self & board;

            // With no copper layers, every set would match the board's (empty) copper.
            if !board.is_empty() && copper == board {
                names.push("*.Cu".to_owned());
                rest = rest - Self::ALL_COPPER;
            } else if copper == Self::FRONT_AND_BACK_COPPER {
                names.push(if zone { "F&B.Cu" } else { "*.Cu" }.to_owned());
                rest = rest - Self::FRONT_AND_BACK_COPPER;
            }

            for (wildcard, pair) in PAIR_WILDCARDS {
                if rest & pair == pair {
                    names.push(wildcard.to_owned());
                    rest = rest - pair;
                }
            }
        }

        names.extend(rest.iter().map(Layer::name));
        names
    }

    /// The set as KiCad's `LSET::FmtHex` writes it: 32 lowercase hexadecimal digits, most
    /// significant first, with `_` between groups of eight.
    pub fn to_hex(self) -> String {
        let digits = format!("{:032x}", self.0);
        let groups: Vec<&str> =
            digits.as_bytes().chunks(8).filter_map(|c| str::from_utf8(c).ok()).collect();
        groups.join("_")
    }

    /// Reads a set as KiCad's `LSET::ParseHex` does: hexadecimal digits (in either case) from the
    /// end of `text`, skipping `_`, until the first other character or 128 bits. `None` if `text`
    /// does not end with a digit or `_`.
    ///
    /// A `0x` prefix, as files write, is read as the end of the digits.
    pub fn from_hex(text: &str) -> Option<Self> {
        let mut bits = 0u128;
        let mut nibbles = 0;
        let mut read_any = false;

        for byte in text.bytes().rev() {
            if byte == b'_' {
                read_any = true;
                continue;
            }

            let Some(value) = char::from(byte).to_digit(16) else { break };
            read_any = true;
            bits |= u128::from(value) << (4 * nibbles);
            nibbles += 1;

            if nibbles == 32 {
                break;
            }
        }

        read_any.then_some(Self(bits))
    }
}

impl FromIterator<Layer> for LayerSet {
    fn from_iter<I: IntoIterator<Item = Layer>>(iter: I) -> Self {
        let mut set = Self::EMPTY;
        iter.into_iter().for_each(|layer| set.insert(layer));
        set
    }
}

impl BitOr for LayerSet {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for LayerSet {
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for LayerSet {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
}

impl BitAndAssign for LayerSet {
    fn bitand_assign(&mut self, rhs: Self) {
        self.0 &= rhs.0;
    }
}

/// The layers in `self` but not `rhs`.
impl Sub for LayerSet {
    type Output = Self;

    fn sub(self, rhs: Self) -> Self {
        Self(self.0 & !rhs.0)
    }
}

/// Every layer not in the set.
impl Not for LayerSet {
    type Output = Self;

    fn not(self) -> Self {
        Self(!self.0)
    }
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_sexpr::parse};

    const CTX: Context = Context::new(0);

    #[test]
    fn names_round_trip() {
        for id in 0..Layer::COUNT as u8 {
            let layer = Layer::from_id(id).unwrap();
            assert_eq!(Layer::from_name(&layer.name()), Some(layer), "{layer}");
        }

        assert_eq!(Layer::from_id(128), None);
        assert_eq!(Layer::F_CU.name(), "F.Cu");
        assert_eq!(Layer::from_id(4).unwrap().name(), "In1.Cu");
        assert_eq!(Layer::from_id(62).unwrap().name(), "In30.Cu");
        assert_eq!(Layer::from_id(39).unwrap().name(), "User.1");
        assert_eq!(Layer::from_id(127).unwrap().name(), "User.45");
        assert_eq!(Layer::from_id(64).unwrap().name(), "In31.Cu");
        assert_eq!(Layer::from_id(126).unwrap().name(), "In62.Cu");
    }

    #[test]
    fn kinds() {
        assert!(Layer::F_CU.is_copper() && !Layer::F_CU.is_inner_copper());
        assert!(Layer::inner_copper(1).unwrap().is_inner_copper());
        assert!(Layer::user(1).unwrap().is_user() && !Layer::RESCUE.is_user());
        assert!(!Layer::F_MASK.is_copper());
        assert_eq!(Layer::inner_copper(0), None);
        assert_eq!(Layer::inner_copper(31), None);
        assert_eq!(Layer::user(46), None);
    }

    #[test]
    fn unknown_names() {
        for name in [
            "",
            "f.cu",
            "In0.Cu",
            "In63.Cu",
            "In01.Cu",
            "In+1.Cu",
            "User.0",
            "User.46",
            "Inner1.Cu",
        ] {
            assert_eq!(Layer::from_name(name), None, "{name}");
        }

        let error = Layer::from_sexpr(&parse("\"Top\"").unwrap(), &CTX).unwrap_err();
        assert!(error.to_string().contains("unknown layer \"Top\""), "{error}");
    }

    #[test]
    fn sexpr() {
        let layer = Layer::from_sexpr(&parse("F.SilkS").unwrap(), &CTX).unwrap();
        assert_eq!(layer, Layer::F_SILKS);
        assert_eq!(layer.to_sexpr(&CTX).unwrap().to_string(), "\"F.SilkS\"");
    }

    #[test]
    fn wildcards() {
        assert_eq!(LayerSet::ALL_COPPER.len(), 32);
        assert_eq!(LayerSet::INNER_COPPER.len(), 30);
        assert_eq!(LayerSet::from_name("*.Cu"), Some(LayerSet::ALL_COPPER));
        assert_eq!(LayerSet::from_name("*In.Cu"), Some(LayerSet::INNER_COPPER));
        assert_eq!(LayerSet::from_name("*.Fab"), Some(LayerSet::of(&[Layer::F_FAB, Layer::B_FAB])));
        assert_eq!(
            LayerSet::from_name("Inner1.Cu"),
            Some(LayerSet::of(&[Layer::inner_copper(14).unwrap()]))
        );
        assert_eq!(
            LayerSet::from_name("Inner14.Cu"),
            Some(LayerSet::of(&[Layer::inner_copper(1).unwrap()]))
        );
        assert_eq!(LayerSet::from_name("Inner15.Cu"), None);
        assert_eq!(LayerSet::from_name("Inner+1.Cu"), None);
        assert_eq!(LayerSet::from_name("Inner01.Cu"), None);
        assert_eq!(LayerSet::from_names(["F.Cu", "*.Bogus"]), Err(UnknownLayer("*.Bogus".into())));
    }

    #[test]
    fn writing() {
        let names = |set: LayerSet| set.names(false, false);
        let smd = LayerSet::of(&[Layer::F_CU, Layer::F_PASTE, Layer::F_MASK]);
        assert_eq!(names(smd), ["F.Cu", "F.Mask", "F.Paste"]);

        let tht = LayerSet::from_names(["*.Cu", "*.Mask", "F.SilkS"]).unwrap();
        assert_eq!(names(tht), ["*.Cu", "*.Mask", "F.SilkS"]);
        assert_eq!(tht.names(true, false).len(), 35);

        // Front and back copper is `*.Cu` except for zones, as in KiCad.
        let both = LayerSet::FRONT_AND_BACK_COPPER;
        assert_eq!(names(both), ["*.Cu"]);
        assert_eq!(both.names(false, true), ["F&B.Cu"]);

        // On a board, the copper wildcard depends on its copper layers.
        let four = LayerSet::copper(4);
        assert_eq!(four.len(), 4);
        assert_eq!(four.names_for_board(4, false, true), ["*.Cu"]);
        assert_eq!(names(four), ["F.Cu", "B.Cu", "In1.Cu", "In2.Cu"]);
        assert_eq!(both.names_for_board(2, false, true), ["*.Cu"]);
        assert_eq!(both.names_for_board(4, false, true), ["F&B.Cu"]);

        // A board without copper layers gets no copper wildcard.
        assert!(LayerSet::EMPTY.names_for_board(0, false, false).is_empty());
        let silk = LayerSet::of(&[Layer::F_SILKS]);
        assert_eq!(silk.names_for_board(0, false, true), ["F.SilkS"]);
        assert_eq!(both.names_for_board(0, false, false), ["F.Cu", "B.Cu"]);

        let decoded = LayerSet::decode_names(
            parse("(layers \"*.Cu\" F.Mask)").unwrap().as_list().unwrap().args(),
            &CTX,
        )
        .unwrap();
        assert_eq!(decoded, LayerSet::ALL_COPPER | LayerSet::of(&[Layer::F_MASK]));
    }

    #[test]
    fn copper_counts() {
        assert_eq!(LayerSet::copper(0), LayerSet::EMPTY);
        assert_eq!(LayerSet::copper(1), LayerSet::of(&[Layer::F_CU]));
        assert_eq!(LayerSet::copper(2), LayerSet::FRONT_AND_BACK_COPPER);
        assert_eq!(LayerSet::copper(32), LayerSet::ALL_COPPER);
        assert_eq!(LayerSet::copper(200), LayerSet::ALL_COPPER);
    }

    #[test]
    fn hex() {
        let set = LayerSet::of(&[Layer::F_CU, Layer::F_MASK, Layer::user(45).unwrap()]);
        let hex = set.to_hex();
        assert_eq!(hex, "80000000_00000000_00000000_00000003");
        assert_eq!(LayerSet::from_hex(&hex), Some(set));
        assert_eq!(LayerSet::from_hex(&hex.to_uppercase()), Some(set));
        assert_eq!(LayerSet::from_hex("0x1f"), Some(LayerSet::from_bits(0x1f)));
        assert_eq!(LayerSet::from_hex("zz"), None);
        assert_eq!(LayerSet::from_hex(""), None);

        // Digits beyond 128 bits are not read.
        let long = format!("f{}", "0".repeat(32));
        assert_eq!(LayerSet::from_hex(&long), Some(LayerSet::EMPTY));
    }
}
