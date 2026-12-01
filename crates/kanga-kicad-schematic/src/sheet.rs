//! Hierarchical sheets.

use {
    crate::{
        LabelShape,
        instance::{
            InstancePath, ProjectInstances, Variant, VariantBase, VariantOwner, decode_projects,
            encode_projects, encode_variants,
        },
    },
    kanga_kicad_common::{
        Color, CustomProperties, Point, Property, SchCoord, Stroke, TextEffects, Uuid,
    },
    kanga_kicad_sexpr::{
        Atom, Context, DecodeError, EncodeError, Entry, FromSexpr, List, ListDecoder, ToSexpr,
        Value, pair,
    },
    std::collections::BTreeMap,
};

/// The sheet's name field.
pub const SHEET_NAME_FIELD: &str = "Sheetname";

/// The sheet's file name field.
pub const SHEET_FILE_FIELD: &str = "Sheetfile";

/// An optional field whose text is appended to the references of the sheet's symbols. KiCad
/// does not write it when empty.
pub const SHEET_REF_SUFFIX_FIELD: &str = "Sheet reference suffix";

/// The side of a sheet a pin is on.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum SheetSide {
    /// The left side (written as 180°).
    #[default]
    Left,

    /// The right side (0°).
    Right,

    /// The top (90°).
    Top,

    /// The bottom (270°).
    Bottom,
}

impl SheetSide {
    fn degrees(self) -> i32 {
        match self {
            Self::Right => 0,
            Self::Top => 90,
            Self::Left => 180,
            Self::Bottom => 270,
        }
    }
}

/// A connection point on a sheet, linked to a hierarchical label inside it:
/// `(pin "SDA" bidirectional (at 50 25 180) (uuid ...) (effects ...))`.
#[derive(Clone, Debug, PartialEq)]
pub struct SheetPin {
    /// The name, matching a hierarchical label in the sheet.
    pub name: String,

    /// The electrical shape: input, output, bidirectional, tri-state, or passive.
    pub shape: LabelShape,

    /// The position, on the sheet's border.
    pub position: Point,

    /// The side of the sheet.
    pub side: SheetSide,

    /// The pin's UUID.
    pub uuid: Uuid,

    /// How the name is drawn.
    pub effects: TextEffects,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl FromSexpr for SheetPin {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "pin")?;
        let name = d.next(ctx)?;
        let shape_value = d.peek().unwrap_or(value);
        let shape: LabelShape = d.next(ctx)?;

        if !shape.is_electrical() {
            return Err(DecodeError::expected(
                "input, output, bidirectional, tri_state, or passive",
                shape_value,
            ));
        }

        let mut pin = Self {
            name,
            shape,
            position: Point::ORIGIN,
            side: SheetSide::Left,
            uuid: Uuid::NIL,
            effects: TextEffects::default(),
            custom_properties: CustomProperties::default(),
        };

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "at" => {
                    pin.position = Point::decode_from(&mut child, ctx)?;
                    let angle_value = child.peek().unwrap_or(child.value());
                    let angle: f64 = child.next(ctx)?;

                    // KiCad compares the angle exactly.
                    pin.side = match angle {
                        0.0 => SheetSide::Right,
                        90.0 => SheetSide::Top,
                        180.0 => SheetSide::Left,
                        270.0 => SheetSide::Bottom,
                        _ => return Err(DecodeError::expected("0, 90, 180, or 270", angle_value)),
                    };

                    child.finish()?;
                }
                "effects" => pin.effects = child.decode(ctx)?,
                "uuid" => pin.uuid = child.single(ctx)?,
                "custom_property" => pin.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(pin)
    }
}

impl ToSexpr for SheetPin {
    /// Fails for a shape that only directive labels have, which a sheet pin cannot be read with.
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        if !self.shape.is_electrical() {
            return Err(EncodeError::Invalid(format!(
                "sheet pin {:?} has a shape only directive labels have ({:?})",
                self.name, self.shape
            )));
        }

        let mut at = List::named("at")?;
        self.position.encode_into(&mut at, ctx)?;
        at.push(Atom::from(self.side.degrees()));

        let mut list = List::named("pin")?
            .with(self.name.to_sexpr(ctx)?)
            .with(self.shape.to_sexpr(ctx)?)
            .with(at)
            .with(pair("uuid", &self.uuid, ctx)?)
            .with(self.effects.to_sexpr(ctx)?);
        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

/// One use of a sheet in the hierarchy: `(path "/root" (page "2") ...)`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SheetInstance {
    /// The path of sheets leading to this use.
    pub path: InstancePath,

    /// The page number in this use.
    pub page: String,

    /// Variants, by name.
    pub variants: BTreeMap<String, Variant>,
}

/// KiCad removes whitespace from page numbers and uses `#` for an empty one.
pub(crate) fn normalize_page(page: String) -> String {
    let page: String = page.chars().filter(|c| !matches!(c, '\r' | '\n' | '\t' | ' ')).collect();
    if page.is_empty() { "#".to_owned() } else { page }
}

/// A box on a sheet standing for a subsheet:
///
/// ```text
/// (sheet (at 50 25) (size 30 20) ... (uuid ...)
///     (property "Sheetname" "Power" ...) (property "Sheetfile" "power.kicad_sch" ...)
///     (pin ...) (instances ...))
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    /// The top-left corner.
    pub position: Point,

    /// The width and height.
    pub size: Point,

    /// Excluded from simulation.
    pub exclude_from_sim: bool,

    /// Included in the bill of materials.
    pub in_bom: bool,

    /// Placed on the board.
    pub on_board: bool,

    /// Do not populate.
    pub dnp: bool,

    /// Locked against editing.
    pub locked: bool,

    /// Whether the fields were placed automatically.
    pub fields_autoplaced: bool,

    /// The border width; zero for the default.
    pub border_width: SchCoord,

    /// The border color, or `None` for the default.
    pub border_color: Option<Color>,

    /// The background color, or `None` for the default.
    pub background_color: Option<Color>,

    /// The sheet's UUID.
    pub uuid: Uuid,

    /// The fields, including the [name](SHEET_NAME_FIELD) and [file](SHEET_FILE_FIELD).
    pub properties: Vec<Property>,

    /// The pins.
    pub pins: Vec<SheetPin>,

    /// Uses of this sheet in the hierarchy, by project.
    pub instances: Vec<ProjectInstances<SheetInstance>>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl Sheet {
    /// The sheet's name.
    pub fn name(&self) -> Option<&str> {
        self.properties.iter().find(|p| p.name == SHEET_NAME_FIELD).map(|p| p.value.as_str())
    }

    /// The subsheet's file name.
    pub fn file_name(&self) -> Option<&str> {
        self.properties.iter().find(|p| p.name == SHEET_FILE_FIELD).map(|p| p.value.as_str())
    }

    fn variant_base(&self) -> VariantBase {
        VariantBase {
            dnp: self.dnp,
            exclude_from_sim: self.exclude_from_sim,
            in_bom: self.in_bom,
            on_board: self.on_board,
            in_pos_files: false,
        }
    }
}

/// Reads `(sheet ...)` as KiCad's `parseSheet` does.
impl FromSexpr for Sheet {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "sheet")?;
        let mut sheet = Self {
            position: Point::ORIGIN,
            size: Point::ORIGIN,
            exclude_from_sim: false,
            in_bom: true,
            on_board: true,
            dnp: false,
            locked: false,
            fields_autoplaced: false,
            border_width: SchCoord::ZERO,
            border_color: None,
            background_color: None,
            uuid: Uuid::NIL,
            properties: Vec::new(),
            pins: Vec::new(),
            instances: Vec::new(),
            custom_properties: CustomProperties::default(),
        };

        let mut instances = Vec::new();

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "at" => {
                    sheet.position = Point::decode_from(&mut child, ctx)?;
                    child.finish()?;
                }
                "size" => {
                    sheet.size = Point::decode_from(&mut child, ctx)?;
                    child.finish()?;
                }
                "exclude_from_sim" => sheet.exclude_from_sim = child.single(ctx)?,
                "in_bom" => sheet.in_bom = child.single(ctx)?,
                "on_board" => sheet.on_board = child.single(ctx)?,
                "dnp" => sheet.dnp = child.single(ctx)?,
                "locked" => sheet.locked = child.single(ctx)?,
                "fields_autoplaced" => {
                    sheet.fields_autoplaced |= Entry::List(child).bool_or(true, ctx)?
                }

                // Only the stroke's width and color, and the fill's color, apply to a sheet.
                "stroke" => {
                    let mut stroke = Stroke { width: SchCoord::from_mils(6), ..Stroke::default() };
                    stroke.update_from(child.value(), ctx)?;
                    sheet.border_width = stroke.width;
                    sheet.border_color = stroke.color;
                }
                "fill" => {
                    sheet.background_color = child.decode::<kanga_kicad_common::Fill>(ctx)?.color
                }

                "uuid" => sheet.uuid = child.single(ctx)?,

                "property" => {
                    let mut property: Property = child.decode(ctx)?;

                    if property.name.eq_ignore_ascii_case(SHEET_NAME_FIELD)
                        || property.name.eq_ignore_ascii_case("Sheet name")
                    {
                        property.name = SHEET_NAME_FIELD.to_owned();
                    } else if property.name.eq_ignore_ascii_case(SHEET_FILE_FIELD)
                        || property.name.eq_ignore_ascii_case("Sheet file")
                    {
                        // File names are stored with forward slashes.
                        property.name = SHEET_FILE_FIELD.to_owned();
                        property.value = property.value.replace('\\', "/");
                    } else if property.name.eq_ignore_ascii_case(SHEET_REF_SUFFIX_FIELD) {
                        property.name = SHEET_REF_SUFFIX_FIELD.to_owned();
                    }

                    sheet.properties.push(property);
                }

                "pin" => sheet.pins.push(child.decode(ctx)?),

                // Read after the rest, below.
                "instances" => instances.push(child),

                "custom_property" => sheet.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        // Instances are read last, so that their variants are compared with the item's final
        // attributes wherever the list is.
        for child in instances {
            let base = sheet.variant_base();
            let projects = decode_projects(child, ctx, |mut path| {
                let mut instance =
                    SheetInstance { path: path.next(ctx)?, ..SheetInstance::default() };

                for part in path.children() {
                    let part = part?;

                    match part.head() {
                        "page" => instance.page = normalize_page(part.single(ctx)?),
                        "variant" => {
                            let (name, variant) =
                                Variant::decode(part, base, VariantOwner::Sheet, ctx)?;
                            instance.variants.insert(name, variant);
                        }
                        _ => return Err(part.unexpected()),
                    }
                }

                Ok(Some(instance))
            })?;
            sheet.instances.extend(projects);
        }

        if sheet.name().is_none() {
            return Err(d.missing("a sheet name property"));
        }

        if sheet.file_name().is_none() {
            return Err(d.missing("a sheet file property"));
        }

        Ok(sheet)
    }
}

/// Writes `(sheet ...)` as KiCad's `saveSheet` does. A sheet without its name or file property
/// is an error, as it could not be read back.
impl ToSexpr for Sheet {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        if self.name().is_none() || self.file_name().is_none() {
            return Err(EncodeError::Invalid(format!(
                "a sheet needs {SHEET_NAME_FIELD:?} and {SHEET_FILE_FIELD:?} properties"
            )));
        }

        let mut at = List::named("at")?;
        self.position.encode_into(&mut at, ctx)?;
        let mut size = List::named("size")?;
        self.size.encode_into(&mut size, ctx)?;

        let mut list = List::named("sheet")?
            .with(at)
            .with(size)
            .with(pair("exclude_from_sim", &self.exclude_from_sim, ctx)?)
            .with(pair("in_bom", &self.in_bom, ctx)?)
            .with(pair("on_board", &self.on_board, ctx)?)
            .with(pair("dnp", &self.dnp, ctx)?);

        if self.locked {
            list.push(pair("locked", &true, ctx)?);
        }

        if self.fields_autoplaced {
            list.push(pair("fields_autoplaced", &true, ctx)?);
        }

        // KiCad always writes the border as solid.
        let stroke = Stroke {
            width: self.border_width,
            style: kanga_kicad_common::LineStyle::Solid,
            color: self.border_color,
        };
        list.push(stroke.to_sexpr(ctx)?);
        list.push(
            List::named("fill")?
                .with(self.background_color.unwrap_or(Color::UNSPECIFIED).to_sexpr(ctx)?),
        );
        list.push(pair("uuid", &self.uuid, ctx)?);

        for property in &self.properties {
            if property.name == SHEET_REF_SUFFIX_FIELD && property.value.is_empty() {
                continue;
            }

            list.push(property.to_sexpr(ctx)?);
        }

        for pin in &self.pins {
            list.push(pin.to_sexpr(ctx)?);
        }

        let base = self.variant_base();
        encode_projects(&mut list, &self.instances, ctx, |instance| {
            let mut path = List::named("path")?.with(instance.path.to_sexpr(ctx)?).with(pair(
                "page",
                &instance.page,
                ctx,
            )?);
            encode_variants(&mut path, &instance.variants, base, VariantOwner::Sheet, ctx)?;
            Ok(Some(path))
        })?;

        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_sexpr::{FileFormat, parse},
    };

    const CTX: Context =
        Context::for_format(FileFormat::Schematic, kanga_kicad_common::SCHEMATIC_VERSION);

    #[test]
    fn round_trip() {
        let src = r#"(sheet (at 50 25) (size 30 20) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no)
            (fields_autoplaced yes) (stroke (width 0.1524) (type solid)) (fill (color 0 0 0 0))
            (uuid "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e")
            (property "Sheetname" "Power" (at 50 24 0) (show_name no) (do_not_autoplace no) (effects (font (size 1.27 1.27)) (justify left bottom)))
            (property "Sheetfile" "power.kicad_sch" (at 50 46 0) (show_name no) (do_not_autoplace no) (effects (font (size 1.27 1.27)) (justify left top)))
            (pin "VIN" input (at 50 30 180) (uuid "00000000-0000-0000-0000-000000000001") (effects (font (size 1.27 1.27)) (justify left)))
            (instances (project "demo" (path "/5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e" (page "2")))))"#;
        let value = parse(src).unwrap();
        let sheet = Sheet::from_sexpr(&value, &CTX).unwrap();
        assert_eq!(sheet.name(), Some("Power"));
        assert_eq!(sheet.pins[0].side, SheetSide::Left);
        assert_eq!(sheet.to_sexpr(&CTX).unwrap(), value);

        for field in [SHEET_NAME_FIELD, SHEET_FILE_FIELD] {
            let mut bad = sheet.clone();
            bad.properties.retain(|p| p.name != field);
            assert!(matches!(bad.to_sexpr(&CTX), Err(EncodeError::Invalid(_))), "{field}");
        }
    }

    #[test]
    fn directive_shapes_are_not_written_for_sheet_pins() {
        let src = r#"(pin "CLK" input (at 50 30 180) (uuid "00000000-0000-0000-0000-000000000001")
            (effects (font (size 1.27 1.27)) (justify left)))"#;
        let mut pin = SheetPin::from_sexpr(&parse(src).unwrap(), &CTX).unwrap();
        assert!(pin.to_sexpr(&CTX).is_ok());

        pin.shape = LabelShape::Round;
        assert!(matches!(pin.to_sexpr(&CTX), Err(EncodeError::Invalid(_))));
    }

    #[test]
    fn legacy_names_and_pages() {
        let src = r#"(sheet (at 0 0) (size 1 1)
            (property "Sheet name" "A" (at 0 0 0) (effects (font (size 1.27 1.27))))
            (property "Sheet file" "sub\\a.kicad_sch" (at 0 0 0) (effects (font (size 1.27 1.27))))
            (instances (project "p" (path "/" (page " 1 a")) (path "/" (page "")))))"#;
        let sheet = Sheet::from_sexpr(&parse(src).unwrap(), &CTX).unwrap();
        assert_eq!(sheet.file_name(), Some("sub/a.kicad_sch"));
        let pages: Vec<_> = sheet.instances[0].paths.iter().map(|p| p.page.as_str()).collect();
        assert_eq!(pages, ["1a", "#"]);
    }

    #[test]
    fn required_fields() {
        let src =
            r#"(sheet (property "Sheetname" "A" (at 0 0 0) (effects (font (size 1.27 1.27)))))"#;
        assert!(Sheet::from_sexpr(&parse(src).unwrap(), &CTX).is_err());
    }
}
