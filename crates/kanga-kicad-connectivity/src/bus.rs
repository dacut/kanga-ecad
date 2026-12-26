//! Buses, parsed as KiCad's `SCH_CONNECTIVITY::BUS_SCHEMA::Parse` does: vectors (`D[0..7]`), groups
//! (`I2C{SDA SCL}`), and aliases.

use {
    crate::names::{Name, escaped_name, joined_name},
    kanga_kicad_common::{Budget, Loan, OverBudget},
    kanga_kicad_net_name::{
        GroupBus, MAX_MEMBER_BYTES, MAX_MEMBERS, escape_net_name, escaped_len, parse_group,
        parse_vector,
    },
    kanga_kicad_symbol::{find_unescaped_brace, unescape},
    std::{
        collections::{BTreeMap, BTreeSet},
        rc::Rc,
    },
};

/// The most aliases and members a bus's text may be expanded through, counting aliases that
/// stand for nothing.
const MAX_STEPS: usize = 4 * MAX_MEMBERS;

/// The deepest aliases may nest.
const MAX_DEPTH: usize = 64;

/// Bus aliases: a name (without spaces around it) and the members it stands for.
pub(crate) struct BusAliases<'a> {
    by_name: BTreeMap<&'a str, &'a [String]>,
    _loan: Loan<'a>,
}

impl<'a> BusAliases<'a> {
    pub fn new(
        aliases: &'a BTreeMap<String, Vec<String>>,
        budget: &'a Budget,
    ) -> Result<Self, OverBudget> {
        let entry = 2 * size_of::<(&str, &[String])>();
        let _loan = budget.lend(aliases.len().saturating_mul(entry))?;
        let by_name = aliases.iter().map(|(k, v)| (k.trim(), v.as_slice())).collect();
        Ok(Self { by_name, _loan })
    }
}

/// The shape of a bus.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Shape {
    /// A range, such as `D[0..3]`, whose members align by position.
    Vector,

    /// A list, such as `I2C{SDA SCL}`, whose members align by name.
    Group,
}

/// One member net of a bus.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Leaf {
    /// The name with all group prefixes, such as `I2C.SDA`.
    pub name: Name,

    /// The name without group prefixes, such as `SDA`.
    pub local_name: Name,

    /// The prefixes of the inner named groups (not the outermost).
    pub group_path: Rc<[Name]>,
}

/// A parsed bus (KiCad's `BUS_SCHEMA`), with names escaped for nets.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct BusSchema {
    pub shape: Shape,

    /// The prefix, such as `D` or `I2C`; empty for an unnamed group.
    pub prefix: String,

    /// For a named group, where the prefix ends in the escaped text, in characters.
    pub prefix_end: usize,

    /// The member nets, in order, with nested buses flattened.
    pub leaves: Vec<Leaf>,
}

impl BusSchema {
    /// Parses bus text (escaped for nets), or `None` for a name that is not a bus, text that is
    /// malformed, or an alias that refers to itself. Its members are charged to `budget`, without
    /// which there is no bus either.
    pub fn parse(text: &str, aliases: &BusAliases<'_>, budget: &Budget) -> Option<Self> {
        let mut parser = Parser {
            aliases,
            active: BTreeSet::new(),
            steps: 0,
            bytes: 0,
            budget,
            schema: BusSchema {
                shape: Shape::Group,
                prefix: String::new(),
                prefix_end: 0,
                leaves: Vec::new(),
            },
        };

        parser.expand(text, "", &Rc::default(), true).then_some(parser.schema)
    }

    /// Whether this bus has every member `other` has, and more (by name).
    pub fn strictly_contains(&self, other: &Self) -> bool {
        let mine: BTreeSet<&str> = self.leaves.iter().map(|leaf| &*leaf.name).collect();
        let mut theirs = BTreeSet::new();

        for leaf in &other.leaves {
            if !mine.contains(&*leaf.name) {
                return false;
            }

            theirs.insert(&*leaf.name);
        }

        theirs.len() < mine.len()
    }
}

/// About how much [`align`] takes for each member of the buses.
pub(crate) const ALIGNED_BYTES: usize = 128;

/// KiCad's `SCH_CONNECTIVITY::Align`: which members of `left` match which of `right` (by
/// position, or by name between two groups), and which match none.
pub(crate) fn align(left: &BusSchema, right: &BusSchema) -> (Vec<(usize, usize)>, Vec<usize>) {
    let by_name = left.shape == Shape::Group && right.shape == Shape::Group;
    let mut candidates: BTreeMap<(&[Name], &str), Vec<usize>> = BTreeMap::new();

    if by_name {
        for (index, leaf) in right.leaves.iter().enumerate().rev() {
            candidates.entry((&leaf.group_path, &leaf.local_name)).or_default().push(index);
        }
    }

    let (mut matched, mut unmapped) = (Vec::new(), Vec::new());

    for (index, leaf) in left.leaves.iter().enumerate() {
        let partner = if by_name {
            candidates.get_mut(&(&*leaf.group_path, &*leaf.local_name)).and_then(Vec::pop)
        } else {
            Some(index).filter(|i| *i < right.leaves.len())
        };

        match partner {
            Some(right) => matched.push((index, right)),
            None => unmapped.push(index),
        }
    }

    (matched, unmapped)
}

struct Parser<'a> {
    aliases: &'a BusAliases<'a>,
    active: BTreeSet<String>,
    steps: usize,

    /// The length of all the names of members so far, with those of their groups.
    bytes: usize,

    budget: &'a Budget,
    schema: BusSchema,
}

impl Parser<'_> {
    /// Adds the members of a bus, or the text itself if it is not one, given the prefixes of the
    /// groups it is in.
    fn expand(&mut self, text: &str, prefix: &str, path: &Rc<[Name]>, root: bool) -> bool {
        let Ok(_loan) = self.budget.lend_for_text(text) else { return false };
        let plain = unescape(text);

        if let Some(vector) = parse_vector(&plain, self.budget) {
            // A range too long to expand makes the whole bus invalid, rather than a plain member.
            let Ok(vector) = vector else { return false };

            if root {
                if self.budget.spend(escaped_len(&vector.prefix)).is_err() {
                    return false;
                }

                self.schema.shape = Shape::Vector;
                self.schema.prefix = escape_net_name(&vector.prefix);
            }

            // Only one of these is made at a time.
            return vector.members().all(|member| self.add_leaf(&member, prefix, path));
        }

        if let Some(group) = parse_group(&plain, self.budget) {
            let GroupBus { prefix: group_prefix, members, prefix_end } = group;

            // These stay while the members are expanded, which can be groups themselves.
            let Ok(group_prefix) = escaped_name(&group_prefix, self.budget) else { return false };
            let groups = [2, path.len(), 1].map(|count| count * size_of::<Name>());

            // The prefix of the whole bus is also a part of it.
            let prefixes = [prefix.len(), group_prefix.len() + 1, group_prefix.len()];

            if self.budget.spend_all(prefixes.into_iter().chain(groups)).is_err() {
                return false;
            }

            let mut path = path.clone();

            if root {
                self.schema.shape = Shape::Group;
                self.schema.prefix = group_prefix.to_string();

                match find_prefix_end(text, &plain, prefix_end) {
                    Some(end) => self.schema.prefix_end = end,
                    None => return false,
                }
            } else if !group_prefix.is_empty() {
                path = path.iter().chain([&group_prefix]).cloned().collect();
            }

            let prefix = if group_prefix.is_empty() {
                prefix.to_owned()
            } else {
                [prefix, &group_prefix, "."].concat()
            };

            for member in members {
                if !self.expand_member(&member, &prefix, &path) {
                    return false;
                }
            }

            return true;
        }

        if root {
            return false;
        }

        self.add_leaf(&plain.replace("\\ ", " "), prefix, path)
    }

    fn expand_member(&mut self, text: &str, prefix: &str, path: &Rc<[Name]>) -> bool {
        let Ok(_loan) = self.budget.lend_for_text(text) else { return false };
        let key = unescape(text).replace("\\ ", " ").trim().to_owned();

        let Some(members) = self.aliases.by_name.get(key.as_str()).copied() else {
            return self.expand(text, prefix, path, false);
        };

        if !self.step()
            || self.active.len() >= MAX_DEPTH
            || self.budget.spend_each(2, size_of::<String>() + key.len()).is_err()
            || !self.active.insert(key.clone())
        {
            return false;
        }

        for member in members {
            let member = member.trim();

            if !member.is_empty()
                && (self.budget.spend(escaped_len(member)).is_err()
                    || !self.expand_member(&escape_net_name(member), prefix, path))
            {
                return false;
            }
        }

        self.active.remove(&key);
        true
    }

    /// Adds a member, or returns `false` if the bus would have too many.
    fn add_leaf(&mut self, local: &str, prefix: &str, path: &Rc<[Name]>) -> bool {
        let groups = path.iter().map(|group| group.len()).sum::<usize>();
        self.bytes += prefix.len() + 2 * local.len() + groups;

        // The list can have room for twice as many.
        if self.schema.leaves.len() >= MAX_MEMBERS
            || self.bytes > 4 * MAX_MEMBER_BYTES
            || !self.step()
            || self.budget.spend(2 * size_of::<Leaf>()).is_err()
        {
            return false;
        }

        let Ok(local_name) = escaped_name(local, self.budget) else { return false };
        let name = if prefix.is_empty() {
            local_name.clone()
        } else if let Ok(name) = joined_name(&[prefix, &local_name], self.budget) {
            name
        } else {
            return false;
        };
        self.schema.leaves.push(Leaf { name, local_name, group_path: path.clone() });
        true
    }

    /// Counts one step of expansion, or returns `false` if there have been too many.
    fn step(&mut self) -> bool {
        self.steps += 1;
        self.steps <= MAX_STEPS
    }
}

/// Where a root group's prefix ends in its escaped text, in characters (KiCad's
/// `BUS_SCHEMA::prefixEnd`).
fn find_prefix_end(escaped: &str, plain: &str, plain_end: usize) -> Option<usize> {
    let end = plain.char_indices().nth(plain_end).map_or(plain.len(), |(at, _)| at);
    let end = find_unescaped_brace(escaped, &plain[..end])?;
    Some(escaped[..end].chars().count())
}

#[cfg(test)]
mod tests {
    use super::*;

    type Aliases = BTreeMap<String, Vec<String>>;

    fn parse(text: &str, aliases: &Aliases) -> Option<BusSchema> {
        let budget = Budget::unlimited();
        BusSchema::parse(text, &BusAliases::new(aliases, &budget).unwrap(), &budget)
    }

    fn names(schema: &BusSchema) -> Vec<&str> {
        schema.leaves.iter().map(|leaf| &*leaf.name).collect()
    }

    #[test]
    fn vectors() {
        let none = Aliases::new();
        let d = parse("D[0..3]", &none).unwrap();
        assert_eq!(d.shape, Shape::Vector);
        assert_eq!(d.prefix, "D");
        assert_eq!(names(&d), ["D0", "D1", "D2", "D3"]);

        assert_eq!(names(&parse("A[3..1]", &none).unwrap()), ["A1", "A2", "A3"]);
        assert_eq!(names(&parse("A[08..10]", &none).unwrap()), ["A08", "A09", "A10"]);
        assert_eq!(names(&parse("LVDS[0..1]+", &none).unwrap()), ["LVDS0+", "LVDS1+"]);
        assert!(parse("D[0..0]", &none).is_none());
        assert!(parse("D0", &none).is_none());
        assert!(parse("D[0..2000000000]", &none).is_none());
    }

    #[test]
    fn groups_and_aliases() {
        let mut aliases = Aliases::new();
        aliases.insert("SPI".to_owned(), vec!["MOSI".to_owned(), "MISO".to_owned()]);
        aliases.insert("LOOP".to_owned(), vec!["LOOP".to_owned()]);

        let group = parse("I2C{SDA SCL}", &aliases).unwrap();
        assert_eq!(group.shape, Shape::Group);
        assert_eq!((group.prefix.as_str(), group.prefix_end), ("I2C", 3));
        assert_eq!(names(&group), ["I2C.SDA", "I2C.SCL"]);
        assert_eq!(&*group.leaves[0].local_name, "SDA");

        // Aliases and vectors inside a group; a brace inside a member is not allowed.
        let nested = parse("{SPI D[0..1]}", &aliases).unwrap();
        assert_eq!(names(&nested), ["MOSI", "MISO", "D0", "D1"]);
        assert!(parse("{SPI CTRL{A}}", &aliases).is_none());

        // An alias whose member is a named group nests it.
        aliases.insert("CTRL".to_owned(), vec!["CTRL{A}".to_owned()]);
        let nested = parse("BUS{CTRL}", &aliases).unwrap();
        assert_eq!(names(&nested), ["BUS.CTRL.A"]);
        assert_eq!(*nested.leaves[0].group_path, ["CTRL".into()]);

        assert!(parse("{LOOP}", &aliases).is_none());
        assert!(parse("X{", &aliases).is_none());

        let a = parse("{A B C}", &aliases).unwrap();
        let ab = parse("{B A}", &aliases).unwrap();
        assert!(a.strictly_contains(&ab) && !ab.strictly_contains(&a));
        assert_eq!(align(&ab, &a), (vec![(0, 1), (1, 0)], vec![]));
    }

    #[test]
    fn memory() {
        let (none, unlimited) = (Aliases::new(), Budget::unlimited());
        let none = BusAliases::new(&none, &unlimited).unwrap();
        let spent = |text: &str| {
            let budget = Budget::unlimited();
            let schema = BusSchema::parse(text, &none, &budget).unwrap();
            // The names are the same outside of groups.
            let bytes = schema.leaves.iter().map(|leaf| {
                assert!(Rc::ptr_eq(&leaf.name, &leaf.local_name));
                2 * size_of::<Leaf>() + 2 * size_of::<usize>() + leaf.name.len()
            });
            (budget.spent(), bytes.sum::<usize>() as u64)
        };
        // Escaped names take more than those that were given.
        for text in ["D[0..99]", "{slash}{slash}{slash}[0..99]", "{A B}"] {
            // Reading the text also takes some.
            let (spent, taken) = spent(text);
            assert!((taken..taken + 400).contains(&spent), "{text}: {spent} for {taken}");
        }

        let budget = Budget::new(1_000);
        assert_eq!(BusSchema::parse("D[0..9999]", &none, &budget), None);
        // It stops with the first member that there is no room for.
        assert!(budget.is_exceeded() && budget.spent() < 1_200, "{}", budget.spent());
    }

    #[test]
    fn limits() {
        let mut aliases = Aliases::new();

        // Too many members in all, though each vector is within the limit.
        assert!(parse("{A[0..40000] B[0..40000]}", &aliases).is_none());

        // A vector too long to expand makes a group invalid, rather than a plain member.
        assert!(parse("{D[0..65536]}", &aliases).is_none());
        let prefix = "G".repeat(100_000);
        assert!(parse(&format!("{prefix}{{D[0..65535]}}"), &aliases).is_none());
        assert_eq!(parse("{D[0..65535]}", &aliases).map(|s| s.leaves.len()), Some(65536));

        // Aliases that each repeat the one before.
        aliases.insert("E0".to_owned(), vec!["X".to_owned(), "X".to_owned()]);

        for level in 1..40 {
            let before = format!("E{}", level - 1);
            aliases.insert(format!("E{level}"), vec![before.clone(), before]);
        }

        assert!(parse("{E39}", &aliases).is_none());
        assert_eq!(parse("{E3}", &aliases).map(|s| s.leaves.len()), Some(16));

        // Aliases nested too deeply.
        aliases.clear();

        for level in 0..100 {
            aliases.insert(format!("N{level}"), vec![format!("N{}", level + 1)]);
        }

        assert!(parse("{N0}", &aliases).is_none());
        assert!(parse("{N50}", &aliases).is_some());
    }
}
