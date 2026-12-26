//! Pads whose copper differs between layers: `(padstack (mode ...) (layer "..." ...) ...)`.

use {
    crate::{
        pad::{
            AnchorShape, Chamfers, CustomShapeClearance, PadShape, ZoneConnection, decode_options,
        },
        primitive::PadPrimitive,
    },
    kanga_kicad_board_item::{FrontBack, decode_point, point_list},
    kanga_kicad_common::{Angle, PcbCoord, PcbPoint},
    kanga_kicad_layer::Layer,
    kanga_kicad_sexpr::{
        Atom, Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, Value, pair, shorten,
    },
    std::{cmp::Ordering, collections::BTreeMap},
};

/// How a pad's copper differs between layers.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PadstackMode {
    /// One shape for the front layer (the pad's own), one for all inner layers, and one for the
    /// back layer. `front_inner_back`.
    FrontInnerBack,

    /// A shape for each copper layer. `custom`.
    Custom,
}

/// A layer a padstack gives a shape for.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PadstackLayerId {
    /// All inner layers, in [`PadstackMode::FrontInnerBack`]. Written `"Inner"`.
    Inner,

    /// One copper layer other than the front: the back layer in
    /// [`PadstackMode::FrontInnerBack`], or any in [`PadstackMode::Custom`].
    Copper(Layer),
}

impl PadstackLayerId {
    /// The position in the copper stack, front to back, as KiCad writes padstack layers.
    fn stack_position(self) -> (u8, bool) {
        match self {
            Self::Inner => (1, false),
            Self::Copper(layer) if layer == Layer::B_CU => (u8::MAX, true),
            Self::Copper(layer) if layer.is_inner_copper() => (layer.id() / 2 - 1, true),
            Self::Copper(_) => (0, true),
        }
    }

    /// The name written in `(layer "...")`.
    pub fn name(self) -> String {
        match self {
            Self::Inner => "Inner".to_owned(),
            Self::Copper(layer) => layer.name(),
        }
    }
}

/// Padstack layers are ordered front to back.
impl Ord for PadstackLayerId {
    fn cmp(&self, other: &Self) -> Ordering {
        self.stack_position().cmp(&other.stack_position()).then_with(|| match (self, other) {
            (Self::Copper(a), Self::Copper(b)) => a.id().cmp(&b.id()),
            _ => Ordering::Equal,
        })
    }
}

impl PartialOrd for PadstackLayerId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// The copper shape on one layer of a padstack: `(layer "B.Cu" (shape ...) (size ...) ...)`.
///
/// Each property is kept as written. One that is not given (`None`) is the pad's own, as KiCad
/// copies the pad's properties to the layer when reading it, except for the offset and trapezoid
/// delta, which are zero unless given, and the thermal spoke angle, which is 45°.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PadstackLayer {
    /// The shape. [`PadShape::ChamferedRect`] when chamfers given for the layer make it one.
    pub shape: Option<PadShape>,

    /// The size, or the anchor's size for a custom shape.
    pub size: Option<PcbPoint>,

    /// The offset of the shape from the hole.
    pub offset: PcbPoint,

    /// How much a trapezoid narrows.
    pub delta: PcbPoint,

    /// The corner radius of a rounded rectangle, as a fraction of its smaller side, from 0 to
    /// 0.5.
    pub roundrect_ratio: Option<f64>,

    /// The size of a chamfered rectangle's chamfers, as a fraction of its smaller side.
    pub chamfer_ratio: Option<f64>,

    /// Which corners of a chamfered rectangle are chamfered.
    pub chamfers: Option<Chamfers>,

    /// The anchor shape of a custom pad.
    pub anchor: Option<AnchorShape>,

    /// The shapes of a custom pad.
    pub primitives: Option<Vec<PadPrimitive>>,

    /// The angle of thermal-relief spokes.
    pub thermal_bridge_angle: Option<Angle>,

    /// The gap of thermal reliefs.
    pub thermal_gap: Option<PcbCoord>,

    /// The width of thermal-relief spokes.
    pub thermal_bridge_width: Option<PcbCoord>,

    /// The copper clearance.
    pub clearance: Option<PcbCoord>,

    /// How zones connect to the pad.
    pub zone_connection: Option<ZoneConnection>,
}

impl PadstackLayer {
    /// Reads the children of `(layer "..." ...)` into the layer as KiCad's `parsePadstack` does,
    /// starting with no offset or delta.
    ///
    /// A layer's `(tenting ...)` sets the pad's tenting. Its custom-shape clearance is read only
    /// for the front layer (`front`), as in KiCad, and returned.
    pub(crate) fn decode_into(
        &mut self,
        mut d: ListDecoder<'_>,
        front: bool,
        tenting: &mut FrontBack,
        ctx: &Context,
    ) -> Result<Option<CustomShapeClearance>, DecodeError> {
        self.offset = PcbPoint::ORIGIN;
        self.delta = PcbPoint::ORIGIN;
        let mut clearance = None;

        for child in d.children() {
            let child = child?;

            match child.head() {
                "shape" => self.shape = Some(PadShape::decode(child)?),
                "size" => self.size = Some(decode_point(child, ctx)?),
                "offset" => self.offset = decode_point(child, ctx)?,
                "rect_delta" => self.delta = decode_point(child, ctx)?,
                "roundrect_rratio" => {
                    self.roundrect_ratio = Some(child.single::<f64>(ctx)?.clamp(0.0, 0.5))
                }
                "chamfer_ratio" => {
                    let ratio: f64 = child.single(ctx)?;
                    self.chamfer_ratio = Some(ratio);

                    if ratio > 0.0 {
                        self.shape = Some(PadShape::ChamferedRect);
                    }
                }
                "chamfer" => {
                    let chamfers = Chamfers::decode(child)?;
                    self.chamfers = Some(chamfers);

                    if !chamfers.is_empty() {
                        self.shape = Some(PadShape::ChamferedRect);
                    }
                }
                "thermal_bridge_width" => self.thermal_bridge_width = Some(child.single(ctx)?),
                "thermal_gap" => self.thermal_gap = Some(child.single(ctx)?),
                "thermal_bridge_angle" => self.thermal_bridge_angle = Some(child.single(ctx)?),
                "zone_connect" => self.zone_connection = Some(ZoneConnection::decode(child, ctx)?),
                "clearance" => self.clearance = Some(child.single(ctx)?),
                "tenting" => *tenting = FrontBack::decode(child, true)?,
                "options" => {
                    let (zone_clearance, anchor) = decode_options(child, front)?;
                    clearance = zone_clearance.or(clearance);
                    self.anchor = anchor.or(self.anchor);
                }
                "primitives" => self.primitives = Some(PadPrimitive::decode_list(child, ctx)?),
                _ => return Err(child.unexpected()),
            }
        }

        Ok(clearance)
    }

    /// Builds `(layer "name" ...)` as KiCad's `formatPadLayer` does, writing what is set.
    /// `clearance` is the pad's custom-shape clearance, written in the layer's options.
    pub(crate) fn encode(
        &self,
        id: PadstackLayerId,
        clearance: CustomShapeClearance,
        ctx: &Context,
    ) -> Result<List, EncodeError> {
        let mut list = List::named("layer")?.with(Atom::string(id.name()));

        if let Some(shape) = self.shape {
            list.push(List::named("shape")?.with(Atom::symbol(shape.keyword())?));
        }

        if let Some(size) = &self.size {
            list.push(point_list("size", size, ctx)?);
        }

        if self.delta != PcbPoint::ORIGIN {
            list.push(point_list("rect_delta", &self.delta, ctx)?);
        }

        if self.offset != PcbPoint::ORIGIN {
            list.push(point_list("offset", &self.offset, ctx)?);
        }

        if let Some(ratio) = self.roundrect_ratio {
            list.push(pair("roundrect_rratio", &ratio, ctx)?);
        }

        if let Some(ratio) = self.chamfer_ratio {
            list.push(pair("chamfer_ratio", &ratio, ctx)?);
        }

        if let Some(chamfers) = self.chamfers {
            list.push(chamfers.encode()?);
        }

        if let Some(anchor) = self.anchor {
            list.push(
                List::named("options")?
                    .with(List::named("clearance")?.with(Atom::symbol(clearance.keyword())?))
                    .with(List::named("anchor")?.with(Atom::symbol(anchor.keyword())?)),
            );
        }

        if let Some(primitives) = &self.primitives {
            list.push(PadPrimitive::encode_list(primitives, ctx)?);
        }

        if let Some(angle) = self.thermal_bridge_angle {
            list.push(pair("thermal_bridge_angle", &angle, ctx)?);
        }

        if let Some(gap) = self.thermal_gap {
            list.push(pair("thermal_gap", &gap, ctx)?);
        }

        if let Some(width) = self.thermal_bridge_width {
            list.push(pair("thermal_bridge_width", &width, ctx)?);
        }

        if let Some(clearance) = self.clearance {
            list.push(pair("clearance", &clearance, ctx)?);
        }

        if let Some(connection) = self.zone_connection {
            list.push(pair("zone_connect", &connection.code(), ctx)?);
        }

        Ok(list)
    }
}

/// The per-layer copper of a pad whose copper differs between layers: `(padstack (mode ...)
/// (layer "..." ...) ...)`.
///
/// The pad's own properties are its front layer's. Layers are kept as written: in
/// [`PadstackMode::FrontInnerBack`], KiCad writes `"Inner"` and `"B.Cu"`; in
/// [`PadstackMode::Custom`], it writes every copper layer of the board other than the front, or in
/// a footprint library those the pad gives. A layer without an entry has the pad's own shape.
///
/// Writing a padstack fails if it has a layer its mode does not allow, which would read back as
/// another layer or not at all: in [`PadstackMode::FrontInnerBack`], layers other than
/// [`PadstackLayerId::Inner`] and the back; in [`PadstackMode::Custom`], [`PadstackLayerId::Inner`],
/// the front, and layers that are not copper.
#[derive(Clone, Debug, PartialEq)]
pub struct Padstack {
    /// How the copper differs between layers.
    pub mode: PadstackMode,

    /// The layers' shapes, front to back.
    pub layers: BTreeMap<PadstackLayerId, PadstackLayer>,
}

impl Padstack {
    /// Builds `(padstack ...)`.
    pub(crate) fn encode(
        &self,
        clearance: CustomShapeClearance,
        ctx: &Context,
    ) -> Result<List, EncodeError> {
        let mode = match self.mode {
            PadstackMode::FrontInnerBack => "front_inner_back",
            PadstackMode::Custom => "custom",
        };
        let mut list =
            List::named("padstack")?.with(List::named("mode")?.with(Atom::symbol(mode)?));

        for (id, layer) in &self.layers {
            // Layers that would read back as another layer, or not at all, are refused.
            let readable = match (self.mode, *id) {
                (PadstackMode::FrontInnerBack, PadstackLayerId::Inner) => true,
                (PadstackMode::FrontInnerBack, PadstackLayerId::Copper(layer)) => {
                    layer == Layer::B_CU
                }
                (PadstackMode::Custom, PadstackLayerId::Inner) => false,
                (PadstackMode::Custom, PadstackLayerId::Copper(layer)) => {
                    layer.is_copper() && layer != Layer::F_CU
                }
            };

            if !readable {
                return Err(EncodeError::Invalid(format!(
                    "a {mode} padstack cannot have a `{}` layer",
                    id.name()
                )));
            }

            list.push(layer.encode(*id, clearance, ctx)?);
        }

        Ok(list)
    }
}

/// Where the entries of `(padstack ...)` go while a pad is read.
#[derive(Debug, Default)]
pub(crate) struct PadstackReader {
    /// The mode, once given.
    pub(crate) mode: Option<PadstackMode>,

    /// Layers other than the front.
    pub(crate) layers: BTreeMap<PadstackLayerId, PadstackLayer>,
}

/// Where a padstack layer entry applies.
pub(crate) enum LayerTarget {
    /// The pad's own (front) properties.
    Front,

    /// Another layer.
    Other(PadstackLayerId),
}

impl PadstackReader {
    /// Reads `(mode ...)`.
    pub(crate) fn read_mode(
        &mut self,
        d: ListDecoder<'_>,
        ctx: &Context,
    ) -> Result<(), DecodeError> {
        let value: Value = d.single(ctx)?;
        let mode = match value.as_symbol() {
            Some("front_inner_back") => PadstackMode::FrontInnerBack,
            Some("custom") => PadstackMode::Custom,
            _ => return Err(DecodeError::expected("front_inner_back or custom", &value)),
        };

        // KiCad keeps layers read in one mode under the other, where they mean something else.
        if !self.layers.is_empty() && self.mode != Some(mode) {
            return Err(DecodeError::invalid(
                "a padstack's mode changes after its layers are given",
                &value,
            ));
        }

        self.mode = Some(mode);
        Ok(())
    }

    /// Where the layer named by the first value of `(layer "..." ...)` applies, as KiCad's
    /// `PADSTACK::CopperLayer` decides: with no mode yet, every layer is the front.
    pub(crate) fn target(
        &self,
        d: &mut ListDecoder<'_>,
        ctx: &Context,
    ) -> Result<LayerTarget, DecodeError> {
        let value = d.next_value().ok_or_else(|| d.missing("a layer name"))?;
        let name = String::from_sexpr(value, ctx)?;

        if name == "Inner" {
            return match self.mode {
                Some(PadstackMode::FrontInnerBack) => {
                    Ok(LayerTarget::Other(PadstackLayerId::Inner))
                }
                _ => Err(DecodeError::invalid(
                    "the `Inner` padstack layer is only for front, inner, and back padstacks",
                    value,
                )),
            };
        }

        let layer = Layer::from_name(&name).filter(|layer| layer.is_copper()).ok_or_else(|| {
            DecodeError::invalid(format!("`{}` is not a copper layer", shorten(&name)), value)
        })?;

        let target = match self.mode {
            None => LayerTarget::Front,
            Some(_) if layer == Layer::F_CU => LayerTarget::Front,
            Some(PadstackMode::FrontInnerBack) if layer.is_inner_copper() => {
                LayerTarget::Other(PadstackLayerId::Inner)
            }
            Some(_) => LayerTarget::Other(PadstackLayerId::Copper(layer)),
        };

        Ok(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_order() {
        let inner = |n| PadstackLayerId::Copper(Layer::inner_copper(n).unwrap());
        let mut ids = vec![
            PadstackLayerId::Copper(Layer::B_CU),
            inner(10),
            PadstackLayerId::Inner,
            inner(2),
            inner(1),
        ];
        ids.sort();
        assert_eq!(
            ids,
            [
                PadstackLayerId::Inner,
                inner(1),
                inner(2),
                inner(10),
                PadstackLayerId::Copper(Layer::B_CU)
            ]
        );
        assert_eq!(PadstackLayerId::Inner.name(), "Inner");
        assert_eq!(inner(10).name(), "In10.Cu");
    }
}
