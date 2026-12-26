//! The board's physical stackup: `(stackup (layer "F.SilkS" (type "Top Silk Screen")) ...)`.

use {
    crate::util::as_written,
    kanga_kicad_common::PcbCoord,
    kanga_kicad_layer::Layer,
    kanga_kicad_sexpr::{
        Atom, Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr, Value,
        pair, shorten,
    },
    std::collections::HashSet,
};

/// KiCad's value for a parameter that is not set (`NotSpecifiedPrm`).
const NOT_SPECIFIED: &str = "Not specified";

/// KiCad keeps at most this many stackup layers (`MAX_STACKUP_ITEMS`).
const MAX_LAYERS: usize = 128;

/// Whether a text parameter is set, as KiCad's `IsPrmSpecified` decides.
fn is_specified(value: &str) -> bool {
    !value.is_empty() && !value.eq_ignore_ascii_case(NOT_SPECIFIED)
}

/// What a stackup layer is.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum StackupLayerKind {
    /// A copper layer.
    Copper,

    /// Insulation between copper layers, named `dielectric n`.
    Dielectric,

    /// A solder mask.
    SolderMask,

    /// Solder paste.
    SolderPaste,

    /// Silkscreen.
    Silkscreen,
}

impl StackupLayerKind {
    /// The kind of the stackup layer for board layer `layer` (`None` for a dielectric), or
    /// `None` if a stackup cannot have it.
    fn of(layer: Option<Layer>) -> Option<Self> {
        Some(match layer {
            None => Self::Dielectric,
            Some(Layer::F_SILKS | Layer::B_SILKS) => Self::Silkscreen,
            Some(Layer::F_MASK | Layer::B_MASK) => Self::SolderMask,
            Some(Layer::F_PASTE | Layer::B_PASTE) => Self::SolderPaste,
            Some(layer) if layer.is_copper() => Self::Copper,
            Some(_) => return None,
        })
    }

    fn has_color(self) -> bool {
        matches!(self, Self::Dielectric | Self::SolderMask | Self::Silkscreen)
    }

    fn has_material(self) -> bool {
        self.has_color()
    }

    fn has_thickness(self) -> bool {
        matches!(self, Self::Copper | Self::Dielectric | Self::SolderMask)
    }

    fn has_dielectric_values(self) -> bool {
        matches!(self, Self::Dielectric | Self::SolderMask)
    }
}

/// How a dielectric's permittivity changes with frequency.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum DielectricModel {
    /// Constant. `constant`.
    #[default]
    Constant,

    /// The Djordjevic–Sarkar model. `djordjevic_sarkar`.
    DjordjevicSarkar,
}

/// The properties of one part of a stackup layer; a dielectric may be made of several.
#[derive(Clone, Debug, PartialEq)]
pub struct StackupSublayer {
    /// The color, for dielectrics, solder masks, and silkscreen. `(color "...")`.
    pub color: Option<String>,

    /// The thickness, for copper, dielectrics, and solder masks. `(thickness t)`.
    pub thickness: PcbCoord,

    /// Whether a dielectric's thickness is fixed (for impedance control). `(thickness t locked)`.
    pub thickness_locked: bool,

    /// The material, for dielectrics, solder masks, and silkscreen. `(material "FR4")`.
    ///
    /// KiCad does not write a material that is `Not specified`, so it reads back as the
    /// material a new layer has: FR4 for the first part of a dielectric, and none otherwise.
    /// That is done when reading here, as are the other properties KiCad does not write.
    pub material: Option<String>,

    /// The relative permittivity, for dielectrics and solder masks with a material.
    /// `(epsilon_r 4.5)`.
    pub epsilon_r: f64,

    /// The loss tangent, for dielectrics and solder masks with a material. `(loss_tangent 0.02)`.
    pub loss_tangent: f64,

    /// The frequency (in Hz) the permittivity is given for, for dielectrics with a material.
    /// `(spec_frequency 1e9)`.
    pub spec_frequency: f64,

    /// How the permittivity changes with frequency, for dielectrics with a material.
    /// `(dielectric_model constant)`.
    pub dielectric_model: DielectricModel,
}

impl StackupSublayer {
    /// The properties a new layer of `kind` starts with in KiCad (`BOARD_STACKUP_ITEM`), for its
    /// first part, or for a further part of a dielectric (`DIELECTRIC_PRMS`).
    pub fn default_for(kind: StackupLayerKind, first: bool) -> Self {
        let mut sublayer = Self {
            color: None,
            thickness: PcbCoord::ZERO,
            thickness_locked: false,
            material: None,
            epsilon_r: 1.0,
            loss_tangent: 0.0,
            spec_frequency: 0.0,
            dielectric_model: DielectricModel::Constant,
        };

        if !first {
            return sublayer;
        }

        match kind {
            StackupLayerKind::Copper => sublayer.thickness = PcbCoord::from_mm(0.035),
            StackupLayerKind::Dielectric => {
                sublayer.material = Some("FR4".to_owned());
                sublayer.loss_tangent = 0.02;
                sublayer.epsilon_r = 4.5;
                sublayer.spec_frequency = 1e9;
            }
            StackupLayerKind::SolderMask => {
                sublayer.thickness = PcbCoord::from_mm(0.01);
                sublayer.epsilon_r = 3.3;
            }
            StackupLayerKind::Silkscreen => sublayer.epsilon_r = 1.0,
            StackupLayerKind::SolderPaste => {}
        }

        sublayer
    }

    /// Resets what KiCad does not write for a layer of `kind` to what reading it back gives.
    fn normalize(&mut self, kind: StackupLayerKind, first: bool) {
        let default = Self::default_for(kind, first);

        if !kind.has_color() || !self.color.as_deref().is_some_and(is_specified) {
            self.color.clone_from(&default.color);
        }

        if !kind.has_thickness() {
            self.thickness = default.thickness;
        }

        if kind != StackupLayerKind::Dielectric {
            self.thickness_locked = false;
        }

        let has_material =
            kind.has_material() && self.material.as_deref().is_some_and(is_specified);

        if !has_material {
            self.material.clone_from(&default.material);
        }

        if !(has_material && kind.has_dielectric_values()) {
            self.epsilon_r = default.epsilon_r;
            self.loss_tangent = default.loss_tangent;
        }

        if !(has_material && kind == StackupLayerKind::Dielectric) {
            self.spec_frequency = default.spec_frequency;
            self.dielectric_model = default.dielectric_model;
        }
    }
}

/// One layer of the stackup, front to back: `(layer "F.Cu" (type "copper") (thickness 0.035))`.
#[derive(Clone, Debug, PartialEq)]
pub struct StackupLayer {
    /// The board layer, or `None` for a dielectric.
    pub layer: Option<Layer>,

    /// What the layer is.
    pub kind: StackupLayerKind,

    /// The layer's type as shown to the user, such as `copper` or `core`. `(type "...")`.
    pub type_name: String,

    /// The layer's parts: one, or more for a dielectric made of several (`addsublayer`).
    pub sublayers: Vec<StackupSublayer>,
}

/// The board's stackup (KiCad's `BOARD_STACKUP`), written when the board has one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stackup {
    /// The layers, front to back.
    pub layers: Vec<StackupLayer>,

    /// The copper finish, if set. `(copper_finish "ENIG")`.
    pub copper_finish: Option<String>,

    /// Whether dielectric properties are constrained. `(dielectric_constraints yes)`.
    pub dielectric_constraints: bool,

    /// Edge connector requirements. `(edge_connector yes)` or `(edge_connector bevelled)`.
    pub edge_connector: EdgeConnector,

    /// Whether the board's edges are plated. `(edge_plating yes)`.
    pub edge_plating: bool,
}

/// Edge connector requirements of a stackup.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum EdgeConnector {
    /// None. Not written.
    #[default]
    None,

    /// The board has an edge connector. `yes`.
    InUse,

    /// The board has a bevelled edge connector. `bevelled`.
    Bevelled,
}

/// Reads the next value of `d` as a keyword symbol.
fn keyword<'a>(d: &mut ListDecoder<'a>) -> Result<&'a str, DecodeError> {
    let value = d.next_value().ok_or_else(|| d.missing("a value"))?;
    value.as_atom().map(|atom| atom.text()).ok_or_else(|| DecodeError::expected("a symbol", value))
}

/// Reads a stackup layer's name, as KiCad's `parseBoardStackup` matches it: a board layer's own
/// name, or anything else for a dielectric.
fn decode_layer_name(
    name: &str,
    value: &Value,
) -> Result<(Option<Layer>, StackupLayerKind), DecodeError> {
    let layer = Layer::from_name(name);
    let kind = StackupLayerKind::of(layer).ok_or_else(|| {
        DecodeError::invalid(format!("layer `{}` cannot be in a stackup", shorten(name)), value)
    })?;
    Ok((layer, kind))
}

/// Reads `(layer "name" (type ...) ... addsublayer ...)`.
fn decode_layer(mut d: ListDecoder<'_>, ctx: &Context) -> Result<StackupLayer, DecodeError> {
    let name_value = d.next_value().ok_or_else(|| d.missing("a layer name"))?;
    let name = String::from_sexpr(name_value, ctx)?;
    let (layer, kind) = decode_layer_name(&name, name_value)?;
    let mut stackup_layer = StackupLayer {
        layer,
        kind,
        type_name: default_type_name(kind).to_owned(),
        sublayers: vec![StackupSublayer::default_for(kind, true)],
    };

    while let Some(value) = d.next_value() {
        if value.as_symbol() == Some("addsublayer") {
            stackup_layer.sublayers.push(StackupSublayer::default_for(kind, false));
            continue;
        }

        let mut child = ListDecoder::any(value)?;
        let index = stackup_layer.sublayers.len() - 1;
        let Some(sublayer) = stackup_layer.sublayers.get_mut(index) else { continue };

        match child.head() {
            "type" => stackup_layer.type_name = child.single(ctx)?,
            "thickness" => {
                sublayer.thickness = child.next(ctx)?;

                if child.next_flag("locked") && kind == StackupLayerKind::Dielectric {
                    sublayer.thickness_locked = true;
                }

                child.finish()?;
            }
            "material" => sublayer.material = Some(child.single(ctx)?),
            "epsilon_r" => sublayer.epsilon_r = as_written(child.single(ctx)?),
            "loss_tangent" => sublayer.loss_tangent = as_written(child.single(ctx)?),
            "spec_frequency" => sublayer.spec_frequency = as_written(child.single(ctx)?),
            "dielectric_model" => {
                sublayer.dielectric_model = match keyword(&mut child)? {
                    "constant" => DielectricModel::Constant,
                    "djordjevic_sarkar" => DielectricModel::DjordjevicSarkar,
                    _ => {
                        return Err(DecodeError::expected(
                            "constant or djordjevic_sarkar",
                            child.value(),
                        ));
                    }
                };
                child.finish()?;
            }
            "color" => sublayer.color = Some(child.single(ctx)?),
            // KiCad skips what it does not know, as the stackup keeps changing.
            _ => {}
        }
    }

    for (index, sublayer) in stackup_layer.sublayers.iter_mut().enumerate() {
        sublayer.normalize(kind, index == 0);
    }

    Ok(stackup_layer)
}

/// The type name a new layer of `kind` starts with.
fn default_type_name(kind: StackupLayerKind) -> &'static str {
    match kind {
        StackupLayerKind::Copper => "copper",
        StackupLayerKind::Dielectric => "core",
        StackupLayerKind::SolderPaste => "solderpaste",
        StackupLayerKind::SolderMask => "soldermask",
        StackupLayerKind::Silkscreen => "silkscreen",
    }
}

/// Reads `(stackup ...)` as KiCad's `parseBoardStackup` does. KiCad stops adding layers when a
/// board layer repeats (older appends could duplicate the stackup), and after 128 layers.
impl FromSexpr for Stackup {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "stackup")?;
        let mut stackup = Self::default();
        let mut seen = HashSet::new();
        let mut duplicated = false;

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "layer" => {
                    let layer = decode_layer(child, ctx)?;

                    if let Some(board_layer) = layer.layer {
                        duplicated |= !seen.insert(board_layer);
                    }

                    if !duplicated && stackup.layers.len() < MAX_LAYERS {
                        stackup.layers.push(layer);
                    }
                }
                "copper_finish" => stackup.copper_finish = Some(child.single(ctx)?),
                "edge_plating" => stackup.edge_plating = keyword(&mut child)? == "yes",
                "dielectric_constraints" => {
                    stackup.dielectric_constraints = keyword(&mut child)? == "yes";
                }
                "edge_connector" => {
                    stackup.edge_connector = match keyword(&mut child)? {
                        "yes" => EdgeConnector::InUse,
                        "bevelled" => EdgeConnector::Bevelled,
                        _ => EdgeConnector::None,
                    };
                }
                // Legacy, and anything KiCad does not know, are skipped.
                _ => {}
            }
        }

        stackup.copper_finish = stackup.copper_finish.filter(|finish| is_specified(finish));
        Ok(stackup)
    }
}

/// Writes `(stackup ...)` as KiCad's `BOARD_STACKUP::FormatBoardStackup` does, numbering the
/// dielectrics in order.
impl ToSexpr for Stackup {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("stackup")?;
        let mut dielectric = 0;

        for layer in &self.layers {
            let name = match layer.layer {
                Some(board_layer) => board_layer.name(),
                None => {
                    dielectric += 1;
                    format!("dielectric {dielectric}")
                }
            };
            let mut entry = List::named("layer")?.with(Atom::string(name)).with(pair(
                "type",
                &layer.type_name,
                ctx,
            )?);

            for (index, sublayer) in layer.sublayers.iter().enumerate() {
                if index > 0 {
                    entry.push(Atom::symbol("addsublayer")?);
                }

                encode_sublayer(&mut entry, layer.kind, sublayer, ctx)?;
            }

            list.push(entry);
        }

        if let Some(finish) = self.copper_finish.as_ref().filter(|finish| is_specified(finish)) {
            list.push(pair("copper_finish", finish, ctx)?);
        }

        list.push(pair("dielectric_constraints", &self.dielectric_constraints, ctx)?);

        match self.edge_connector {
            EdgeConnector::None => {}
            EdgeConnector::InUse => list.push(pair("edge_connector", &true, ctx)?),
            EdgeConnector::Bevelled => {
                list.push(List::named("edge_connector")?.with(Atom::symbol("bevelled")?));
            }
        }

        if self.edge_plating {
            list.push(pair("edge_plating", &true, ctx)?);
        }

        Ok(list.into())
    }
}

/// Appends a sublayer's properties as KiCad writes those it has for `kind`.
fn encode_sublayer(
    list: &mut List,
    kind: StackupLayerKind,
    sublayer: &StackupSublayer,
    ctx: &Context,
) -> Result<(), EncodeError> {
    if let Some(color) = sublayer.color.as_ref().filter(|c| kind.has_color() && is_specified(c)) {
        list.push(pair("color", color, ctx)?);
    }

    if kind.has_thickness() {
        let mut thickness = List::named("thickness")?.with(sublayer.thickness.to_sexpr(ctx)?);

        if kind == StackupLayerKind::Dielectric && sublayer.thickness_locked {
            thickness.push(Atom::symbol("locked")?);
        }

        list.push(thickness);
    }

    let Some(material) =
        sublayer.material.as_ref().filter(|m| kind.has_material() && is_specified(m))
    else {
        return Ok(());
    };

    list.push(pair("material", material, ctx)?);

    if kind.has_dielectric_values() {
        list.push(pair("epsilon_r", &sublayer.epsilon_r, ctx)?);
        list.push(pair("loss_tangent", &sublayer.loss_tangent, ctx)?);
    }

    if kind == StackupLayerKind::Dielectric {
        list.push(pair("spec_frequency", &sublayer.spec_frequency, ctx)?);
        let model = match sublayer.dielectric_model {
            DielectricModel::Constant => "constant",
            DielectricModel::DjordjevicSarkar => "djordjevic_sarkar",
        };
        list.push(List::named("dielectric_model")?.with(Atom::symbol(model)?));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_common::BOARD_VERSION,
        kanga_kicad_sexpr::{FileFormat, parse},
    };

    const BOARD: Context = Context::for_format(FileFormat::Board, BOARD_VERSION);

    fn decode(src: &str) -> Result<Stackup, DecodeError> {
        Stackup::from_sexpr(&parse(src).unwrap(), &BOARD)
    }

    fn written(stackup: &Stackup) -> String {
        let value = stackup.to_sexpr(&BOARD).unwrap();
        assert_eq!(&Stackup::from_sexpr(&value, &BOARD).unwrap(), stackup, "{value}");
        value.to_string()
    }

    #[test]
    fn round_trips() {
        let src = "(stackup (layer \"F.SilkS\" (type \"Top Silk Screen\") (color \"White\")) \
                   (layer \"F.Mask\" (type \"Top Solder Mask\") (thickness 0.01) (material \
                   \"Epoxy\") (epsilon_r 3.3) (loss_tangent 0)) (layer \"F.Cu\" (type \"copper\") \
                   (thickness 0.035)) (layer \"dielectric 1\" (type \"core\") (thickness 1.51 \
                   locked) (material \"FR4\") (epsilon_r 4.5) (loss_tangent 0.02) (spec_frequency \
                   1000000000) (dielectric_model constant) addsublayer (thickness 0.1) (material \
                   \"PP\") (epsilon_r 4) (loss_tangent 0.01) (spec_frequency 0) (dielectric_model \
                   djordjevic_sarkar)) (layer \"B.Cu\" (type \"copper\") (thickness 0.035)) \
                   (copper_finish \"ENIG\") (dielectric_constraints no) (edge_connector bevelled) \
                   (edge_plating yes))";
        let stackup = decode(src).unwrap();
        assert_eq!(stackup.layers[3].sublayers.len(), 2);
        assert_eq!(written(&stackup), src);
    }

    #[test]
    fn normalized() {
        // Dielectrics are renumbered; properties KiCad does not write for a layer are dropped,
        // as are unknown properties and a repeated stackup. A material that is not specified is
        // not written, so it reads back as a new layer's: FR4 for a dielectric.
        let stackup = decode(
            "(stackup (layer \"F.Cu\" (type \"copper\") (thickness 0.035) (material \"Cu\") \
             (color \"Red\") (future 1)) (layer \"core 7\" (type \"core\") (thickness 1) \
             (material \"Not specified\") (epsilon_r 9)) (layer \"B.Cu\" (type \"copper\") \
             (thickness 0.035)) (layer \"F.Cu\" (type \"copper\")) (copper_finish \"None\") \
             (castellated_pads yes))",
        )
        .unwrap();
        assert_eq!(stackup.layers.len(), 3);
        assert_eq!(
            written(&stackup),
            "(stackup (layer \"F.Cu\" (type \"copper\") (thickness 0.035)) (layer \"dielectric 1\" \
             (type \"core\") (thickness 1) (material \"FR4\") (epsilon_r 4.5) (loss_tangent 0.02) \
             (spec_frequency 1000000000) (dielectric_model constant)) (layer \"B.Cu\" (type \
             \"copper\") (thickness 0.035)) (copper_finish \"None\") (dielectric_constraints no))"
        );
        assert!(decode("(stackup (layer \"F.Fab\" (type \"x\")))").is_err());
    }
}
