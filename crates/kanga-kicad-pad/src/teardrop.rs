//! Teardrop settings: `(teardrops ...)` (KiCad's `TEARDROP_PARAMETERS`).

use {
    kanga_kicad_board_item::maybe_absent_bool,
    kanga_kicad_common::PcbCoord,
    kanga_kicad_sexpr::{
        Context, DecodeError, EncodeError, Entry, FromSexpr, List, ListDecoder, ToSexpr, Value,
        pair,
    },
};

/// How teardrops are made where tracks meet a pad or via: `(teardrops ...)`.
///
/// The default is KiCad's, which is not written.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TeardropParameters {
    /// Whether teardrops are made. `(enabled yes)`.
    pub enabled: bool,

    /// The preferred length, as a fraction of the pad or via size. `(best_length_ratio r)`.
    pub best_length_ratio: f64,

    /// The longest a teardrop may be. `(max_length l)`.
    pub max_length: PcbCoord,

    /// The preferred width, as a fraction of the pad or via size. `(best_width_ratio r)`.
    pub best_width_ratio: f64,

    /// The widest a teardrop may be. `(max_width w)`.
    pub max_width: PcbCoord,

    /// Whether the edges are curved. `(curved_edges yes)`; also read from the legacy
    /// `(curve_points n)`, curved when `n` is positive.
    pub curved_edges: bool,

    /// No teardrop is made for a track wider than this fraction of the pad or via size.
    /// `(filter_ratio r)`.
    pub filter_ratio: f64,

    /// Whether a teardrop may join two track segments. `(allow_two_segments yes)`.
    pub allow_two_segments: bool,

    /// Whether pads in zones connect through the zone rather than through teardrops.
    /// `(prefer_zone_connections yes)`.
    pub prefer_zone_connections: bool,
}

impl Default for TeardropParameters {
    fn default() -> Self {
        Self {
            enabled: false,
            best_length_ratio: 0.5,
            max_length: PcbCoord::from_mm(1.0),
            best_width_ratio: 1.0,
            max_width: PcbCoord::from_mm(2.0),
            curved_edges: false,
            filter_ratio: 0.9,
            allow_two_segments: true,
            prefer_zone_connections: true,
        }
    }
}

/// Reads `(teardrops ...)` as KiCad's `parseTEARDROP_PARAMETERS` does. As there, a flag that is
/// not given is off: `enabled`, `allow_two_segments`, and `prefer_zone_connections` start off,
/// unlike in the default.
impl FromSexpr for TeardropParameters {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "teardrops")?;
        let mut params = Self {
            enabled: false,
            allow_two_segments: false,
            prefer_zone_connections: false,
            ..Self::default()
        };

        for entry in d.entries() {
            let entry = entry?;

            match entry.name() {
                "enabled" => params.enabled = maybe_absent_bool(entry, true, ctx)?,
                "allow_two_segments" => {
                    params.allow_two_segments = maybe_absent_bool(entry, true, ctx)?
                }
                "prefer_zone_connections" => {
                    params.prefer_zone_connections = maybe_absent_bool(entry, false, ctx)?
                }
                "curved_edges" => params.curved_edges = maybe_absent_bool(entry, true, ctx)?,
                _ => {
                    let Entry::List(child) = entry else { return Err(entry.unexpected()) };

                    match child.head() {
                        "best_length_ratio" => params.best_length_ratio = child.single(ctx)?,
                        "max_length" => params.max_length = child.single(ctx)?,
                        "best_width_ratio" => params.best_width_ratio = child.single(ctx)?,
                        "max_width" => params.max_width = child.single(ctx)?,
                        "filter_ratio" => params.filter_ratio = child.single(ctx)?,
                        "curve_points" => params.curved_edges = child.single::<i64>(ctx)? > 0,
                        _ => return Err(child.unexpected()),
                    }
                }
            }
        }

        Ok(params)
    }
}

/// Writes `(teardrops ...)` as KiCad's `formatTeardropParameters` does.
impl ToSexpr for TeardropParameters {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        Ok(List::named("teardrops")?
            .with(pair("best_length_ratio", &self.best_length_ratio, ctx)?)
            .with(pair("max_length", &self.max_length, ctx)?)
            .with(pair("best_width_ratio", &self.best_width_ratio, ctx)?)
            .with(pair("max_width", &self.max_width, ctx)?)
            .with(pair("curved_edges", &self.curved_edges, ctx)?)
            .with(pair("filter_ratio", &self.filter_ratio, ctx)?)
            .with(pair("enabled", &self.enabled, ctx)?)
            .with(pair("allow_two_segments", &self.allow_two_segments, ctx)?)
            .with(pair("prefer_zone_connections", &self.prefer_zone_connections, ctx)?)
            .into())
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

    fn decode(src: &str) -> Result<TeardropParameters, DecodeError> {
        TeardropParameters::from_sexpr(&parse(src).unwrap(), &BOARD)
    }

    #[test]
    fn round_trips() {
        let src = "(teardrops (best_length_ratio 0.6) (max_length 1.5) (best_width_ratio 0.9) \
                   (max_width 2.5) (curved_edges yes) (filter_ratio 0.8) (enabled yes) \
                   (allow_two_segments no) (prefer_zone_connections yes))";
        let params = decode(src).unwrap();
        assert!(params.enabled && params.curved_edges && !params.allow_two_segments);
        assert_eq!(params.max_width, PcbCoord::from_mm(2.5));
        assert_eq!(params.to_sexpr(&BOARD).unwrap().to_string(), src);
    }

    #[test]
    fn missing_flags_are_off() {
        let params = decode("(teardrops (curve_points 5) enabled)").unwrap();
        assert!(params.enabled && params.curved_edges);
        assert!(!params.allow_two_segments && !params.prefer_zone_connections);
        assert_ne!(params, TeardropParameters::default());
        assert!(!decode("(teardrops (curve_points 0))").unwrap().curved_edges);
        assert!(decode("(teardrops (size 1))").is_err());
        assert!(decode("(teardrops sideways)").is_err());
    }
}
