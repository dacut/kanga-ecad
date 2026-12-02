//! Plot settings: `(pcbplotparams (layerselection 0x...) ...)` (KiCad's `PCB_PLOT_PARAMS`).

use {
    crate::util::as_written,
    kanga_kicad_layer::{Layer, LayerSet},
    kanga_kicad_sexpr::{
        Atom, AtomKind, Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr,
        Value, pair,
    },
};

/// Files before this version wrote layer sets with KiCad's earlier layer numbering.
const RENUMBERED_LAYERS_VERSION: u32 = 20240819;

/// The format plotted to.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum PlotFormat {
    /// HPGL, no longer supported. `0`.
    Hpgl,

    /// Gerber. `1`.
    #[default]
    Gerber,

    /// PostScript. `2`.
    PostScript,

    /// DXF. `3`.
    Dxf,

    /// PDF. `4`.
    Pdf,

    /// SVG. `5`.
    Svg,

    /// PNG. `6`.
    Png,
}

impl PlotFormat {
    const ALL: [Self; 7] =
        [Self::Hpgl, Self::Gerber, Self::PostScript, Self::Dxf, Self::Pdf, Self::Svg, Self::Png];
}

/// How drill holes are marked on plots.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum DrillMarks {
    /// Not marked. `0`.
    None,

    /// A small mark. `1`.
    #[default]
    Small,

    /// The hole's full shape. `2`.
    Full,
}

/// The board's plot settings (KiCad's `PCB_PLOT_PARAMS`), as KiCad writes them. Settings KiCad
/// no longer keeps are read and dropped.
#[derive(Clone, Debug, PartialEq)]
pub struct PlotParams {
    /// The layers to plot. `(layerselection 0x...)`.
    pub layer_selection: LayerSet,

    /// The layers plotted on every layer. `(plot_on_all_layers_selection 0x...)`.
    pub plot_on_all_layers: LayerSet,

    /// `(disableapertmacros ...)`.
    pub disable_aperture_macros: bool,

    /// Whether Gerber files get Protel extensions. `(usegerberextensions ...)`.
    pub use_gerber_extensions: bool,

    /// Whether Gerber X2 attributes are written. `(usegerberattributes ...)`.
    pub use_gerber_attributes: bool,

    /// Whether netlist attributes are written. `(usegerberadvancedattributes ...)`.
    pub use_gerber_advanced_attributes: bool,

    /// Whether a Gerber job file is written. `(creategerberjobfile ...)`.
    pub create_gerber_job_file: bool,

    /// Decimal places in Gerber coordinates, 5 or 6. `(gerberprecision 5)`, written when not 6.
    pub gerber_precision: u8,

    /// `(dashed_line_dash_ratio 12)`.
    pub dashed_line_dash_ratio: f64,

    /// `(dashed_line_gap_ratio 3)`.
    pub dashed_line_gap_ratio: f64,

    /// Decimal places in SVG coordinates, 3 to 6. `(svgprecision 4)`.
    pub svg_precision: u8,

    /// The resolution of PNG plots, 72 to 2400. `(pngdpi 300)`.
    pub png_dpi: u16,

    /// `(pngantialias ...)`.
    pub png_antialias: bool,

    /// Whether the drawing sheet is plotted. `(plotframeref ...)`.
    pub plot_frame_ref: bool,

    /// Whether coordinates are relative to the auxiliary origin. `(useauxorigin ...)`.
    pub use_aux_origin: bool,

    /// `(pdf_front_fp_property_popups ...)`.
    pub pdf_front_fp_property_popups: bool,

    /// `(pdf_back_fp_property_popups ...)`.
    pub pdf_back_fp_property_popups: bool,

    /// `(pdf_metadata ...)`.
    pub pdf_metadata: bool,

    /// `(pdf_single_document ...)`.
    pub pdf_single_document: bool,

    /// `(dxfpolygonmode ...)`.
    pub dxf_polygon_mode: bool,

    /// Whether DXF files are in inches. `(dxfimperialunits ...)`.
    pub dxf_imperial_units: bool,

    /// Whether DXF text uses KiCad's font. `(dxfusepcbnewfont ...)`.
    pub dxf_use_pcbnew_font: bool,

    /// `(psnegative ...)`.
    pub ps_negative: bool,

    /// `(psa4output ...)`.
    pub ps_a4_output: bool,

    /// `(plot_black_and_white ...)`.
    pub plot_black_and_white: bool,

    /// `(sketchpadsonfab ...)`.
    pub sketch_pads_on_fab: bool,

    /// `(plotpadnumbers ...)`.
    pub plot_pad_numbers: bool,

    /// `(hidednponfab ...)`.
    pub hide_dnp_on_fab: bool,

    /// `(sketchdnponfab ...)`.
    pub sketch_dnp_on_fab: bool,

    /// `(crossoutdnponfab ...)`.
    pub crossout_dnp_on_fab: bool,

    /// `(subtractmaskfromsilk ...)`.
    pub subtract_mask_from_silk: bool,

    /// `(outputformat 1)`.
    pub output_format: PlotFormat,

    /// `(mirror ...)`.
    pub mirror: bool,

    /// `(drillshape 1)`.
    pub drill_marks: DrillMarks,

    /// The plot scale chosen, 0 to 4. `(scaleselection 1)`.
    pub scale_selection: u8,

    /// `(outputdirectory "...")`.
    pub output_directory: String,

    /// The legacy `(viasonmask ...)`, which KiCad now reads as the board's via tenting. Not
    /// written.
    pub legacy_vias_on_mask: Option<bool>,
}

impl Default for PlotParams {
    fn default() -> Self {
        let mut layer_selection = LayerSet::ALL_COPPER;

        for layer in [
            Layer::F_SILKS,
            Layer::B_SILKS,
            Layer::F_MASK,
            Layer::B_MASK,
            Layer::F_PASTE,
            Layer::B_PASTE,
            Layer::EDGE_CUTS,
        ] {
            layer_selection.insert(layer);
        }

        Self {
            layer_selection,
            plot_on_all_layers: LayerSet::EMPTY,
            disable_aperture_macros: false,
            use_gerber_extensions: false,
            use_gerber_attributes: true,
            use_gerber_advanced_attributes: true,
            create_gerber_job_file: true,
            gerber_precision: 6,
            dashed_line_dash_ratio: 12.0,
            dashed_line_gap_ratio: 3.0,
            svg_precision: 4,
            png_dpi: 300,
            png_antialias: true,
            plot_frame_ref: false,
            use_aux_origin: false,
            pdf_front_fp_property_popups: true,
            pdf_back_fp_property_popups: true,
            pdf_metadata: true,
            pdf_single_document: false,
            dxf_polygon_mode: true,
            dxf_imperial_units: true,
            dxf_use_pcbnew_font: true,
            ps_negative: false,
            ps_a4_output: false,
            plot_black_and_white: true,
            sketch_pads_on_fab: false,
            plot_pad_numbers: false,
            hide_dnp_on_fab: false,
            sketch_dnp_on_fab: true,
            crossout_dnp_on_fab: true,
            subtract_mask_from_silk: false,
            output_format: PlotFormat::Gerber,
            mirror: false,
            drill_marks: DrillMarks::Small,
            scale_selection: 1,
            output_directory: String::new(),
            legacy_vias_on_mask: None,
        }
    }
}

/// Reads a boolean as the plot settings parser does: `yes`, `no`, `true`, or `false`.
fn decode_bool(d: ListDecoder<'_>) -> Result<bool, DecodeError> {
    let value = single(d)?;

    match value.as_symbol() {
        Some("yes" | "true") => Ok(true),
        Some("no" | "false") => Ok(false),
        _ => Err(DecodeError::expected("true, false, yes, or no", value)),
    }
}

/// Reads an integer as the plot settings parser does (with `atoi`), clamped to `min..=max`.
fn decode_int(d: ListDecoder<'_>, min: i64, max: i64) -> Result<i64, DecodeError> {
    let value = single(d)?;
    let Some(atom) = value.as_atom().filter(|atom| atom.kind() == AtomKind::Number) else {
        return Err(DecodeError::expected("a number", value));
    };

    Ok(atoi(atom.text()).clamp(min, max))
}

/// C's `atoi`: the leading integer of `text`, or zero.
fn atoi(text: &str) -> i64 {
    let (sign, digits) = match text.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, text.strip_prefix('+').unwrap_or(text)),
    };

    let value = digits.bytes().take_while(u8::is_ascii_digit).fold(0i64, |value, digit| {
        value.saturating_mul(10).saturating_add(i64::from(digit - b'0'))
    });
    sign * value
}

/// The single value of `d`.
fn single<'a>(mut d: ListDecoder<'a>) -> Result<&'a Value, DecodeError> {
    let value = d.next_value().ok_or_else(|| d.missing("a value"))?;
    d.finish()?;
    Ok(value)
}

/// The layers KiCad numbered 0 to 59 before version `20240819`, by their old number.
fn legacy_layer(number: u32) -> Option<Layer> {
    Some(match number {
        0 => Layer::F_CU,
        1..=30 => Layer::inner_copper(u8::try_from(number).ok()?)?,
        31 => Layer::B_CU,
        32 => Layer::B_ADHES,
        33 => Layer::F_ADHES,
        34 => Layer::B_PASTE,
        35 => Layer::F_PASTE,
        36 => Layer::B_SILKS,
        37 => Layer::F_SILKS,
        38 => Layer::B_MASK,
        39 => Layer::F_MASK,
        40 => Layer::DWGS_USER,
        41 => Layer::CMTS_USER,
        42 => Layer::ECO1_USER,
        43 => Layer::ECO2_USER,
        44 => Layer::EDGE_CUTS,
        45 => Layer::MARGIN,
        46 => Layer::B_CRTYD,
        47 => Layer::F_CRTYD,
        48 => Layer::B_FAB,
        49 => Layer::F_FAB,
        50..=58 => Layer::user(u8::try_from(number - 49).ok()?)?,
        59 => Layer::RESCUE,
        _ => return None,
    })
}

/// Reads a layer set written in hexadecimal, as KiCad's plot settings parser does: the text
/// must start with `0` or `x`, and files before version `20240819` used the old numbering.
fn decode_layer_set(value: &Value, ctx: &Context) -> Result<LayerSet, DecodeError> {
    let text = value.as_atom().map(|atom| atom.text()).unwrap_or_default();

    if !text.starts_with(['0', 'x']) {
        return Err(DecodeError::expected("a hexadecimal layer set", value));
    }

    let digits = text.get(2..).unwrap_or_default();
    let set = LayerSet::from_hex(digits).unwrap_or(LayerSet::EMPTY);

    if !ctx.is_before(RENUMBERED_LAYERS_VERSION) {
        return Ok(set);
    }

    let bits = set.bits();
    Ok((0..60).filter(|bit| bits & (1 << bit) != 0).filter_map(legacy_layer).collect())
}

/// Reads `(pcbplotparams ...)` as KiCad's `PCB_PLOT_PARAMS_PARSER` does. Values are clamped to
/// the ranges KiCad allows, and unknown and legacy settings are skipped.
impl FromSexpr for PlotParams {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "pcbplotparams")?;
        let mut params = Self::default();

        for child in d.children() {
            let child = child?;
            let flag: Option<&mut bool> = match child.head() {
                "disableapertmacros" => Some(&mut params.disable_aperture_macros),
                "usegerberextensions" => Some(&mut params.use_gerber_extensions),
                "usegerberattributes" => Some(&mut params.use_gerber_attributes),
                "usegerberadvancedattributes" => Some(&mut params.use_gerber_advanced_attributes),
                "creategerberjobfile" => Some(&mut params.create_gerber_job_file),
                "pngantialias" => Some(&mut params.png_antialias),
                "psa4output" => Some(&mut params.ps_a4_output),
                "plotframeref" => Some(&mut params.plot_frame_ref),
                "useauxorigin" => Some(&mut params.use_aux_origin),
                "pdf_front_fp_property_popups" => Some(&mut params.pdf_front_fp_property_popups),
                "pdf_back_fp_property_popups" => Some(&mut params.pdf_back_fp_property_popups),
                "pdf_metadata" => Some(&mut params.pdf_metadata),
                "pdf_single_document" => Some(&mut params.pdf_single_document),
                "dxfpolygonmode" => Some(&mut params.dxf_polygon_mode),
                "dxfimperialunits" => Some(&mut params.dxf_imperial_units),
                "dxfusepcbnewfont" => Some(&mut params.dxf_use_pcbnew_font),
                "psnegative" => Some(&mut params.ps_negative),
                "plot_black_and_white" => Some(&mut params.plot_black_and_white),
                "sketchpadsonfab" => Some(&mut params.sketch_pads_on_fab),
                "plotpadnumbers" => Some(&mut params.plot_pad_numbers),
                "hidednponfab" => Some(&mut params.hide_dnp_on_fab),
                "sketchdnponfab" => Some(&mut params.sketch_dnp_on_fab),
                "crossoutdnponfab" => Some(&mut params.crossout_dnp_on_fab),
                "subtractmaskfromsilk" => Some(&mut params.subtract_mask_from_silk),
                "mirror" => Some(&mut params.mirror),
                _ => None,
            };

            if let Some(flag) = flag {
                *flag = decode_bool(child)?;
                continue;
            }

            // The clamps keep these in range of their types.
            let int = |child, min, max| decode_int(child, min, max);

            match child.head() {
                "layerselection" => {
                    let value = single(child)?;

                    params.layer_selection = match value.as_atom().map(Atom::kind) {
                        // The format before KiCad 4 had the old copper numbering; KiCad selects
                        // the silkscreen and all copper.
                        Some(AtomKind::Number) => {
                            let mut set = LayerSet::ALL_COPPER;
                            set.insert(Layer::F_SILKS);
                            set.insert(Layer::B_SILKS);
                            set
                        }
                        _ => decode_layer_set(value, ctx)?,
                    };
                }
                "plot_on_all_layers_selection" => {
                    params.plot_on_all_layers = decode_layer_set(single(child)?, ctx)?;
                }
                "excludeedgelayer" => {
                    if !decode_bool(child)? {
                        params.plot_on_all_layers.insert(Layer::EDGE_CUTS);
                    }
                }
                "viasonmask" => params.legacy_vias_on_mask = Some(decode_bool(child)?),
                "gerberprecision" => params.gerber_precision = int(child, 5, 6)? as u8,
                "svgprecision" => params.svg_precision = int(child, 3, 6)? as u8,
                "pngdpi" => params.png_dpi = int(child, 72, 2400)? as u16,
                "outputformat" => {
                    let index = int(child, 0, 6)?;
                    params.output_format =
                        PlotFormat::ALL.get(index as usize).copied().unwrap_or_default();
                }
                "drillshape" => {
                    params.drill_marks = match int(child, 0, 2)? {
                        0 => DrillMarks::None,
                        1 => DrillMarks::Small,
                        _ => DrillMarks::Full,
                    };
                }
                "scaleselection" => params.scale_selection = int(child, 0, 4)? as u8,
                "dashed_line_dash_ratio" => {
                    params.dashed_line_dash_ratio = as_written(child.single(ctx)?);
                }
                "dashed_line_gap_ratio" => {
                    params.dashed_line_gap_ratio = as_written(child.single(ctx)?);
                }
                "outputdirectory" => params.output_directory = child.single(ctx)?,
                // HPGL is no longer supported, and the DXF mode is not kept.
                "mode" | "hpglpennumber" | "hpglpenspeed" | "hpglpenoverlay" => {
                    int(child, i64::from(i32::MIN), i64::from(i32::MAX))?;
                }
                "svguseinch" | "plotinvisibletext" => {
                    decode_bool(child)?;
                }
                // Legacy, and anything else KiCad does not know, is skipped.
                _ => {}
            }
        }

        Ok(params)
    }
}

/// Writes `(pcbplotparams ...)` as KiCad's `PCB_PLOT_PARAMS::Format` does.
impl ToSexpr for PlotParams {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let hex = |name: &str, set: LayerSet| -> Result<List, EncodeError> {
            Ok(List::named(name)?.with(Atom::symbol(format!("0x{}", set.to_hex()))?))
        };
        let int = |name: &str, value: i64| -> Result<List, EncodeError> {
            Ok(List::named(name)?.with(Atom::number(value.to_string())?))
        };

        let mut list = List::named("pcbplotparams")?
            .with(hex("layerselection", self.layer_selection)?)
            .with(hex("plot_on_all_layers_selection", self.plot_on_all_layers)?)
            .with(pair("disableapertmacros", &self.disable_aperture_macros, ctx)?)
            .with(pair("usegerberextensions", &self.use_gerber_extensions, ctx)?)
            .with(pair("usegerberattributes", &self.use_gerber_attributes, ctx)?)
            .with(pair("usegerberadvancedattributes", &self.use_gerber_advanced_attributes, ctx)?)
            .with(pair("creategerberjobfile", &self.create_gerber_job_file, ctx)?);

        if self.gerber_precision != 6 {
            list.push(int("gerberprecision", i64::from(self.gerber_precision))?);
        }

        let bools = [("pngantialias", self.png_antialias), ("plotframeref", self.plot_frame_ref)];

        list.push(pair("dashed_line_dash_ratio", &self.dashed_line_dash_ratio, ctx)?);
        list.push(pair("dashed_line_gap_ratio", &self.dashed_line_gap_ratio, ctx)?);
        list.push(int("svgprecision", i64::from(self.svg_precision))?);
        list.push(int("pngdpi", i64::from(self.png_dpi))?);

        for (name, value) in bools {
            list.push(pair(name, &value, ctx)?);
        }

        // KiCad does not keep the DXF plot mode it reads, so it always writes filled.
        list.push(int("mode", 1)?);
        list.push(pair("useauxorigin", &self.use_aux_origin, ctx)?);

        for (name, value) in [
            ("pdf_front_fp_property_popups", self.pdf_front_fp_property_popups),
            ("pdf_back_fp_property_popups", self.pdf_back_fp_property_popups),
            ("pdf_metadata", self.pdf_metadata),
            ("pdf_single_document", self.pdf_single_document),
            ("dxfpolygonmode", self.dxf_polygon_mode),
            ("dxfimperialunits", self.dxf_imperial_units),
            ("dxfusepcbnewfont", self.dxf_use_pcbnew_font),
            ("psnegative", self.ps_negative),
            ("psa4output", self.ps_a4_output),
            ("plot_black_and_white", self.plot_black_and_white),
            ("sketchpadsonfab", self.sketch_pads_on_fab),
            ("plotpadnumbers", self.plot_pad_numbers),
            ("hidednponfab", self.hide_dnp_on_fab),
            ("sketchdnponfab", self.sketch_dnp_on_fab),
            ("crossoutdnponfab", self.crossout_dnp_on_fab),
            ("subtractmaskfromsilk", self.subtract_mask_from_silk),
        ] {
            list.push(pair(name, &value, ctx)?);
        }

        let format = PlotFormat::ALL.iter().position(|&f| f == self.output_format).unwrap_or(1);
        list.push(int("outputformat", format as i64)?);
        list.push(pair("mirror", &self.mirror, ctx)?);
        let drill = match self.drill_marks {
            DrillMarks::None => 0,
            DrillMarks::Small => 1,
            DrillMarks::Full => 2,
        };
        list.push(int("drillshape", drill)?);
        list.push(int("scaleselection", i64::from(self.scale_selection))?);
        list.push(pair("outputdirectory", &self.output_directory, ctx)?);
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

    fn decode_at(src: &str, version: u32) -> PlotParams {
        PlotParams::from_sexpr(&parse(src).unwrap(), &BOARD.with_version(version)).unwrap()
    }

    #[test]
    fn round_trips() {
        let src = "(pcbplotparams (layerselection 0x00000000_00000000_55555555_5755f5ff) \
                   (plot_on_all_layers_selection 0x00000000_00000000_00000000_00000000) \
                   (disableapertmacros no) (usegerberextensions no) (usegerberattributes yes) \
                   (usegerberadvancedattributes yes) (creategerberjobfile yes) (gerberprecision 5) \
                   (dashed_line_dash_ratio 12) (dashed_line_gap_ratio 3) (svgprecision 4) (pngdpi \
                   300) (pngantialias yes) (plotframeref no) (mode 1) (useauxorigin no) \
                   (pdf_front_fp_property_popups yes) (pdf_back_fp_property_popups yes) \
                   (pdf_metadata yes) (pdf_single_document no) (dxfpolygonmode yes) \
                   (dxfimperialunits yes) (dxfusepcbnewfont yes) (psnegative no) (psa4output no) \
                   (plot_black_and_white yes) (sketchpadsonfab no) (plotpadnumbers no) \
                   (hidednponfab no) (sketchdnponfab yes) (crossoutdnponfab yes) \
                   (subtractmaskfromsilk no) (outputformat 1) (mirror no) (drillshape 1) \
                   (scaleselection 1) (outputdirectory \"\"))";
        let params = decode_at(src, BOARD_VERSION);
        assert_eq!(params.to_sexpr(&BOARD).unwrap().to_string(), src);
    }

    #[test]
    fn legacy_and_clamped() {
        // Before version 20240819, layers had their old numbers: bit 0 is front copper, 31 back
        // copper, and 44 the board outline.
        let params = decode_at(
            "(pcbplotparams (layerselection 0x0001000_80000001) (excludeedgelayer no) \
             (viasonmask yes) (svgprecision 9) (pngdpi 10) (outputformat 4.7) (drillshape -2) \
             (usegerberattributes true) (hpglpennumber 1) (somethingnew (x 1)))",
            20230121,
        );
        assert_eq!(
            params.layer_selection,
            LayerSet::of(&[Layer::F_CU, Layer::B_CU, Layer::EDGE_CUTS])
        );
        assert_eq!(params.plot_on_all_layers, LayerSet::of(&[Layer::EDGE_CUTS]));
        assert_eq!(params.legacy_vias_on_mask, Some(true));
        assert_eq!((params.svg_precision, params.png_dpi), (6, 72));
        assert_eq!((params.output_format, params.drill_marks), (PlotFormat::Pdf, DrillMarks::None));
        assert!(params.use_gerber_attributes);

        let bad = parse("(pcbplotparams (mirror maybe))").unwrap();
        assert!(PlotParams::from_sexpr(&bad, &BOARD).is_err());
    }
}
