//! Design variants of a footprint: `(variant (name "...") (dnp yes) (field ...))`.

use {
    kanga_kicad_board_item::maybe_absent_bool,
    kanga_kicad_sexpr::{Context, DecodeError, EncodeError, Entry, List, ListDecoder, pair},
    std::{cmp::Ordering, collections::BTreeMap},
};

/// The name of the base design, which is not a variant (KiCad's `GetDefaultVariantName`).
const DEFAULT_VARIANT_NAME: &str = "< Default >";

/// Compares names as KiCad's case-insensitive maps do (`wxString::CmpNoCase`).
pub(crate) fn cmp_no_case(a: &str, b: &str) -> Ordering {
    a.chars().flat_map(char::to_lowercase).cmp(b.chars().flat_map(char::to_lowercase))
}

/// How a footprint differs in one design variant (KiCad's `FOOTPRINT_VARIANT`).
///
/// The flags are the variant's own values, not differences: a variant read from a file starts
/// with the footprint's values, and only those that differ from the footprint's are written.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FootprintVariant {
    /// The variant's name. KiCad matches variant names without regard to case.
    pub name: String,

    /// Whether the footprint is not placed in this variant.
    pub dnp: bool,

    /// Whether the footprint is left out of the bill of materials in this variant.
    pub exclude_from_bom: bool,

    /// Whether the footprint is left out of simulation in this variant.
    pub exclude_from_sim: bool,

    /// Whether the footprint is left out of position files in this variant.
    pub exclude_from_pos_files: bool,

    /// Field values in this variant, by field name. Values that match the footprint's own are not
    /// written, so they are dropped when the footprint is read.
    pub fields: BTreeMap<String, String>,
}

/// What `(variant ...)` gives, before it is applied to the footprint's variants.
#[derive(Default)]
pub(crate) struct VariantEntry {
    name: String,
    dnp: Option<bool>,
    exclude_from_bom: Option<bool>,
    exclude_from_sim: Option<bool>,
    exclude_from_pos_files: Option<bool>,
    fields: Vec<(String, String)>,
}

impl VariantEntry {
    /// Reads `(variant ...)` as KiCad's `parseFootprintVariant` does.
    pub(crate) fn decode(mut d: ListDecoder<'_>, ctx: &Context) -> Result<Self, DecodeError> {
        let mut entry = Self::default();

        for item in d.entries() {
            let item = item?;
            let name = item.name();

            let flag = match name {
                "dnp" => &mut entry.dnp,
                "exclude_from_bom" => &mut entry.exclude_from_bom,
                "exclude_from_sim" => &mut entry.exclude_from_sim,
                "exclude_from_pos_files" => &mut entry.exclude_from_pos_files,
                _ => {
                    let Entry::List(mut child) = item else {
                        return Err(item.unexpected());
                    };

                    match name {
                        "name" => entry.name = child.single(ctx)?,
                        "field" => {
                            let (mut field_name, mut value) = (String::new(), String::new());

                            for part in child.children() {
                                let part = part?;

                                match part.head() {
                                    "name" => field_name = part.single(ctx)?,
                                    "value" => value = part.single(ctx)?,
                                    _ => return Err(part.unexpected()),
                                }
                            }

                            if !field_name.is_empty() {
                                entry.fields.push((field_name, value));
                            }
                        }
                        _ => return Err(child.unexpected()),
                    }

                    continue;
                }
            };

            *flag = Some(maybe_absent_bool(item, true, ctx)?);
        }

        Ok(entry)
    }

    /// Applies the entry to `variants` (kept sorted by name without regard to case), as KiCad's
    /// `FOOTPRINT::AddVariant` does: a new variant starts with `base`'s flags, and an entry for
    /// an existing variant (of any case) updates it. Entries without a name, or for the base
    /// design, are ignored.
    pub(crate) fn apply(self, variants: &mut Vec<FootprintVariant>, base: &FootprintVariant) {
        if self.name.is_empty() || cmp_no_case(&self.name, DEFAULT_VARIANT_NAME).is_eq() {
            return;
        }

        let index = match variants.binary_search_by(|v| cmp_no_case(&v.name, &self.name)) {
            Ok(index) => index,
            Err(index) => {
                let variant = FootprintVariant {
                    name: self.name.clone(),
                    fields: BTreeMap::new(),
                    ..base.clone()
                };
                variants.insert(index, variant);
                index
            }
        };

        let Some(variant) = variants.get_mut(index) else { return };

        for (value, flag) in [
            (self.dnp, &mut variant.dnp),
            (self.exclude_from_bom, &mut variant.exclude_from_bom),
            (self.exclude_from_sim, &mut variant.exclude_from_sim),
            (self.exclude_from_pos_files, &mut variant.exclude_from_pos_files),
        ] {
            if let Some(value) = value {
                *flag = value;
            }
        }

        variant.fields.extend(self.fields);
    }
}

impl FootprintVariant {
    /// Builds `(variant ...)`, with the flags that differ from `base` and the fields whose
    /// values differ from `field_value(name)`, as KiCad's footprint writer does.
    pub(crate) fn encode<'a>(
        &self,
        base: &FootprintVariant,
        field_value: impl Fn(&str) -> &'a str,
        ctx: &Context,
    ) -> Result<List, EncodeError> {
        let mut list = List::named("variant")?.with(pair("name", &self.name, ctx)?);

        for (name, value, base) in [
            ("dnp", self.dnp, base.dnp),
            ("exclude_from_bom", self.exclude_from_bom, base.exclude_from_bom),
            ("exclude_from_sim", self.exclude_from_sim, base.exclude_from_sim),
            ("exclude_from_pos_files", self.exclude_from_pos_files, base.exclude_from_pos_files),
        ] {
            if value != base {
                list.push(pair(name, &value, ctx)?);
            }
        }

        for (name, value) in &self.fields {
            if value != field_value(name) {
                list.push(
                    List::named("field")?
                        .with(pair("name", name, ctx)?)
                        .with(pair("value", value, ctx)?),
                );
            }
        }

        Ok(list)
    }
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_common::BOARD_VERSION,
        kanga_kicad_sexpr::{FileFormat, parse},
    };

    const CTX: Context = Context::for_format(FileFormat::Footprint, BOARD_VERSION);

    fn apply(src: &str, variants: &mut Vec<FootprintVariant>, base: &FootprintVariant) {
        let value = parse(src).unwrap();
        VariantEntry::decode(ListDecoder::new(&value, "variant").unwrap(), &CTX)
            .unwrap()
            .apply(variants, base);
    }

    #[test]
    fn variants() {
        let base = FootprintVariant { exclude_from_bom: true, ..Default::default() };
        let mut variants = Vec::new();

        apply(
            "(variant (name \"b\") (dnp) (field (name \"Value\") (value \"1k\")))",
            &mut variants,
            &base,
        );
        apply("(variant (name \"A\") (exclude_from_bom no))", &mut variants, &base);
        // The same variant in another case, the base design, and a nameless one.
        apply("(variant (name \"B\") (exclude_from_sim yes))", &mut variants, &base);
        apply("(variant (name \"< default >\") (dnp yes))", &mut variants, &base);
        apply("(variant (dnp yes))", &mut variants, &base);

        assert_eq!(variants.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["A", "b"]);
        let b = &variants[1];
        assert!(b.dnp && b.exclude_from_bom && b.exclude_from_sim);

        let field = |name: &str| if name == "Value" { "10k" } else { "" };
        assert_eq!(
            b.encode(&base, field, &CTX).unwrap().to_string(),
            "(variant (name \"b\") (dnp yes) (exclude_from_sim yes) (field (name \"Value\") \
             (value \"1k\")))"
        );
        assert_eq!(
            variants[0].encode(&base, field, &CTX).unwrap().to_string(),
            "(variant (name \"A\") (exclude_from_bom no))"
        );

        let bad = parse("(variant (name \"x\") (color red))").unwrap();
        assert!(VariantEntry::decode(ListDecoder::new(&bad, "variant").unwrap(), &CTX).is_err());
    }
}
