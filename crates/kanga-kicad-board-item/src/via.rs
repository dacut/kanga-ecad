//! Vias: `(via (at x y) (size d) (drill d) (layers "F.Cu" "B.Cu") ...)` (KiCad's `PCB_VIA`).

use {
    crate::{
        FrontBack, LayerDrill, NetRef, PostMachining, TeardropParameters,
        front_back::{decode_opt_bool, opt_bool_keyword},
        track::encode_net,
        util::{
            Pt, copper_stack_order, decode_point, decode_uuid, maybe_absent_bool, point_list,
            push_flag, push_uuid,
        },
    },
    kanga_kicad_common::{CustomProperties, PcbCoord, Uuid},
    kanga_kicad_layer::{Layer, LayerSet},
    kanga_kicad_sexpr::{
        Atom, Context, DecodeError, EncodeError, Entry, FromSexpr, List, ListDecoder, ToSexpr,
        Value, pair,
    },
    std::collections::BTreeMap,
};

/// Files before this version had no via covering, plugging, filling, or capping: they are off,
/// rather than following the board's setting.
const PROTECTION_VERSION: u32 = 20250228;

/// The drill KiCad wrote for a via that took its drill from its net class.
const UNDEFINED_DRILL: PcbCoord = PcbCoord(-1);

/// Which layers a via joins.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ViaType {
    /// From front copper to back copper. Not written.
    #[default]
    Through,

    /// From an outer layer to an inner one. `blind`.
    Blind,

    /// Between inner layers. `buried`.
    Buried,

    /// A small laser-drilled via between neighboring layers. `micro`.
    Micro,
}

impl ViaType {
    /// The keyword written for the type, if any.
    const fn keyword(self) -> Option<&'static str> {
        match self {
            Self::Through => None,
            Self::Blind => Some("blind"),
            Self::Buried => Some("buried"),
            Self::Micro => Some("micro"),
        }
    }
}

/// Which copper layers a via keeps where nothing connects to it.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum ViaUnusedLayers {
    /// All of them. Not written.
    #[default]
    KeepAll,

    /// None of them. `(remove_unused_layers yes) (keep_end_layers no)`.
    RemoveAll,

    /// Its start and end layers. `(remove_unused_layers yes) (keep_end_layers yes)`.
    RemoveExceptEnds,

    /// Only its start and end layers, whether connected or not. `(start_end_only yes)`.
    StartEndOnly,
}

/// The copper sizes of a via whose size differs between layers: `(padstack (mode ...) (layer
/// "..." (size d)) ...)`. The front layer's size is the via's [`size`](Via::size).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum ViaPadstack {
    /// One size on every layer. Not written.
    #[default]
    Normal,

    /// One size on the front, one on the inner layers, and one on the back. `(mode
    /// front_inner_back)`.
    FrontInnerBack {
        /// The size on inner layers. `(layer "Inner" (size d))`.
        inner: PcbCoord,
        /// The size on back copper. `(layer "B.Cu" (size d))`.
        back: PcbCoord,
    },

    /// A size for each copper layer after the front. `(mode custom)`.
    ///
    /// KiCad writes a size for every copper layer of the board after the front, taking the front's
    /// size for a layer without one. Only the board knows its layers, so here the layers are kept
    /// as read and written as they are; a `kanga_kicad_board::Board` fills them in.
    Custom(BTreeMap<Layer, PcbCoord>),
}

/// A via on a board (KiCad's `PCB_VIA`).
///
/// Vias are read as KiCad reads them:
///
/// - A through via joins front and back copper, whatever layers are written; other vias have
///   their layers ordered front to back.
/// - A drill of `-0.000001` (written for vias that took their drill from their net class) is no
///   drill.
/// - Back drills and tertiary drills between layers that are not copper are dropped, wherever they
///   are written.
/// - Sizes are not negative, and the sizes of a front, inner, and back padstack not given are
///   the front's.
/// - Files before version `20250228` had no covering, plugging, filling, or capping, which are
///   read as off rather than following the board.
/// - The copper layers that connect to zones are kept only when unused layers are removed, as
///   KiCad writes them only then.
///
/// A via without a drill takes its drill from its net class, which KiCad writes in its place;
/// only the board knows it, so here it is left out.
#[derive(Clone, Debug, PartialEq)]
pub struct Via {
    /// The kind of via. Written before its other properties.
    pub kind: ViaType,

    /// The via's center. `(at x y)`.
    pub position: Pt,

    /// The copper diameter on the front layer, and on every layer for a [`ViaPadstack::Normal`]
    /// padstack. `(size d)`.
    pub size: PcbCoord,

    /// The hole's diameter, or `None` to take it from the net class. `(drill d)`.
    pub drill: Option<PcbCoord>,

    /// A back drill, removing the plating from one side. `(backdrill (size d) (layers ...))`.
    pub backdrill: Option<LayerDrill>,

    /// A back drill from the other side. `(tertiary_drill (size d) (layers ...))`.
    pub tertiary_drill: Option<LayerDrill>,

    /// A counterbore or countersink on the front. `(front_post_machining ...)`.
    pub front_post_machining: Option<PostMachining>,

    /// A counterbore or countersink on the back. `(back_post_machining ...)`.
    pub back_post_machining: Option<PostMachining>,

    /// The front-most copper layer the via joins. `(layers "top" "bottom")`.
    pub top: Layer,

    /// The back-most copper layer the via joins.
    pub bottom: Layer,

    /// Which copper layers are kept where nothing connects.
    pub unused_layers: ViaUnusedLayers,

    /// When unused layers are removed, the copper layers kept because a zone connects there:
    /// `(zone_layer_connections "In1.Cu" ...)`. KiCad writes those of the board's copper layers,
    /// which a `kanga_kicad_board::Board` limits them to.
    pub zone_layer_connections: LayerSet,

    /// Whether the via is locked. `(locked yes)`.
    pub locked: bool,

    /// Whether the via keeps its net when the board's connections are updated. `(free yes)`.
    pub free: bool,

    /// Whether the solder mask covers the via. `(tenting ...)`, written when either side is set.
    pub tenting: FrontBack,

    /// Whether the via is covered. `(covering ...)`, written when either side is set.
    pub covering: FrontBack,

    /// Whether the via is plugged. `(plugging ...)`, written when either side is set.
    pub plugging: FrontBack,

    /// Whether the hole is capped. `(capping yes)`, written when set.
    pub capping: Option<bool>,

    /// Whether the hole is filled. `(filling yes)`, written when set.
    pub filling: Option<bool>,

    /// The copper sizes on other layers.
    pub padstack: ViaPadstack,

    /// How teardrops are made. `(teardrops ...)`, written unless the default.
    pub teardrops: TeardropParameters,

    /// The net the via is connected to.
    pub net: Option<NetRef>,

    /// The via's UUID. KiCad gives a via without one (or with one it cannot read) a random UUID
    /// when loading it.
    pub uuid: Option<Uuid>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl Via {
    /// A through via at `position` with copper of diameter `size` and a hole of diameter `drill`.
    pub fn new(position: Pt, size: PcbCoord, drill: PcbCoord) -> Self {
        Self {
            kind: ViaType::Through,
            position,
            size,
            drill: Some(drill),
            backdrill: None,
            tertiary_drill: None,
            front_post_machining: None,
            back_post_machining: None,
            top: Layer::F_CU,
            bottom: Layer::B_CU,
            unused_layers: ViaUnusedLayers::KeepAll,
            zone_layer_connections: LayerSet::EMPTY,
            locked: false,
            free: false,
            tenting: FrontBack::default(),
            covering: FrontBack::default(),
            plugging: FrontBack::default(),
            capping: None,
            filling: None,
            padstack: ViaPadstack::Normal,
            teardrops: TeardropParameters::default(),
            net: None,
            uuid: None,
            custom_properties: CustomProperties::default(),
        }
    }

    /// Sets the layers as KiCad's `PCB_VIA::SetLayerPair` does: a through via joins front and back
    /// copper, and other vias are ordered front to back. As in KiCad, the via's type is the one
    /// read so far, so a type written after the layers does not change them.
    fn set_layers(&mut self, top: Layer, bottom: Layer) {
        (self.top, self.bottom) =
            if self.kind == ViaType::Through { (Layer::F_CU, Layer::B_CU) } else { (top, bottom) };

        if !is_lower(self.bottom, self.top) {
            (self.top, self.bottom) = (self.bottom, self.top);
        }
    }

    /// Builds `(padstack ...)`, or `None` for a normal padstack.
    fn encode_padstack(&self, ctx: &Context) -> Result<Option<List>, EncodeError> {
        let layer = |name: Value, size: &PcbCoord| -> Result<List, EncodeError> {
            Ok(List::named("layer")?.with(name).with(pair("size", size, ctx)?))
        };

        let list = match &self.padstack {
            ViaPadstack::Normal => return Ok(None),
            ViaPadstack::FrontInnerBack { inner, back } => List::named("padstack")?
                .with(List::named("mode")?.with(Atom::symbol("front_inner_back")?))
                .with(layer(Atom::string("Inner").into(), inner)?)
                .with(layer(Layer::B_CU.to_sexpr(ctx)?, back)?),
            ViaPadstack::Custom(sizes) => {
                let mut layers: Vec<_> =
                    sizes.iter().filter(|(layer, _)| **layer != Layer::F_CU).collect();
                layers.sort_by_key(|(layer, _)| copper_stack_order(**layer));
                let mut list = List::named("padstack")?
                    .with(List::named("mode")?.with(Atom::symbol("custom")?));

                for (name, size) in layers {
                    list.push(layer(name.to_sexpr(ctx)?, size)?);
                }

                list
            }
        };

        Ok(Some(list))
    }
}

/// Whether copper layer `a` is further back than `b`, as KiCad's `IsCopperLayerLowerThan`
/// decides.
fn is_lower(a: Layer, b: Layer) -> bool {
    a != b && (a == Layer::B_CU || (b != Layer::B_CU && a.id() > b.id()))
}

/// The sizes of a padstack being read, before those not given are taken from the front.
enum PadstackSizes {
    Normal,
    FrontInnerBack { inner: Option<PcbCoord>, back: Option<PcbCoord> },
    Custom(BTreeMap<Layer, PcbCoord>),
}

/// Reads `(padstack ...)` as KiCad's `parseViastack` does, onto `sizes`. A layer given while the
/// mode is normal sets the front size, `front`.
fn decode_padstack(
    mut d: ListDecoder<'_>,
    sizes: &mut PadstackSizes,
    front: &mut PcbCoord,
    ctx: &Context,
) -> Result<(), DecodeError> {
    for child in d.children() {
        let mut child = child?;

        match child.head() {
            "mode" => {
                let mode: Value = child.single(ctx)?;
                *sizes = match mode.as_symbol() {
                    Some("front_inner_back") => {
                        PadstackSizes::FrontInnerBack { inner: None, back: None }
                    }
                    Some("custom") => PadstackSizes::Custom(BTreeMap::new()),
                    _ => return Err(DecodeError::expected("front_inner_back or custom", &mode)),
                };
            }
            "layer" => {
                let name = child.next_value().ok_or_else(|| child.missing("a layer"))?;
                let inner = name.as_atom().is_some_and(|atom| atom.text() == "Inner");

                let layer = if inner {
                    if !matches!(sizes, PadstackSizes::FrontInnerBack { .. }) {
                        return Err(DecodeError::invalid(
                            "the `Inner` layer is only in front, inner, and back padstacks",
                            name,
                        ));
                    }

                    None
                } else {
                    let layer = Layer::from_sexpr(name, ctx)?;

                    if !layer.is_copper() {
                        return Err(DecodeError::expected("a copper layer", name));
                    }

                    Some(layer)
                };

                let mut size = None;

                for item in child.children() {
                    let item = item?;

                    match item.head() {
                        "size" => size = Some(item.single::<PcbCoord>(ctx)?.max(PcbCoord::ZERO)),
                        _ => return Err(item.unexpected()),
                    }
                }

                let Some(size) = size else { continue };

                match (&mut *sizes, layer) {
                    (PadstackSizes::Normal, _) | (_, Some(Layer::F_CU)) => *front = size,
                    (PadstackSizes::FrontInnerBack { back, .. }, Some(Layer::B_CU)) => {
                        *back = Some(size);
                    }
                    (PadstackSizes::FrontInnerBack { inner, .. }, _) => *inner = Some(size),
                    (PadstackSizes::Custom(layers), Some(layer)) => {
                        layers.insert(layer, size);
                    }
                    (PadstackSizes::Custom(_), None) => {}
                }
            }
            _ => return Err(child.unexpected()),
        }
    }

    Ok(())
}

/// Reads `(via ...)` as KiCad's `parsePCB_VIA` does, normalized as described on [`Via`].
impl FromSexpr for Via {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "via")?;
        let mut via = Self::new(Pt::ORIGIN, PcbCoord::ZERO, PcbCoord::ZERO);
        via.drill = None;
        let mut sizes = PadstackSizes::Normal;

        if ctx.is_before(PROTECTION_VERSION) {
            via.covering = FrontBack::both(Some(false));
            via.plugging = FrontBack::both(Some(false));
            via.filling = Some(false);
            via.capping = Some(false);
        }

        for entry in d.entries() {
            let entry = entry?;

            match entry.name() {
                // These may be bare flags.
                "locked" => via.locked = maybe_absent_bool(entry, true, ctx)?,
                "free" => via.free = maybe_absent_bool(entry, true, ctx)?,
                "remove_unused_layers" => {
                    if maybe_absent_bool(entry, true, ctx)? {
                        via.unused_layers = ViaUnusedLayers::RemoveAll;
                    }
                }
                "keep_end_layers" => {
                    if maybe_absent_bool(entry, true, ctx)? {
                        via.unused_layers = ViaUnusedLayers::RemoveExceptEnds;
                    }
                }
                "start_end_only" => {
                    if maybe_absent_bool(entry, true, ctx)? {
                        via.unused_layers = ViaUnusedLayers::StartEndOnly;
                    }
                }
                _ => {
                    let Entry::List(child) = entry else {
                        via.kind = match entry.name() {
                            "blind" => ViaType::Blind,
                            "buried" => ViaType::Buried,
                            "micro" => ViaType::Micro,
                            _ => return Err(entry.unexpected()),
                        };
                        continue;
                    };

                    decode_child(&mut via, child, &mut sizes, ctx)?;
                }
            }
        }

        if via.kind == ViaType::Through {
            (via.top, via.bottom) = (Layer::F_CU, Layer::B_CU);
        } else if !is_lower(via.bottom, via.top) {
            (via.top, via.bottom) = (via.bottom, via.top);
        }

        // KiCad drops back drills between layers that are not copper when it sets the via's
        // layers, which it writes after them; they are dropped wherever they are, so that what is
        // written reads back the same.
        for drill in [&mut via.backdrill, &mut via.tertiary_drill] {
            *drill = drill.filter(|drill| drill.start.is_copper() && drill.end.is_copper());
        }

        via.padstack = match sizes {
            PadstackSizes::Normal => ViaPadstack::Normal,
            PadstackSizes::FrontInnerBack { inner, back } => ViaPadstack::FrontInnerBack {
                inner: inner.unwrap_or(via.size),
                back: back.unwrap_or(via.size),
            },
            PadstackSizes::Custom(layers) => ViaPadstack::Custom(layers),
        };

        if via.unused_layers == ViaUnusedLayers::KeepAll {
            via.zone_layer_connections = LayerSet::EMPTY;
        }

        Ok(via)
    }
}

/// Reads a child list of `(via ...)`.
fn decode_child(
    via: &mut Via,
    mut child: ListDecoder<'_>,
    sizes: &mut PadstackSizes,
    ctx: &Context,
) -> Result<(), DecodeError> {
    match child.head() {
        "at" => via.position = decode_point(child, ctx)?,
        "size" => via.size = child.single::<PcbCoord>(ctx)?.max(PcbCoord::ZERO),
        "drill" => {
            via.drill = Some(child.single(ctx)?).filter(|&drill| drill != UNDEFINED_DRILL);
        }
        "layers" => {
            let mut layer = || -> Result<Layer, DecodeError> {
                let value = child.next_value().ok_or_else(|| child.missing("a layer"))?;
                Layer::from_sexpr(value, ctx)
            };
            let (top, bottom) = (layer()?, layer()?);
            child.finish()?;
            via.set_layers(top, bottom);
        }
        "net" => via.net = NetRef::decode(child, ctx)?,
        "zone_layer_connections" => {
            let layers = LayerSet::decode_names(child.list().args(), ctx)?;

            if layers.iter().any(|layer| !layer.is_copper()) {
                return Err(DecodeError::expected("copper layer names", child.value()));
            }

            via.zone_layer_connections = layers;
        }
        "padstack" => decode_padstack(child, sizes, &mut via.size, ctx)?,
        "teardrops" => via.teardrops = TeardropParameters::from_sexpr(child.value(), ctx)?,
        "tenting" => via.tenting = FrontBack::decode(child, true)?,
        "covering" => via.covering = FrontBack::decode(child, false)?,
        "plugging" => via.plugging = FrontBack::decode(child, false)?,
        "filling" => via.filling = decode_opt_bool(&child.single::<Value>(ctx)?)?,
        "capping" => via.capping = decode_opt_bool(&child.single::<Value>(ctx)?)?,
        "uuid" | "tstamp" => via.uuid = decode_uuid(child, ctx)?,
        // No longer written.
        "status" => {
            child.single::<Value>(ctx)?;
        }
        "backdrill" => via.backdrill = LayerDrill::decode(child, ctx)?,
        "tertiary_drill" => via.tertiary_drill = LayerDrill::decode(child, ctx)?,
        "front_post_machining" => {
            via.front_post_machining = Some(PostMachining::decode(child, ctx)?);
        }
        "back_post_machining" => {
            via.back_post_machining = Some(PostMachining::decode(child, ctx)?);
        }
        "custom_property" => via.custom_properties.decode_entry(child, ctx)?,
        _ => return Err(child.unexpected()),
    }

    Ok(())
}

/// Writes the via as KiCad's `PCB_IO_KICAD_SEXPR::format( PCB_TRACK* )` does.
impl ToSexpr for Via {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("via")?;

        if let Some(keyword) = self.kind.keyword() {
            list.push(Atom::symbol(keyword)?);
        }

        list.push(point_list("at", &self.position, ctx)?);
        list.push(pair("size", &self.size, ctx)?);

        if let Some(drill) = &self.drill {
            list.push(pair("drill", drill, ctx)?);
        }

        if let Some(drill) = &self.backdrill {
            list.push(drill.encode("backdrill", ctx)?);
        }

        if let Some(drill) = &self.tertiary_drill {
            list.push(drill.encode("tertiary_drill", ctx)?);
        }

        if let Some(machining) = &self.front_post_machining {
            list.push(machining.encode("front_post_machining", ctx)?);
        }

        if let Some(machining) = &self.back_post_machining {
            list.push(machining.encode("back_post_machining", ctx)?);
        }

        let (top, bottom) = match self.kind {
            ViaType::Through => (Layer::F_CU, Layer::B_CU),
            _ if is_lower(self.bottom, self.top) => (self.top, self.bottom),
            _ => (self.bottom, self.top),
        };
        list.push(List::named("layers")?.with(top.to_sexpr(ctx)?).with(bottom.to_sexpr(ctx)?));

        match self.unused_layers {
            ViaUnusedLayers::KeepAll => {}
            ViaUnusedLayers::RemoveAll | ViaUnusedLayers::RemoveExceptEnds => {
                let keep_ends = self.unused_layers == ViaUnusedLayers::RemoveExceptEnds;
                list.push(pair("remove_unused_layers", &true, ctx)?);
                list.push(pair("keep_end_layers", &keep_ends, ctx)?);
            }
            ViaUnusedLayers::StartEndOnly => list.push(pair("start_end_only", &true, ctx)?),
        }

        push_flag(&mut list, "locked", self.locked, ctx)?;
        push_flag(&mut list, "free", self.free, ctx)?;

        if self.unused_layers != ViaUnusedLayers::KeepAll {
            let mut layers: Vec<_> = self.zone_layer_connections.iter().collect();
            layers.sort_by_key(|&layer| copper_stack_order(layer));
            list.push(
                layers
                    .into_iter()
                    .try_fold(List::named("zone_layer_connections")?, |list, layer| {
                        Ok::<_, EncodeError>(list.with(layer.to_sexpr(ctx)?))
                    })?,
            );
        }

        if self.tenting.is_set() {
            list.push(self.tenting.encode("tenting")?);
        }

        if let Some(capping) = self.capping {
            list.push(List::named("capping")?.with(Atom::symbol(opt_bool_keyword(Some(capping)))?));
        }

        if self.covering.is_set() {
            list.push(self.covering.encode("covering")?);
        }

        if self.plugging.is_set() {
            list.push(self.plugging.encode("plugging")?);
        }

        if let Some(filling) = self.filling {
            list.push(List::named("filling")?.with(Atom::symbol(opt_bool_keyword(Some(filling)))?));
        }

        if let Some(padstack) = self.encode_padstack(ctx)? {
            list.push(padstack);
        }

        if self.teardrops != TeardropParameters::default() {
            list.push(self.teardrops.to_sexpr(ctx)?);
        }

        list.push(encode_net(self.net.as_ref(), ctx)?);
        push_uuid(&mut list, self.uuid, ctx)?;
        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_common::BOARD_VERSION,
        kanga_kicad_sexpr::{FileFormat, parse},
    };

    const BOARD: Context = Context::for_format(FileFormat::Board, BOARD_VERSION);

    fn decode_at(src: &str, version: u32) -> Result<Via, DecodeError> {
        Via::from_sexpr(&parse(src).unwrap(), &BOARD.with_version(version))
    }

    fn decode(src: &str) -> Result<Via, DecodeError> {
        decode_at(src, BOARD_VERSION)
    }

    /// Writes `via` and checks that it reads back the same.
    fn written(via: &Via) -> String {
        let value = via.to_sexpr(&BOARD).unwrap();
        assert_eq!(&Via::from_sexpr(&value, &BOARD).unwrap(), via, "{value}");
        value.to_string()
    }

    const UUID: &str = "(uuid \"11111111-1111-1111-1111-111111111111\")";

    #[test]
    fn round_trips() {
        for src in [
            format!(
                "(via (at 1 2) (size 0.6) (drill 0.3) (layers \"F.Cu\" \"B.Cu\") (net \"GND\") {UUID})"
            ),
            format!(
                "(via blind (at 0 0) (size 0.45) (drill 0.2) (backdrill (size 0.4) (layers \
                 \"B.Cu\" \"In2.Cu\")) (front_post_machining counterbore (size 0.8) (depth 0.2)) \
                 (layers \"F.Cu\" \"In2.Cu\") (remove_unused_layers yes) (keep_end_layers yes) \
                 (locked yes) (free yes) (zone_layer_connections \"F.Cu\" \"In1.Cu\") (tenting \
                 (front yes) (back none)) (capping no) (covering (front none) (back yes)) \
                 (plugging (front no) (back no)) (filling yes) (padstack (mode front_inner_back) \
                 (layer \"Inner\" (size 0.4)) (layer \"B.Cu\" (size 0.5))) (teardrops \
                 (best_length_ratio 0.5) (max_length 1) (best_width_ratio 1) (max_width 2) \
                 (curved_edges no) (filter_ratio 0.9) (enabled yes) (allow_two_segments yes) \
                 (prefer_zone_connections yes)) (net \"\") {UUID} (custom_property \"k\" \"v\"))"
            ),
            format!(
                "(via micro (at 0 0) (size 0.3) (drill 0.1) (layers \"In1.Cu\" \"In2.Cu\") \
                 (start_end_only yes) (zone_layer_connections) (padstack (mode custom) (layer \
                 \"In1.Cu\" (size 0.2)) (layer \"B.Cu\" (size 0.25))) (net \"a\") {UUID})"
            ),
        ] {
            assert_eq!(written(&decode(&src).unwrap()), src);
        }
    }

    #[test]
    fn layers() {
        // A through via joins front and back copper.
        let via = decode("(via (at 0 0) (layers \"In1.Cu\" \"In2.Cu\"))").unwrap();
        assert_eq!((via.top, via.bottom), (Layer::F_CU, Layer::B_CU));

        // Others are ordered front to back.
        let via = decode("(via buried (layers \"B.Cu\" \"In3.Cu\"))").unwrap();
        assert_eq!(
            (via.kind, via.top, via.bottom),
            (ViaType::Buried, Layer::inner_copper(3).unwrap(), Layer::B_CU)
        );
        let via = decode("(via blind (layers \"In4.Cu\" \"In1.Cu\"))").unwrap();
        assert_eq!(
            (via.top, via.bottom),
            (Layer::inner_copper(1).unwrap(), Layer::inner_copper(4).unwrap())
        );

        // Back drills between layers that are not copper are dropped.
        let via = decode(
            "(via (backdrill (size 0.3) (layers \"F.SilkS\" \"B.Cu\")) (layers \"F.Cu\" \"B.Cu\"))",
        )
        .unwrap();
        assert_eq!(via.backdrill, None);

        // Wherever they are written.
        let via = decode(
            "(via (layers \"F.Cu\" \"B.Cu\") (tertiary_drill (size 0.3) (layers \"F.Cu\" \
             \"F.Mask\")))",
        )
        .unwrap();
        assert_eq!(via.tertiary_drill, None);
        assert_eq!(
            decode("(via (backdrill (size 0.3) (layers \"B.Cu\" \"Edge.Cuts\")))")
                .unwrap()
                .backdrill,
            None
        );

        // As in KiCad, a type after the layers leaves a through via's.
        let via = decode("(via (layers \"In1.Cu\" \"In2.Cu\") blind)").unwrap();
        assert_eq!((via.kind, via.top, via.bottom), (ViaType::Blind, Layer::F_CU, Layer::B_CU));
        written(&via);
    }

    #[test]
    fn legacy_and_defaults() {
        let via = decode_at(
            "(via locked (at 1 1) (size 0.8) (drill -0.000001) (layers \"F.Cu\" \"B.Cu\") \
             (remove_unused_layers) (tenting front) (net 2) (status 40) (tstamp \
             5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e))",
            20221018,
        )
        .unwrap();
        assert!(via.locked);
        assert_eq!(via.drill, None);
        assert_eq!(via.unused_layers, ViaUnusedLayers::RemoveAll);
        assert_eq!(via.tenting, FrontBack { front: Some(true), back: None });
        // Before version 20250228, protection is off rather than following the board.
        assert_eq!((via.covering, via.capping), (FrontBack::both(Some(false)), Some(false)));
        assert_eq!(
            written(&via),
            "(via (at 1 1) (size 0.8) (layers \"F.Cu\" \"B.Cu\") (remove_unused_layers yes) \
             (keep_end_layers no) (locked yes) (zone_layer_connections) (tenting (front yes) \
             (back none)) (capping no) (covering (front no) (back no)) (plugging (front no) (back \
             no)) (filling no) (net 2) (uuid \"5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e\"))"
        );

        // `no` does not change the mode; zone connections are kept only with removal.
        let via = decode(
            "(via (keep_end_layers no) (remove_unused_layers no) (zone_layer_connections \
             \"In1.Cu\"))",
        )
        .unwrap();
        assert_eq!(via.unused_layers, ViaUnusedLayers::KeepAll);
        assert_eq!(via.zone_layer_connections, LayerSet::EMPTY);
        assert_eq!(
            (via.size, via.capping, via.covering),
            (PcbCoord::ZERO, None, FrontBack::default())
        );
    }

    #[test]
    fn padstacks() {
        // Sizes not given are the front's; a front layer sets the front size.
        let via = decode(
            "(via (size 0.6) (padstack (mode front_inner_back) (layer \"In2.Cu\" (size 0.4)) \
             (layer \"F.Cu\" (size 0.7))))",
        )
        .unwrap();
        assert_eq!(via.size, PcbCoord::from_mm(0.7));
        assert_eq!(
            via.padstack,
            ViaPadstack::FrontInnerBack {
                inner: PcbCoord::from_mm(0.4),
                back: PcbCoord::from_mm(0.7)
            }
        );
        written(&via);

        // A layer given in normal mode is the front.
        let via = decode("(via (size 0.6) (padstack (layer \"B.Cu\" (size -1))))").unwrap();
        assert_eq!((via.size, via.padstack), (PcbCoord::ZERO, ViaPadstack::Normal));

        for bad in [
            "(via (padstack (mode custom) (layer \"Inner\" (size 1))))",
            "(via (padstack (mode normal)))",
            "(via (padstack (layer \"F.SilkS\" (size 1))))",
            "(via (padstack (layer \"F.Cu\" (drill 1))))",
            "(via (padstack (size 1)))",
        ] {
            assert!(decode(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn errors() {
        for src in [
            "(segment (start 0 0))",
            "(via sideways)",
            "(via (layers \"F.Cu\"))",
            "(via (layers \"F.Cu\" \"B.Cu\" \"In1.Cu\"))",
            "(via (layers \"F.Cu\" \"Nowhere\"))",
            "(via (zone_layer_connections \"F.Mask\"))",
            "(via (covering front))",
            "(via (filling maybe))",
            "(via (width 1))",
        ] {
            assert!(decode(src).is_err(), "{src}");
        }
    }
}
