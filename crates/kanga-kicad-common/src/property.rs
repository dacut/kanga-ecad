//! Properties (KiCad's fields) and custom properties.

use {
    crate::{
        Angle, Point, TextEffects,
        util::{bool_pair, is_before, maybe_absent_bool_list, symbol},
    },
    kanga_kicad_sexpr::{
        Context, DecodeError, EncodeError, FileFormat, FromSexpr, List, ListDecoder, ToSexpr, Value,
    },
    std::collections::{BTreeMap, HashSet},
};

/// Before this version, a property value of `~` meant empty.
const TILDE_NOT_EMPTY_VERSION: u32 = 20250318;

/// How many numbered names KiCad tries for a field whose name is taken.
const RENAME_ATTEMPTS: usize = 9;

/// The names of a symbol's fields so far, to give each a name of its own as KiCad does when it
/// reads them.
#[derive(Clone, Debug, Default)]
pub struct FieldNames(HashSet<String>);

impl FieldNames {
    /// Starts with `names`, which are taken.
    pub fn new<'a>(names: impl IntoIterator<Item = &'a str>) -> Self {
        Self(names.into_iter().map(str::to_owned).collect())
    }

    /// Takes `name`, or the first of `name_1` through `name_9` that is free if it is taken. Returns
    /// the name, or `None` if there is none left, in which case KiCad drops the field.
    pub fn take(&mut self, name: String) -> Option<String> {
        let name = if self.0.contains(&name) {
            let mut others = (1..=RENAME_ATTEMPTS).map(|n| format!("{name}_{n}"));
            others.find(|other| !self.0.contains(other))?
        } else {
            name
        };

        self.0.insert(name.clone());
        Some(name)
    }
}

/// A named text value attached to a symbol, sheet, or label, such as `Reference` or `Value`:
///
/// ```text
/// (property "Reference" "R1" (at 1.27 2.54 0) (show_name no) (do_not_autoplace no)
///     (effects (font (size 1.27 1.27))))
/// ```
///
/// This is the syntax shared by every owner. Owners give some names special meaning (mandatory
/// fields such as `Reference`, library keys such as `ki_keywords`) and handle duplicates; that is
/// left to them.
#[derive(Clone, Debug, PartialEq)]
pub struct Property {
    /// The property's name.
    pub name: String,

    /// The property's text.
    pub value: String,

    /// Whether the property is private to the symbol definition (only meaningful for
    /// user-defined properties). Written as a `private` flag before the name.
    pub private: bool,

    /// Where the text is drawn.
    pub position: Point,

    /// The text's rotation.
    pub angle: Angle,

    /// Whether the text is hidden. `(hide yes)`.
    pub hidden: bool,

    /// Whether the name is drawn before the value. `(show_name yes)`.
    pub show_name: bool,

    /// Whether automatic placement leaves the text alone. `(do_not_autoplace yes)`.
    pub do_not_autoplace: bool,

    /// How the text is drawn.
    pub effects: TextEffects,

    /// User-defined key/value data. `(custom_property "key" "value")`.
    pub custom_properties: CustomProperties,
}

impl Property {
    /// Creates a visible property at the origin with default text effects.
    pub fn new(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            value: value.into(),
            private: false,
            position: Point::ORIGIN,
            angle: Angle::ZERO,
            hidden: false,
            show_name: false,
            do_not_autoplace: false,
            effects: TextEffects::default(),
            custom_properties: CustomProperties::default(),
        }
    }
}

/// Reads `(property ...)` as KiCad's `parseSchField` and `parseProperty` do.
impl FromSexpr for Property {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "property")?;
        let private = d.next_flag("private");

        let name_value = d.peek();
        let name: String = d.next(ctx)?;

        if name.is_empty() {
            return Err(DecodeError::invalid("empty property name", name_value.unwrap_or(value)));
        }

        let mut text: String = d.next(ctx)?;

        if is_before(ctx, TILDE_NOT_EMPTY_VERSION) && text == "~" {
            text.clear();
        }

        let mut property = Self::new(name, text);
        property.private = private;

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                // A legacy field number; ignored.
                "id" => {
                    child.single::<i64>(ctx)?;
                }

                "at" => {
                    property.position = Point::decode_from(&mut child, ctx)?;
                    property.angle = child.next(ctx)?;
                    child.finish()?;
                }

                "hide" => property.hidden = child.single(ctx)?,
                "show_name" => property.show_name = maybe_absent_bool_list(child, true, ctx)?,

                "do_not_autoplace" => {
                    property.do_not_autoplace = maybe_absent_bool_list(child, true, ctx)?;
                }

                "effects" => {
                    let (effects, hidden) =
                        TextEffects::decode_with_visibility(child.value(), ctx)?;
                    property.effects = effects;

                    if let Some(hidden) = hidden {
                        property.hidden = hidden;
                    }
                }

                "custom_property" => property.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(property)
    }
}

/// Writes `(property ...)`. KiCad lays properties out differently in symbol libraries (including
/// the library symbols embedded in a schematic) than in schematics, so this follows
/// [`Context::format`]: [`FileFormat::SymbolLibrary`] gives the library layout and anything else
/// the schematic layout. Fails for an empty name, which KiCad (and [`Property::from_sexpr`])
/// cannot read.
impl ToSexpr for Property {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        if self.name.is_empty() {
            return Err(EncodeError::Invalid("a property has an empty name".to_owned()));
        }

        let library = ctx.format == FileFormat::SymbolLibrary;
        let mut list = List::named("property")?;

        if self.private {
            list.push(symbol("private")?);
        }

        list.push(self.name.to_sexpr(ctx)?);
        list.push(self.value.to_sexpr(ctx)?);

        let mut at = List::named("at")?;
        self.position.encode_into(&mut at, ctx)?;

        // Libraries write the angle with `{:g}`, schematics with `FormatAngle` (`{:.10g}`).
        at.push(if library {
            self.angle.encode_with_precision(6)?
        } else {
            self.angle.to_sexpr(ctx)?
        });
        list.push(at);

        if self.hidden && !library {
            list.push(bool_pair("hide", true, ctx)?);
        }

        list.push(bool_pair("show_name", self.show_name, ctx)?);
        list.push(bool_pair("do_not_autoplace", self.do_not_autoplace, ctx)?);

        if self.hidden && library {
            list.push(bool_pair("hide", true, ctx)?);
        }

        // KiCad always writes the effects of a property: its "default formatting" test is never
        // true for fields, which allow multi-line text.
        list.push(self.effects.to_sexpr(ctx)?);
        self.custom_properties.encode_into(&mut list, ctx)?;

        Ok(list.into())
    }
}

/// User-defined key/value data on an item, written as `(custom_property "key" "value")` lists
/// in key order.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CustomProperties(pub BTreeMap<String, String>);

impl CustomProperties {
    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Reads a `(custom_property "key" "value")` child into the map. A repeated key takes its
    /// last value, as in KiCad.
    pub fn decode_entry(
        &mut self,
        mut d: ListDecoder<'_>,
        ctx: &Context,
    ) -> Result<(), DecodeError> {
        if d.head() != "custom_property" {
            return Err(DecodeError::expected("`(custom_property ...)`", d.value()));
        }

        let key = d.next(ctx)?;
        let value = d.next(ctx)?;
        d.finish()?;
        self.0.insert(key, value);
        Ok(())
    }

    /// Appends the `(custom_property ...)` lists to `list`.
    pub fn encode_into(&self, list: &mut List, ctx: &Context) -> Result<(), EncodeError> {
        for (key, value) in &self.0 {
            list.push(
                List::named("custom_property")?.with(key.to_sexpr(ctx)?).with(value.to_sexpr(ctx)?),
            );
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        crate::{HorizontalAlign, SchCoord},
        kanga_kicad_sexpr::parse,
    };

    const SCH: Context = Context::for_format(FileFormat::Schematic, crate::SCHEMATIC_VERSION);
    const LIB: Context = Context::for_format(FileFormat::SymbolLibrary, crate::SCHEMATIC_VERSION);

    fn decode(src: &str, ctx: &Context) -> Property {
        Property::from_sexpr(&parse(src).unwrap(), ctx).unwrap()
    }

    #[test]
    fn field_names() {
        let mut names = FieldNames::new(["Value"]);
        let mut take = |name: &str| names.take(name.to_owned());
        assert_eq!(take("a").as_deref(), Some("a"));
        assert_eq!(take("a_2").as_deref(), Some("a_2"));
        // The name that is taken already is skipped.
        for number in [1, 3, 4, 5, 6, 7, 8, 9] {
            assert_eq!(take("a"), Some(format!("a_{number}")));
        }
        assert_eq!(take("a"), None);
        assert_eq!(take("a_1").as_deref(), Some("a_1_1"));
        assert_eq!(take("Value").as_deref(), Some("Value_1"));
        assert_eq!(take("value").as_deref(), Some("value"));
    }

    #[test]
    fn schematic_layout() {
        let src = "(property \"Reference\" \"Q1\" (at 5.08 1.2701 0) (hide yes) (show_name no) \
                   (do_not_autoplace no) (effects (font (size 1.27 1.27)) (justify left)))";
        let property = decode(src, &SCH);
        assert_eq!(property.name, "Reference");
        assert_eq!(property.value, "Q1");
        assert_eq!(property.position, Point::new(SchCoord(50_800), SchCoord(12_701)));
        assert!(property.hidden);
        assert_eq!(property.effects.justify.horizontal, HorizontalAlign::Left);
        assert_eq!(property.to_sexpr(&SCH).unwrap(), parse(src).unwrap());
    }

    #[test]
    fn library_layout() {
        let src = "(property private \"Sim\" \"x\" (at 0 -2.54 33.3333) (show_name yes) \
                   (do_not_autoplace yes) (hide yes) (effects (font (size 1.27 1.27))) \
                   (custom_property \"a\" \"1\") (custom_property \"b\" \"2\"))";
        let property = decode(src, &LIB);
        assert!(property.private && property.show_name && property.do_not_autoplace);
        assert_eq!(property.custom_properties.0.len(), 2);
        assert_eq!(property.to_sexpr(&LIB).unwrap(), parse(src).unwrap());

        // The same property in a schematic puts `hide` first and keeps ten digits of angle.
        let mut property = property;
        property.angle = Angle(100.0 / 3.0);
        assert_eq!(
            property.to_sexpr(&SCH).unwrap().to_string(),
            "(property private \"Sim\" \"x\" (at 0 -2.54 33.33333333) (hide yes) (show_name yes) \
             (do_not_autoplace yes) (effects (font (size 1.27 1.27))) (custom_property \"a\" \
             \"1\") (custom_property \"b\" \"2\"))"
        );
    }

    #[test]
    fn legacy_forms() {
        let old = Context::for_format(FileFormat::Schematic, 20231120);
        let src = "(property \"Value\" \"~\" (id 1) (at 0 0 90) (show_name) \
                   (effects (font (size 1.27 1.27)) hide))";
        let property = decode(src, &old);
        assert_eq!(property.value, "");
        assert!(property.hidden && property.show_name);
        assert_eq!(property.angle, Angle(90.0));

        // `~` is literal in current files.
        assert_eq!(decode(src, &SCH).value, "~");

        // Defaults when optional parts are missing.
        let minimal = decode("(property \"Footprint\" \"\" (at 0 0 0))", &SCH);
        assert_eq!(minimal, Property::new("Footprint", ""));
    }

    #[test]
    fn quoted_private_is_a_name() {
        let property = decode("(property \"private\" \"v\" (at 0 0 0))", &SCH);
        assert!(!property.private);
        assert_eq!(property.name, "private");
    }

    #[test]
    fn errors() {
        let bad = |src: &str| Property::from_sexpr(&parse(src).unwrap(), &SCH).is_err();
        assert!(bad("(property \"\" \"v\")"));
        assert!(bad("(property \"n\")"));
        assert!(bad("(property \"n\" \"v\" (at 0 0))"));
        assert!(bad("(property \"n\" \"v\" (hide))"));
        assert!(bad("(property \"n\" \"v\" (layer F.Cu))"));
        assert!(bad("(property \"n\" \"v\" (custom_property \"k\"))"));

        // What cannot be read is not written either.
        let unnamed = Property::new("", "v");
        assert!(matches!(unnamed.to_sexpr(&SCH), Err(EncodeError::Invalid(_))));
    }
}
