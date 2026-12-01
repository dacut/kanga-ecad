//! Groups and geometric constraints: `(group ...)` and `(constraint ...)` (KiCad's `PCB_GROUP`
//! and `PCB_CONSTRAINT`), which refer to other items by UUID.

use {
    crate::util::{decode_uuid, push_flag, push_uuid},
    kanga_kicad_common::{CustomProperties, Uuid},
    kanga_kicad_sexpr::{
        Atom, AtomKind, Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr,
        Value, pair,
    },
};

/// A group of items: `(group "name" (uuid ...) (members "uuid" ...))`.
///
/// Members are the UUIDs of other items on the same board or in the same footprint. KiCad drops
/// members it cannot find, and does not write a group left with none; the board or footprint
/// that owns the group does the same.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Group {
    /// The group's name; empty for none.
    pub name: String,

    /// The group's UUID. KiCad gives a group without one (or with one it cannot read) a random
    /// UUID when loading it.
    pub uuid: Option<Uuid>,

    /// Whether the group is locked. `(locked yes)`.
    pub locked: bool,

    /// The design block the group came from, as a library ID (`lib:name`). `(lib_id "...")`.
    pub lib_id: Option<String>,

    /// The members' UUIDs, sorted as KiCad writes them. A member whose UUID cannot be read gets a
    /// random one in KiCad, which matches nothing, so it is dropped here.
    pub members: Vec<Uuid>,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

/// Reads `(group ...)` as KiCad's `parseGROUP` does.
impl FromSexpr for Group {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "group")?;
        let mut group = Self::default();

        // A quoted name and a bare `locked`, in any order, before the first list.
        while let Some(atom) = d.peek().and_then(Value::as_atom) {
            match (atom.kind(), atom.text()) {
                (AtomKind::String, name) => group.name = name.to_owned(),
                (AtomKind::Symbol, "locked") => group.locked = true,
                _ => {
                    return Err(DecodeError::expected(
                        "group name or locked",
                        d.peek().unwrap_or(value),
                    ));
                }
            }

            d.next_value();
        }

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                // From 20200811 to 20231215, `id` was used for `uuid`.
                "uuid" | "id" => group.uuid = decode_uuid(child, ctx)?,
                "lib_id" => {
                    let lib_id: String = child.single(ctx)?;
                    group.lib_id = Some(lib_id.replace("{slash}", "/"));
                }
                "locked" => group.locked = child.single(ctx)?,
                "members" => {
                    while let Some(member) = child.next_value() {
                        let text = String::from_sexpr(member, ctx)?;

                        if let Ok(uuid) = text.parse() {
                            group.members.push(uuid);
                        }
                    }
                }
                "custom_property" => group.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        // In the order they are written.
        group.members.sort_by_cached_key(Uuid::to_string);
        Ok(group)
    }
}

/// Writes `(group ...)` as KiCad's writer does, with the members sorted.
impl ToSexpr for Group {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("group")?.with(self.name.to_sexpr(ctx)?);
        push_uuid(&mut list, self.uuid, ctx)?;
        push_flag(&mut list, "locked", self.locked, ctx)?;

        if let Some(lib_id) = &self.lib_id {
            list.push(pair("lib_id", lib_id, ctx)?);
        }

        let mut members: Vec<String> = self.members.iter().map(Uuid::to_string).collect();
        members.sort();
        list.push(
            members
                .into_iter()
                .fold(List::named("members")?, |list, member| list.with(Atom::string(member))),
        );
        self.custom_properties.encode_into(&mut list, ctx)?;
        Ok(list.into())
    }
}

/// Defines an enum of keywords, with an `Undefined` or other fallback for unknown ones.
macro_rules! keywords {
    ($(#[$meta:meta])* $name:ident, fallback $fallback:ident { $($(#[$vmeta:meta])* $variant:ident = $keyword:literal),* $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
        pub enum $name {
            $($(#[$vmeta])* $variant,)*
        }

        impl $name {
            /// The keyword written for this value.
            pub const fn keyword(self) -> &'static str {
                match self {
                    $(Self::$variant => $keyword,)*
                }
            }

            /// The value for `keyword`, or the fallback for an unknown one, as KiCad reads it.
            pub fn from_keyword(keyword: &str) -> Self {
                match keyword {
                    $($keyword => Self::$variant,)*
                    _ => Self::$fallback,
                }
            }
        }
    };
}

keywords! {
    /// What a geometric constraint requires. Unknown types are read as
    /// [`Undefined`](Self::Undefined), as in KiCad.
    ConstraintType, fallback Undefined {
        /// No known type. `undefined`.
        #[default]
        Undefined = "undefined",
        /// Two points coincide. `coincident`.
        Coincident = "coincident",
        /// A segment (or two points) is horizontal. `horizontal`.
        Horizontal = "horizontal",
        /// A segment (or two points) is vertical. `vertical`.
        Vertical = "vertical",
        /// Two segments are parallel. `parallel`.
        Parallel = "parallel",
        /// Two segments are perpendicular. `perpendicular`.
        Perpendicular = "perpendicular",
        /// Two segments lie on one line. `collinear`.
        Collinear = "collinear",
        /// Two points mirror each other about an axis. `symmetric`.
        Symmetric = "symmetric",
        /// Two segments have the same length. `equal_length`.
        EqualLength = "equal_length",
        /// Two arcs or circles have the same radius. `equal_radius`.
        EqualRadius = "equal_radius",
        /// A point lies on a segment's line. `point_on_line`.
        PointOnLine = "point_on_line",
        /// A point is a segment's midpoint. `midpoint`.
        Midpoint = "midpoint",
        /// A point stays where it is. `fixed_position`.
        FixedPosition = "fixed_position",
        /// A segment has a set length. `fixed_length`.
        FixedLength = "fixed_length",
        /// Two arcs or circles share a center. `concentric`.
        Concentric = "concentric",
        /// An arc or circle has a set radius. `fixed_radius`.
        FixedRadius = "fixed_radius",
        /// An angle between members. `angular_dimension`.
        AngularDimension = "angular_dimension",
        /// A line and a curve, or two curves, touch. `tangent`.
        Tangent = "tangent",
        /// An arc spans a set angle. `arc_angle`.
        ArcAngle = "arc_angle",
    }
}

impl ConstraintType {
    /// Whether the constraint's value is a length in millimeters (rather than an angle in
    /// degrees).
    pub const fn value_is_length(self) -> bool {
        matches!(self, Self::FixedLength | Self::FixedRadius)
    }
}

keywords! {
    /// The part of an item a constraint refers to. Unknown anchors are read as
    /// [`Whole`](Self::Whole), as in KiCad.
    ConstraintAnchor, fallback Whole {
        /// The whole item. `whole`.
        #[default]
        Whole = "whole",
        /// Its start. `start`.
        Start = "start",
        /// Its end. `end`.
        End = "end",
        /// Its midpoint. `mid`.
        Mid = "mid",
        /// Its center. `center`.
        Center = "center",
        /// Its radius. `radius`.
        Radius = "radius",
        /// One of its vertices. `vertex`.
        Vertex = "vertex",
    }
}

/// One item a constraint applies to: `(member "uuid" start)` or `(member "uuid" vertex 2)`.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ConstraintMember {
    /// The item's UUID, or `None` if it could not be read (KiCad gives it a random UUID, which
    /// matches nothing). `None` is written as the nil UUID, which reads back as `None`.
    pub item: Option<Uuid>,

    /// The part of the item.
    pub anchor: ConstraintAnchor,

    /// For [`ConstraintAnchor::Vertex`], which vertex; -1 when not given.
    pub index: i32,
}

/// A geometric constraint between items: `(constraint (type parallel) (uuid ...) (members ...))`.
///
/// Like a [`Group`], it refers to items by UUID. KiCad does not write a constraint with no
/// members, but keeps members whose items are missing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Constraint {
    /// What the constraint requires.
    pub constraint_type: ConstraintType,

    /// The constraint's UUID. KiCad gives a constraint without one (or with one it cannot read) a
    /// random UUID when loading it.
    pub uuid: Option<Uuid>,

    /// The items it applies to.
    pub members: Vec<ConstraintMember>,

    /// The value of a dimensional constraint: millimeters when
    /// [`ConstraintType::value_is_length`], otherwise degrees.
    pub value: Option<f64>,

    /// Whether the constraint drives the geometry (rather than measuring it). Written only when
    /// not, as `(driving no)`.
    pub driving: bool,

    /// User-defined key/value data.
    pub custom_properties: CustomProperties,
}

/// Reads `(constraint ...)` as KiCad's `parseCONSTRAINT` does.
impl FromSexpr for Constraint {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "constraint")?;
        let mut constraint = Self { driving: true, ..Self::default() };

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "type" => {
                    constraint.constraint_type =
                        ConstraintType::from_keyword(&child.single::<String>(ctx)?)
                }
                "uuid" => constraint.uuid = decode_uuid(child, ctx)?,
                "members" => {
                    for member in child.children() {
                        let mut member = member?;

                        if member.head() != "member" {
                            return Err(member.unexpected());
                        }

                        // The nil UUID is how a missing reference is written.
                        let item = member
                            .next::<String>(ctx)?
                            .parse()
                            .ok()
                            .filter(|uuid: &Uuid| !uuid.is_nil());
                        let anchor = ConstraintAnchor::from_keyword(&member.next::<String>(ctx)?);

                        // Only a vertex may have an index.
                        let index = if anchor == ConstraintAnchor::Vertex {
                            member.next_atom::<i32>(ctx)?.unwrap_or(-1)
                        } else {
                            -1
                        };

                        member.finish()?;
                        constraint.members.push(ConstraintMember { item, anchor, index });
                    }
                }
                "value" => constraint.value = Some(child.single(ctx)?),
                "driving" => constraint.driving = child.single(ctx)?,
                "custom_property" => constraint.custom_properties.decode_entry(child, ctx)?,
                _ => return Err(child.unexpected()),
            }
        }

        Ok(constraint)
    }
}

/// Writes `(constraint ...)` as KiCad's writer does.
impl ToSexpr for Constraint {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("constraint")?
            .with(List::named("type")?.with(Atom::symbol(self.constraint_type.keyword())?));
        push_uuid(&mut list, self.uuid, ctx)?;

        let mut members = List::named("members")?;

        for member in &self.members {
            let item = member.item.unwrap_or(Uuid::NIL);
            let mut entry = List::named("member")?
                .with(item.to_sexpr(ctx)?)
                .with(Atom::symbol(member.anchor.keyword())?);

            if member.anchor == ConstraintAnchor::Vertex {
                entry.push(member.index.to_sexpr(ctx)?);
            }

            members.push(entry);
        }

        list.push(members);

        if let Some(value) = &self.value {
            list.push(pair("value", value, ctx)?);
        }

        if !self.driving {
            list.push(pair("driving", &false, ctx)?);
        }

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
    const A: &str = "11111111-1111-1111-1111-111111111111";
    const B: &str = "22222222-2222-2222-2222-222222222222";

    #[test]
    fn groups() {
        let src = format!(
            "(group \"G\" (uuid \"{A}\") (locked yes) (lib_id \"lib:block\") (members \"{A}\" \"{B}\"))"
        );
        let group = Group::from_sexpr(&parse(&src).unwrap(), &BOARD).unwrap();
        assert_eq!(group.to_sexpr(&BOARD).unwrap().to_string(), src);

        // Legacy forms: a bare `locked`, `id`, escaped slashes, unsorted and malformed members.
        let legacy = format!(
            "(group locked \"\" (id {B}) (lib_id \"a{{slash}}b:c\") (members \"{B}\" \"x\" \"{A}\"))"
        );
        let group = Group::from_sexpr(&parse(&legacy).unwrap(), &BOARD).unwrap();
        assert!(group.locked);
        assert_eq!(group.lib_id.as_deref(), Some("a/b:c"));
        assert_eq!(group.members, [A.parse().unwrap(), B.parse().unwrap()]);
        let written = group.to_sexpr(&BOARD).unwrap();
        assert!(written.to_string().contains(&format!("(members \"{A}\" \"{B}\")")));
        assert_eq!(Group::from_sexpr(&written, &BOARD).unwrap(), group);

        assert!(Group::from_sexpr(&parse("(group name)").unwrap(), &BOARD).is_err());
        assert!(Group::from_sexpr(&parse("(group (layer \"F.Cu\"))").unwrap(), &BOARD).is_err());
    }

    #[test]
    fn constraints() {
        let src = format!(
            "(constraint (type fixed_length) (uuid \"{A}\") (members (member \"{A}\" start) (member \"{B}\" \
             vertex 2) (member \"{B}\" vertex -1)) (value 2.5) (driving no))"
        );
        let constraint = Constraint::from_sexpr(&parse(&src).unwrap(), &BOARD).unwrap();
        assert!(constraint.constraint_type.value_is_length());
        assert_eq!(constraint.members[2].index, -1);
        assert_eq!(constraint.to_sexpr(&BOARD).unwrap().to_string(), src);

        // Unknown types and anchors read as KiCad reads them; only vertices have an index.
        let odd = format!(
            "(constraint (type twisted) (members (member \"{A}\" side) (member \"{A}\" vertex)))"
        );
        let constraint = Constraint::from_sexpr(&parse(&odd).unwrap(), &BOARD).unwrap();
        assert_eq!(constraint.constraint_type, ConstraintType::Undefined);
        assert_eq!(constraint.members[0].anchor, ConstraintAnchor::Whole);
        assert_eq!(constraint.members[1].index, -1);
        assert!(constraint.driving);

        // A member that could not be read is written as the nil UUID and reads back the same.
        let malformed = "(constraint (type parallel) (members (member \"invalid\" start)))";
        let constraint = Constraint::from_sexpr(&parse(malformed).unwrap(), &BOARD).unwrap();
        assert_eq!(constraint.members[0].item, None);
        let written = constraint.to_sexpr(&BOARD).unwrap();
        assert_eq!(Constraint::from_sexpr(&written, &BOARD).unwrap(), constraint);

        let bad = format!("(constraint (members (member \"{A}\" start 2)))");
        assert!(Constraint::from_sexpr(&parse(&bad).unwrap(), &BOARD).is_err());
    }
}
