//! Groups, net chains, bus aliases, and sheet-level instance records.

use {
    crate::{instance::InstancePath, sheet::normalize_page},
    kanga_kicad_common::{Color, CustomProperties, Uuid},
    kanga_kicad_sexpr::{
        AtomKind, Context, DecodeError, EncodeError, Entry, FromSexpr, List, ListDecoder, ToSexpr,
        Value, pair,
    },
    std::collections::BTreeSet,
};

/// A named group of items: `(group "name" (uuid ...) (members "uuid" ...))`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Group {
    /// The group's name; may be empty.
    pub name: String,

    /// The group's UUID.
    pub uuid: Uuid,

    /// Locked against editing.
    pub locked: bool,

    /// The design block the group came from, if any.
    pub lib_id: Option<String>,

    /// The UUIDs of the member items. Written sorted; an empty group is not written.
    pub members: Vec<Uuid>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

impl FromSexpr for Group {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "group")?;
        let mut group = Self::default();

        // The name, if any, must be quoted.
        if let Some(name) = d.peek().and_then(Value::as_atom) {
            if name.kind() != AtomKind::String {
                return Err(DecodeError::expected(
                    "a quoted group name",
                    d.peek().unwrap_or(value),
                ));
            }

            group.name = name.text().to_owned();
            d.next_value();
        }

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "uuid" => group.uuid = child.single(ctx)?,
                "locked" => group.locked = child.single(ctx)?,
                "lib_id" => {
                    group.lib_id = Some(child.single::<String>(ctx)?.replace("{slash}", "/"))
                }
                "members" => {
                    while let Some(member) = child.next_value() {
                        group.members.push(Uuid::from_sexpr(member, ctx)?);
                    }
                }
                "custom_property" => group.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(group)
    }
}

/// Writes the group as KiCad's `saveGroup` does, with members sorted.
impl ToSexpr for Group {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("group")?
            .with(self.name.to_sexpr(ctx)?)
            .with(pair("uuid", &self.uuid, ctx)?);

        if self.locked {
            list.push(pair("locked", &true, ctx)?);
        }

        if let Some(lib_id) = &self.lib_id {
            list.push(pair("lib_id", lib_id, ctx)?);
        }

        let mut members: Vec<String> = self.members.iter().map(Uuid::to_string).collect();
        members.sort();

        let mut members_list = List::named("members")?;
        for member in &members {
            members_list.push(member.to_sexpr(ctx)?);
        }
        list.push(members_list);

        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

/// A chain of nets between two pins, constrained together:
/// `(net_chain "CLK" (from "U1" "3") (to "J1" "1") (nets "CLK_A" "CLK_B"))`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NetChain {
    /// The chain's name.
    pub name: String,

    /// The reference and pin number at one end.
    pub from: (String, String),

    /// The reference and pin number at the other end.
    pub to: (String, String),

    /// The chain's net class, if any.
    pub net_class: String,

    /// The chain's color, or `None` for the default.
    pub color: Option<Color>,

    /// The nets in the chain.
    pub nets: BTreeSet<String>,
}

impl NetChain {
    /// KiCad writes a chain only when both ends are known.
    pub fn is_complete(&self) -> bool {
        !self.from.0.is_empty() && !self.to.0.is_empty()
    }
}

impl FromSexpr for NetChain {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "net_chain")?;
        let mut chain = Self { name: d.next(ctx)?, ..Self::default() };

        // KiCad skips anything it does not recognize here, for forward compatibility.
        for entry in d.entries() {
            let Entry::List(mut child) = entry? else { continue };

            match child.head() {
                "from" => {
                    chain.from = (child.next(ctx)?, child.next(ctx)?);
                }
                "to" => {
                    chain.to = (child.next(ctx)?, child.next(ctx)?);
                }
                "net_class" => chain.net_class = child.next(ctx)?,
                "color" => {
                    let color: Color = child.decode(ctx)?;
                    chain.color = (!color.is_unspecified()).then_some(color);
                }
                "nets" => {
                    while let Some(net) = child.next_value() {
                        chain.nets.insert(String::from_sexpr(net, ctx)?);
                    }
                }
                _ => {}
            }
        }

        Ok(chain)
    }
}

impl ToSexpr for NetChain {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("net_chain")?
            .with(self.name.to_sexpr(ctx)?)
            .with(
                List::named("from")?
                    .with(self.from.0.to_sexpr(ctx)?)
                    .with(self.from.1.to_sexpr(ctx)?),
            )
            .with(List::named("to")?.with(self.to.0.to_sexpr(ctx)?).with(self.to.1.to_sexpr(ctx)?));

        if !self.net_class.is_empty() {
            list.push(pair("net_class", &self.net_class, ctx)?);
        }

        if let Some(color) = &self.color {
            list.push(color.to_sexpr(ctx)?);
        }

        if !self.nets.is_empty() {
            let mut nets = List::named("nets")?;
            for net in &self.nets {
                nets.push(net.to_sexpr(ctx)?);
            }
            list.push(nets);
        }

        Ok(list.into())
    }
}

/// A named set of bus members: `(bus_alias "DATA" (members "D0" "D1"))`.
///
/// KiCad now keeps bus aliases in the project file and no longer writes them to schematics;
/// they are written back here so that they are not lost.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct BusAlias {
    /// The alias's name.
    pub name: String,

    /// The member signals.
    pub members: Vec<String>,
}

impl FromSexpr for BusAlias {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "bus_alias")?;
        let mut alias = Self { name: d.next(ctx)?, members: Vec::new() };
        let mut members = ListDecoder::new(
            d.next_value().ok_or_else(|| d.missing("`(members ...)`"))?,
            "members",
        )?;

        while let Some(member) = members.next_value() {
            alias.members.push(String::from_sexpr(member, ctx)?);
        }

        d.finish()?;
        Ok(alias)
    }
}

impl ToSexpr for BusAlias {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut members = List::named("members")?;
        for member in &self.members {
            members.push(member.to_sexpr(ctx)?);
        }

        Ok(List::named("bus_alias")?.with(self.name.to_sexpr(ctx)?).with(members).into())
    }
}

/// A page number for a sheet path, in the root schematic's `(sheet_instances ...)`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PageInstance {
    /// The path; empty for the root sheet (written `"/"`).
    pub path: InstancePath,

    /// The page number.
    pub page: String,
}

impl FromSexpr for PageInstance {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "path")?;
        let mut instance = Self { path: d.next(ctx)?, page: String::new() };

        for child in d.children() {
            let child = child?;

            match child.head() {
                "page" => instance.page = normalize_page(child.single(ctx)?),
                _ => return Err(child.unexpected()),
            }
        }

        Ok(instance)
    }
}

impl ToSexpr for PageInstance {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let path = if self.path.is_empty() { "/".to_owned() } else { self.path.to_string() };
        Ok(List::named("path")?
            .with(path.to_sexpr(ctx)?)
            .with(pair("page", &self.page, ctx)?)
            .into())
    }
}

/// A symbol's per-use data in the legacy root `(symbol_instances ...)` list, from schematics
/// before KiCad moved it into each symbol (format `20221002`).
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LegacySymbolInstance {
    /// The path to the symbol, ending with its UUID.
    pub path: InstancePath,

    /// The reference designator.
    pub reference: String,

    /// The unit.
    pub unit: i32,

    /// The value, if recorded.
    pub value: Option<String>,

    /// The footprint, if recorded.
    pub footprint: Option<String>,
}

impl FromSexpr for LegacySymbolInstance {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "path")?;
        let mut instance = Self { path: d.next(ctx)?, unit: 1, ..Self::default() };
        let tilde = |text: String| {
            if ctx.is_before(20250318) && text == "~" { String::new() } else { text }
        };

        for child in d.children() {
            let child = child?;

            match child.head() {
                "reference" => instance.reference = child.single(ctx)?,
                "unit" => instance.unit = child.single(ctx)?,
                "value" => instance.value = Some(tilde(child.single(ctx)?)),
                "footprint" => instance.footprint = Some(tilde(child.single(ctx)?)),
                _ => return Err(child.unexpected()),
            }
        }

        Ok(instance)
    }
}

impl ToSexpr for LegacySymbolInstance {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("path")?
            .with(self.path.to_sexpr(ctx)?)
            .with(pair("reference", &self.reference, ctx)?)
            .with(pair("unit", &self.unit, ctx)?);

        if let Some(value) = &self.value {
            list.push(pair("value", value, ctx)?);
        }

        if let Some(footprint) = &self.footprint {
            list.push(pair("footprint", footprint, ctx)?);
        }

        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_sexpr::parse};

    const CTX: Context = Context::new(0);

    fn round_trip<T: FromSexpr + ToSexpr>(src: &str) -> T {
        let value = parse(src).unwrap();
        let decoded = T::from_sexpr(&value, &CTX).unwrap();
        assert_eq!(decoded.to_sexpr(&CTX).unwrap(), value, "{src}");
        decoded
    }

    #[test]
    fn round_trips() {
        let group: Group = round_trip(
            "(group \"G\" (uuid \"5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e\") (locked yes) (members \"00000000-0000-0000-0000-000000000001\" \"00000000-0000-0000-0000-000000000002\"))",
        );
        assert_eq!(group.members.len(), 2);

        let chain: NetChain = round_trip(
            "(net_chain \"CLK\" (from \"U1\" \"3\") (to \"J1\" \"1\") (net_class \"Fast\") (nets \"A\" \"B\"))",
        );
        assert!(chain.is_complete());

        round_trip::<BusAlias>("(bus_alias \"DATA\" (members \"D0\" \"D1\"))");
        round_trip::<PageInstance>("(path \"/\" (page \"1\"))");
        round_trip::<LegacySymbolInstance>(
            "(path \"/5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e\" (reference \"R1\") (unit 1) (value \"1k\") (footprint \"\"))",
        );
    }

    #[test]
    fn net_chain_skips_unknown_parts() {
        let chain = NetChain::from_sexpr(
            &parse("(net_chain \"X\" (future 1 2) (from \"A\" \"1\"))").unwrap(),
            &CTX,
        )
        .unwrap();
        assert_eq!(chain.from.0, "A");
        assert!(!chain.is_complete());
    }

    #[test]
    fn unquoted_group_name_is_rejected() {
        assert!(
            Group::from_sexpr(
                &parse("(group G (uuid \"5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e\"))").unwrap(),
                &CTX
            )
            .is_err()
        );
    }
}
