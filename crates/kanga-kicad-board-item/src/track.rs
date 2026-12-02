//! Tracks: `(segment ...)` and `(arc ...)` (KiCad's `PCB_TRACK` and `PCB_ARC`).

use {
    crate::{
        NetRef,
        geometry::is_straight_arc,
        util::{
            Pt, decode_point, decode_uuid, maybe_absent_bool, point_list, push_flag, push_uuid,
        },
    },
    kanga_kicad_common::{CustomProperties, PcbCoord, Uuid},
    kanga_kicad_layer::{Layer, LayerSet},
    kanga_kicad_sexpr::{
        Context, DecodeError, EncodeError, Entry, FromSexpr, List, ListDecoder, ToSexpr, Value,
        pair,
    },
};

/// The width KiCad gives a track whose width is not given (0.2 mm).
pub const DEFAULT_TRACK_WIDTH: PcbCoord = PcbCoord(200_000);

/// A copper track on a board: a straight segment, `(segment (start x y) (end x y) ...)`, or a
/// circular arc through three points, `(arc (start x y) (mid x y) (end x y) ...)`.
///
/// Tracks are read as KiCad reads them:
///
/// - An arc whose points lie on a line (or so nearly that its center is beyond the range of board
///   coordinates) is a straight segment, as KiCad has no center for it.
/// - The solder mask opening is kept only for tracks on outer copper, as KiCad writes it only
///   for those, and its margin only with the opening.
///
/// KiCad leaves out of the board a track that is not on a copper layer.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    /// Where the track starts.
    pub start: Pt,

    /// For an arc, a point on it between its ends; `None` for a straight segment.
    pub mid: Option<Pt>,

    /// Where the track ends.
    pub end: Pt,

    /// The track's width. [`DEFAULT_TRACK_WIDTH`] if not given.
    pub width: PcbCoord,

    /// The copper layer.
    pub layer: Layer,

    /// Whether a track on outer copper also opens the solder mask over it. Written as
    /// `(layers "F.Cu" "F.Mask")`.
    pub solder_mask: bool,

    /// The solder mask expansion, if set. Kept only with [`solder_mask`](Self::solder_mask).
    pub solder_mask_margin: Option<PcbCoord>,

    /// Whether the track is locked. `(locked yes)`.
    pub locked: bool,

    /// The net the track is connected to.
    pub net: Option<NetRef>,

    /// The track's UUID. KiCad gives a track without one (or with one it cannot read) a random
    /// UUID when loading it.
    pub uuid: Option<Uuid>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl Track {
    /// A straight segment from `start` to `end` on `layer`, with KiCad's default width.
    pub fn segment(start: Pt, end: Pt, layer: Layer) -> Self {
        Self {
            start,
            mid: None,
            end,
            width: DEFAULT_TRACK_WIDTH,
            layer,
            solder_mask: false,
            solder_mask_margin: None,
            locked: false,
            net: None,
            uuid: None,
            custom_properties: CustomProperties::default(),
        }
    }

    /// An arc from `start` through `mid` to `end` on `layer`, with KiCad's default width. As
    /// when it is read, it is a straight segment if its points lie on a line.
    pub fn arc(start: Pt, mid: Pt, end: Pt, layer: Layer) -> Self {
        let mid = (!is_straight_arc(start, mid, end)).then_some(mid);
        Self { mid, ..Self::segment(start, end, layer) }
    }

    /// Whether the track is an arc.
    pub fn is_arc(&self) -> bool {
        self.mid.is_some()
    }

    /// Whether `layer` is outer copper, where a track may open the solder mask.
    fn is_outer(layer: Layer) -> bool {
        layer == Layer::F_CU || layer == Layer::B_CU
    }
}

/// Reads `(segment ...)` or `(arc ...)` as KiCad's `parsePCB_TRACK` and `parseARC` do,
/// normalized as described on [`Track`].
impl FromSexpr for Track {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::any(value)?;
        let arc = match d.head() {
            "segment" => false,
            "arc" => true,
            _ => return Err(DecodeError::expected("`(segment ...)` or `(arc ...)`", value)),
        };

        let mut track = Self::segment(Pt::ORIGIN, Pt::ORIGIN, Layer::F_CU);
        let mut mid = Pt::ORIGIN;

        for entry in d.entries() {
            let entry = entry?;

            // Older files wrote a bare `locked`.
            if entry.name() == "locked" {
                track.locked = maybe_absent_bool(entry, true, ctx)?;
                continue;
            }

            let Entry::List(child) = entry else {
                return Err(entry.unexpected());
            };

            match child.head() {
                "start" => track.start = decode_point(child, ctx)?,
                "mid" if arc => mid = decode_point(child, ctx)?,
                "end" => track.end = decode_point(child, ctx)?,
                "width" => track.width = child.single(ctx)?,
                "layer" => track.layer = child.single(ctx)?,
                "layers" => decode_layers(child, &mut track, ctx)?,
                "solder_mask_margin" => track.solder_mask_margin = Some(child.single(ctx)?),
                "net" => track.net = NetRef::decode(child, ctx)?,
                "uuid" | "tstamp" => track.uuid = decode_uuid(child, ctx)?,
                // No longer written.
                "status" => {
                    child.single::<Value>(ctx)?;
                }
                "custom_property" => track.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        if arc && !is_straight_arc(track.start, mid, track.end) {
            track.mid = Some(mid);
        }

        // KiCad writes the mask opening only on outer copper, and its margin only with it.
        track.solder_mask &= Self::is_outer(track.layer);

        if !track.solder_mask {
            track.solder_mask_margin = None;
        }

        Ok(track)
    }
}

/// Reads `(layers "F.Cu" "F.Mask")` as KiCad's `parseLayersForCuItemWithSoldermask` and
/// `PCB_TRACK::SetLayerSet` do: one copper layer, and at most a solder mask layer on the same
/// side of outer copper. Other layers are ignored.
fn decode_layers(d: ListDecoder<'_>, track: &mut Track, ctx: &Context) -> Result<(), DecodeError> {
    let layers = LayerSet::decode_names(d.list().args(), ctx)?;
    let copper: Vec<_> = layers.iter().filter(|layer| layer.is_copper()).collect();
    let masks = layers & LayerSet::of(&[Layer::F_MASK, Layer::B_MASK]);

    let [layer] = copper[..] else {
        return Err(DecodeError::expected("a single copper layer", d.value()));
    };

    let mask_side_ok = match masks.iter().collect::<Vec<_>>()[..] {
        [] => true,
        [Layer::F_MASK] => layer == Layer::F_CU,
        [Layer::B_MASK] => layer == Layer::B_CU,
        _ => false,
    };

    if !mask_side_ok {
        return Err(DecodeError::expected(
            "at most one solder mask layer, on the same side as outer copper",
            d.value(),
        ));
    }

    track.layer = layer;
    track.solder_mask |= !masks.is_empty();
    Ok(())
}

/// Writes the track as KiCad's `PCB_IO_KICAD_SEXPR::format( PCB_TRACK* )` does.
impl ToSexpr for Track {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named(if self.mid.is_some() { "arc" } else { "segment" })?
            .with(point_list("start", &self.start, ctx)?);

        if let Some(mid) = &self.mid {
            list.push(point_list("mid", mid, ctx)?);
        }

        list.push(point_list("end", &self.end, ctx)?);
        list.push(pair("width", &self.width, ctx)?);
        push_flag(&mut list, "locked", self.locked, ctx)?;

        let mask_open = self.solder_mask && Self::is_outer(self.layer);

        if mask_open {
            let mask = if self.layer == Layer::F_CU { Layer::F_MASK } else { Layer::B_MASK };
            let mut layers = List::named("layers")?;

            for layer in LayerSet::of(&[self.layer, mask]).iter() {
                layers.push(layer.to_sexpr(ctx)?);
            }

            list.push(layers);
        } else {
            list.push(pair("layer", &self.layer, ctx)?);
        }

        if let Some(margin) = self.solder_mask_margin.filter(|_| mask_open) {
            list.push(pair("solder_mask_margin", &margin, ctx)?);
        }

        list.push(encode_net(self.net.as_ref(), ctx)?);
        push_uuid(&mut list, self.uuid, ctx)?;
        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

/// Builds `(net ...)`, which KiCad writes for every track and via: `(net "")` for none.
pub(crate) fn encode_net(net: Option<&NetRef>, ctx: &Context) -> Result<List, EncodeError> {
    match net {
        Some(net) => net.encode(ctx),
        None => Ok(List::named("net")?.with(String::new().to_sexpr(ctx)?)),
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

    fn decode(src: &str) -> Result<Track, DecodeError> {
        Track::from_sexpr(&parse(src).unwrap(), &BOARD)
    }

    /// Writes `track` and checks that it reads back the same.
    fn written(track: &Track) -> String {
        let value = track.to_sexpr(&BOARD).unwrap();
        assert_eq!(&Track::from_sexpr(&value, &BOARD).unwrap(), track, "{value}");
        value.to_string()
    }

    #[test]
    fn round_trips() {
        for src in [
            "(segment (start 1 2) (end 3 4) (width 0.25) (locked yes) (layers \"F.Cu\" \
             \"F.Mask\") (solder_mask_margin 0.05) (net \"GND\") (uuid \
             \"11111111-1111-1111-1111-111111111111\") (custom_property \"k\" \"v\"))",
            "(arc (start 0 0) (mid 1 1) (end 2 0) (width 0.2) (layer \"In1.Cu\") (net \"\") (uuid \
             \"11111111-1111-1111-1111-111111111111\"))",
        ] {
            assert_eq!(written(&decode(src).unwrap()), src);
        }
    }

    #[test]
    fn legacy_and_defaults() {
        let track = decode(
            "(segment locked (start 0 0) (end 1 0) (layer \"B.Cu\") (net 3) (status 400) (tstamp \
             5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e))",
        )
        .unwrap();
        assert!(track.locked && !track.is_arc());
        assert_eq!(track.width, DEFAULT_TRACK_WIDTH);
        assert_eq!(track.net, Some(NetRef::Number(3)));
        assert!(track.uuid.is_some());
        assert_eq!(
            written(&track),
            "(segment (start 0 0) (end 1 0) (width 0.2) (locked yes) (layer \"B.Cu\") (net 3) \
             (uuid \"5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e\"))"
        );
    }

    #[test]
    fn straight_arcs_are_segments() {
        let track = decode("(arc (start 0 0) (mid 1 0) (end 2 0) (layer \"F.Cu\"))").unwrap();
        assert!(!track.is_arc());
        assert!(written(&track).starts_with("(segment "));

        // An arc whose ends meet is a circle, not a line.
        assert!(decode("(arc (start 0 0) (mid 1 0) (end 0 0))").unwrap().is_arc());
        // A nearly straight arc has its center too far away.
        let flat = Track::arc(
            Pt::new(PcbCoord(0), PcbCoord(0)),
            Pt::new(PcbCoord(500_000_000), PcbCoord(1)),
            Pt::new(PcbCoord(1_000_000_000), PcbCoord(0)),
            Layer::F_CU,
        );
        assert!(!flat.is_arc());
        assert!(
            Track::arc(Pt::ORIGIN, Pt::from_mm(1.0, 1.0), Pt::from_mm(2.0, 0.0), Layer::F_CU)
                .is_arc()
        );
    }

    #[test]
    fn solder_mask() {
        // Moved to inner copper, the opening and its margin are not written.
        let track = decode(
            "(segment (start 0 0) (end 1 0) (layers \"F.Cu\" \"F.Mask\") (solder_mask_margin 0.1) \
             (layer \"In2.Cu\"))",
        )
        .unwrap();
        assert!(!track.solder_mask && track.solder_mask_margin.is_none());

        // A margin without the opening is not written.
        let track =
            decode("(segment (start 0 0) (end 1 0) (layer \"F.Cu\") (solder_mask_margin 0))")
                .unwrap();
        assert_eq!(track.solder_mask_margin, None);

        let track =
            decode("(segment (start 0 0) (end 1 0) (layers \"B.Mask\" \"B.Cu\" \"F.SilkS\"))")
                .unwrap();
        assert!(track.solder_mask && track.layer == Layer::B_CU);
    }

    #[test]
    fn errors() {
        for src in [
            "(via (at 0 0))",
            "(segment (start 0 0) (mid 1 1) (end 1 0))",
            "(segment (layers \"F.Cu\" \"B.Cu\"))",
            "(segment (layers \"F.Mask\"))",
            "(segment (layers \"F.Cu\" \"B.Mask\"))",
            "(segment (layers \"In1.Cu\" \"F.Mask\"))",
            "(segment (layers \"F.Cu\" \"F.Mask\" \"B.Mask\"))",
            "(segment (start 0 0) (end 1 0) sideways)",
            "(segment (drill 1))",
        ] {
            assert!(decode(src).is_err(), "{src}");
        }
    }
}
