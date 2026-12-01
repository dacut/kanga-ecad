//! Hierarchical instance data and design variants.
//!
//! A sheet can be used more than once in a design, so symbols, sheets, and rule areas record
//! per-use ("instance") data keyed by the path of sheet UUIDs leading to them.

use {
    kanga_kicad_common::Uuid,
    kanga_kicad_sexpr::{
        Atom, Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr, Value, pair,
    },
    std::{collections::BTreeMap, fmt, str::FromStr},
};

/// Before this version, a variant's `in_bom` stored the opposite of its meaning.
const VARIANT_IN_BOM_FIXED_VERSION: u32 = 20260306;

/// A path of sheet UUIDs from the root, written `"/root-uuid/sheet-uuid"` (KiCad's `KIID_PATH`).
///
/// Paths are ordered as KiCad orders them: shorter paths first, then by UUIDs.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct InstancePath(pub Vec<Uuid>);

impl Ord for InstancePath {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.len().cmp(&other.0.len()).then_with(|| self.0.cmp(&other.0))
    }
}

impl PartialOrd for InstancePath {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl InstancePath {
    /// Whether the path has no steps (the root).
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Parses `/a/b/c`, ignoring empty steps, as KiCad does.
impl FromStr for InstancePath {
    type Err = kanga_kicad_common::ParseUuidError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        s.split('/')
            .filter(|step| !step.is_empty())
            .map(str::parse)
            .collect::<Result<_, _>>()
            .map(Self)
    }
}

/// `/a/b/c`, or empty for the root.
impl fmt::Display for InstancePath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for step in &self.0 {
            write!(f, "/{step}")?;
        }

        Ok(())
    }
}

impl FromSexpr for InstancePath {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let text = String::from_sexpr(value, ctx)?;
        text.parse().map_err(|e: kanga_kicad_common::ParseUuidError| {
            DecodeError::invalid(e.to_string(), value)
        })
    }
}

impl ToSexpr for InstancePath {
    fn to_sexpr(&self, _ctx: &Context) -> Result<Value, EncodeError> {
        Ok(Atom::string(self.to_string()).into())
    }
}

/// How a placed symbol maps its pins to footprint pads.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum PinMapMode {
    /// Use the library symbol's default map. `library_default`.
    #[default]
    LibraryDefault,

    /// Use the map named by [`PinMapOverride::map`]. `named_map`.
    NamedMap,

    /// Map each pin to the pad with the same number. `identity`.
    Identity,

    /// Use unit 1's choice. `delegate`.
    Delegate,
}

impl PinMapMode {
    const KEYWORDS: [(Self, &'static str); 4] = [
        (Self::LibraryDefault, "library_default"),
        (Self::NamedMap, "named_map"),
        (Self::Identity, "identity"),
        (Self::Delegate, "delegate"),
    ];

    fn keyword(self) -> &'static str {
        Self::KEYWORDS.iter().find(|(mode, _)| *mode == self).map_or("library_default", |(_, k)| k)
    }
}

/// A placed symbol's (or variant's) choice of pin map: `(pin_map_override (mode named_map)
/// (map "STD-8") (edit "1" "2"))`.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct PinMapOverride {
    /// Which map applies.
    pub mode: PinMapMode,

    /// The map's name, for [`PinMapMode::NamedMap`].
    pub map: String,

    /// Per-pin `(pin number, pad number)` edits on top of the map.
    pub edits: Vec<(String, String)>,
}

impl PinMapOverride {
    /// Whether this is the default, which is not written.
    pub fn is_default(&self) -> bool {
        self.mode == PinMapMode::LibraryDefault && self.edits.is_empty()
    }

    /// Appends `(pin_map_override ...)` to `list` unless this is the default.
    pub(crate) fn encode_into(&self, list: &mut List, ctx: &Context) -> Result<(), EncodeError> {
        if self.is_default() {
            return Ok(());
        }

        let mut override_list = List::named("pin_map_override")?
            .with(List::named("mode")?.with(Atom::symbol(self.mode.keyword())?));

        if self.mode == PinMapMode::NamedMap && !self.map.is_empty() {
            override_list.push(pair("map", &self.map, ctx)?);
        }

        for (pin, pad) in &self.edits {
            override_list
                .push(List::named("edit")?.with(pin.to_sexpr(ctx)?).with(pad.to_sexpr(ctx)?));
        }

        list.push(override_list);
        Ok(())
    }
}

impl FromSexpr for PinMapOverride {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "pin_map_override")?;
        let mut result = Self::default();

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "mode" => {
                    let mode_value = child.peek().unwrap_or(child.value());
                    let keyword: String = child.single(ctx)?;
                    result.mode = PinMapMode::KEYWORDS
                        .iter()
                        .find(|(_, k)| *k == keyword)
                        .map(|(mode, _)| *mode)
                        .ok_or_else(|| {
                            DecodeError::expected(
                                "library_default, named_map, identity, or delegate",
                                mode_value,
                            )
                        })?;
                }
                "map" => result.map = child.single(ctx)?,
                "edit" => {
                    let pin = child.next(ctx)?;
                    let pad = child.next(ctx)?;
                    child.finish()?;
                    result.edits.push((pin, pad));
                }
                _ => return Err(child.unexpected()),
            }
        }

        Ok(result)
    }
}

/// The attributes a variant can override, resolved against the item's own values.
///
/// KiCad starts each variant from its item's attributes when reading, and writes only the ones
/// that differ; a variant with no differences is not written.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Variant {
    /// Do not populate. `(dnp yes)`.
    pub dnp: bool,

    /// Excluded from simulation.
    pub exclude_from_sim: bool,

    /// Included in the bill of materials.
    pub in_bom: bool,

    /// Placed on the board. (Symbols only.)
    pub on_board: bool,

    /// Included in position files. (Symbols only.)
    pub in_pos_files: bool,

    /// Field values that differ in this variant, by field name. (Symbols and sheets.)
    pub fields: BTreeMap<String, String>,

    /// A different library symbol to use in this variant. (Symbols only.)
    pub symbol_override: Option<String>,

    /// A different pin map in this variant. (Symbols only.)
    pub pin_map_override: PinMapOverride,
}

/// The attributes of the item a variant belongs to, which its flags are compared with.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct VariantBase {
    /// The item's DNP flag.
    pub dnp: bool,

    /// The item's simulation exclusion.
    pub exclude_from_sim: bool,

    /// The item's BOM inclusion.
    pub in_bom: bool,

    /// The item's board placement (symbols; `true` otherwise).
    pub on_board: bool,

    /// The item's position-file inclusion (symbols; `true` otherwise).
    pub in_pos_files: bool,
}

/// What a variant of a given owner may contain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VariantOwner {
    Symbol,
    Sheet,
    RuleArea,
}

impl Variant {
    fn from_base(base: VariantBase) -> Self {
        Self {
            dnp: base.dnp,
            exclude_from_sim: base.exclude_from_sim,
            in_bom: base.in_bom,
            on_board: base.on_board,
            in_pos_files: base.in_pos_files,
            ..Self::default()
        }
    }

    /// Reads `(variant (name ...) ...)`, returning its name.
    pub(crate) fn decode(
        mut d: ListDecoder<'_>,
        base: VariantBase,
        owner: VariantOwner,
        ctx: &Context,
    ) -> Result<(String, Self), DecodeError> {
        let mut name = String::new();
        let mut variant = Self::from_base(base);

        for child in d.children() {
            let child = child?;

            match (child.head(), owner) {
                ("name", _) => name = child.single(ctx)?,
                ("dnp", _) => variant.dnp = child.single(ctx)?,
                ("exclude_from_sim", _) => variant.exclude_from_sim = child.single(ctx)?,

                ("in_bom", _) => {
                    let value: bool = child.single(ctx)?;

                    // Rule areas always stored it correctly; symbols and sheets stored the
                    // opposite before the fix.
                    variant.in_bom = owner == VariantOwner::RuleArea
                        || !ctx.is_before(VARIANT_IN_BOM_FIXED_VERSION);
                    variant.in_bom = if variant.in_bom { value } else { !value };
                }

                ("on_board", VariantOwner::Symbol | VariantOwner::Sheet) => {
                    variant.on_board = child.single(ctx)?;
                }
                ("in_pos_files", VariantOwner::Symbol | VariantOwner::Sheet) => {
                    variant.in_pos_files = child.single(ctx)?;
                }

                ("field", VariantOwner::Symbol | VariantOwner::Sheet) => {
                    let mut child = child;
                    let (mut field_name, mut field_value) = (String::new(), String::new());

                    for part in child.children() {
                        let part = part?;

                        match part.head() {
                            "name" => field_name = part.single(ctx)?,
                            "value" => field_value = part.single(ctx)?,
                            _ => return Err(part.unexpected()),
                        }
                    }

                    variant.fields.insert(field_name, field_value);
                }

                ("symbol_override", VariantOwner::Symbol) => {
                    variant.symbol_override = Some(child.single(ctx)?);
                }
                ("pin_map_override", VariantOwner::Symbol) => {
                    variant.pin_map_override = child.decode(ctx)?;
                }

                _ => return Err(child.unexpected()),
            }
        }

        Ok((name, variant))
    }

    /// Whether the variant differs from its item, as KiCad's `HasDifferentials` decides.
    pub fn differs_from(&self, base: VariantBase) -> bool {
        self.dnp != base.dnp
            || self.in_bom != base.in_bom
            || self.exclude_from_sim != base.exclude_from_sim
            || self.on_board != base.on_board
            || self.in_pos_files != base.in_pos_files
            || !self.fields.is_empty()
            || !self.pin_map_override.is_default()
            || self.symbol_override.is_some()
    }

    fn differs_for(&self, base: VariantBase, owner: VariantOwner) -> bool {
        match owner {
            VariantOwner::Symbol => self.differs_from(base),
            VariantOwner::Sheet => {
                self.dnp != base.dnp
                    || self.in_bom != base.in_bom
                    || self.exclude_from_sim != base.exclude_from_sim
                    || !self.fields.is_empty()
            }
            VariantOwner::RuleArea => {
                self.dnp != base.dnp
                    || self.in_bom != base.in_bom
                    || self.exclude_from_sim != base.exclude_from_sim
            }
        }
    }

    /// Writes `(variant ...)` with only the attributes that differ from `base`.
    fn encode(
        &self,
        name: &str,
        base: VariantBase,
        owner: VariantOwner,
        ctx: &Context,
    ) -> Result<List, EncodeError> {
        let mut list = List::named("variant")?.with(pair("name", name, ctx)?);

        if self.dnp != base.dnp {
            list.push(pair("dnp", &self.dnp, ctx)?);
        }

        if self.exclude_from_sim != base.exclude_from_sim {
            list.push(pair("exclude_from_sim", &self.exclude_from_sim, ctx)?);
        }

        if self.in_bom != base.in_bom {
            list.push(pair("in_bom", &self.in_bom, ctx)?);
        }

        if owner == VariantOwner::Symbol {
            if self.on_board != base.on_board {
                list.push(pair("on_board", &self.on_board, ctx)?);
            }

            if self.in_pos_files != base.in_pos_files {
                list.push(pair("in_pos_files", &self.in_pos_files, ctx)?);
            }
        }

        if owner != VariantOwner::RuleArea {
            for (field_name, value) in &self.fields {
                list.push(
                    List::named("field")?
                        .with(pair("name", field_name, ctx)?)
                        .with(pair("value", value, ctx)?),
                );
            }
        }

        if owner == VariantOwner::Symbol {
            if let Some(symbol) = &self.symbol_override {
                list.push(pair("symbol_override", symbol, ctx)?);
            }

            self.pin_map_override.encode_into(&mut list, ctx)?;
        }

        Ok(list)
    }
}

/// Writes the variants of one instance path, skipping those that do not differ.
pub(crate) fn encode_variants(
    list: &mut List,
    variants: &BTreeMap<String, Variant>,
    base: VariantBase,
    owner: VariantOwner,
    ctx: &Context,
) -> Result<(), EncodeError> {
    for (name, variant) in variants {
        if variant.differs_for(base, owner) {
            list.push(variant.encode(name, base, owner, ctx)?);
        }
    }

    Ok(())
}

/// Whether any of `variants` would be written.
pub(crate) fn any_variant_differs(
    variants: &BTreeMap<String, Variant>,
    base: VariantBase,
    owner: VariantOwner,
) -> bool {
    variants.values().any(|v| v.differs_for(base, owner))
}

/// Instance data grouped by project: `(project "name" (path ...) ...)`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProjectInstances<T> {
    /// The project's name.
    pub name: String,

    /// The instances in that project.
    pub paths: Vec<T>,
}

/// Reads `(instances (project "name" (path ...) ...) ...)` with `decode_path` for each path.
pub(crate) fn decode_projects<T>(
    mut d: ListDecoder<'_>,
    ctx: &Context,
    mut decode_path: impl FnMut(ListDecoder<'_>) -> Result<Option<T>, DecodeError>,
) -> Result<Vec<ProjectInstances<T>>, DecodeError> {
    let mut projects = Vec::new();

    for project in d.children() {
        let mut project = project?;

        if project.head() != "project" {
            return Err(project.unexpected());
        }

        let mut instances = ProjectInstances { name: project.next(ctx)?, paths: Vec::new() };

        for path in project.children() {
            let path = path?;

            if path.head() != "path" {
                return Err(path.unexpected());
            }

            if let Some(instance) = decode_path(path)? {
                instances.paths.push(instance);
            }
        }

        projects.push(instances);
    }

    Ok(projects)
}

/// Writes `(instances ...)` unless there is nothing to write.
pub(crate) fn encode_projects<T>(
    list: &mut List,
    projects: &[ProjectInstances<T>],
    ctx: &Context,
    mut encode_path: impl FnMut(&T) -> Result<Option<List>, EncodeError>,
) -> Result<(), EncodeError> {
    let mut instances = List::named("instances")?;

    for project in projects {
        let mut project_list = List::named("project")?.with(project.name.to_sexpr(ctx)?);
        let mut any = false;

        for path in &project.paths {
            if let Some(path_list) = encode_path(path)? {
                project_list.push(path_list);
                any = true;
            }
        }

        if any {
            instances.push(project_list);
        }
    }

    if instances.args().is_empty() {
        return Ok(());
    }

    list.push(instances);
    Ok(())
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_sexpr::parse};

    #[test]
    fn paths() {
        let path: InstancePath =
            "/5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e//00000000-0000-0000-0000-00005e8a3c1d"
                .parse()
                .unwrap();
        assert_eq!(path.0.len(), 2);
        assert_eq!(
            path.to_string(),
            "/5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e/00000000-0000-0000-0000-00005e8a3c1d"
        );
        assert!("/".parse::<InstancePath>().unwrap().is_empty());
        assert!("/nope".parse::<InstancePath>().is_err());
    }

    #[test]
    fn pin_map_override() {
        let ctx = Context::new(0);
        let src = "(pin_map_override (mode named_map) (map \"STD\") (edit \"1\" \"2\"))";
        let value = parse(src).unwrap();
        let decoded = PinMapOverride::from_sexpr(&value, &ctx).unwrap();
        let mut list = List::new();
        decoded.encode_into(&mut list, &ctx).unwrap();
        assert_eq!(list.items[0], value);
        assert!(PinMapOverride::default().is_default());
    }

    #[test]
    fn variants() {
        let base = VariantBase {
            dnp: false,
            exclude_from_sim: false,
            in_bom: true,
            on_board: true,
            in_pos_files: true,
        };
        let src = "(variant (name \"Lite\") (dnp yes) (in_bom no) (field (name \"Value\") (value \"10k\")))";
        let value = parse(src).unwrap();
        let current = Context::new(0);

        let (name, variant) = Variant::decode(
            ListDecoder::new(&value, "variant").unwrap(),
            base,
            VariantOwner::Symbol,
            &current,
        )
        .unwrap();
        assert_eq!(name, "Lite");
        assert!(variant.dnp && !variant.in_bom);
        assert_eq!(
            variant.encode(&name, base, VariantOwner::Symbol, &current).unwrap().to_string(),
            src
        );

        // Before the fix, `in_bom` meant "excluded from BOM".
        let old = Context::new(20260101);
        let (_, variant) = Variant::decode(
            ListDecoder::new(&value, "variant").unwrap(),
            base,
            VariantOwner::Symbol,
            &old,
        )
        .unwrap();
        assert!(variant.in_bom);

        // A variant identical to its item is not written.
        let same = Variant::from_base(base);
        assert!(!same.differs_from(base));
    }
}
