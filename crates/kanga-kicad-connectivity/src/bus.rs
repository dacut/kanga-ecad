//! Bus names, parsed as KiCad's `NET_SETTINGS::ParseBusVector`, `ParseBusGroup`, and
//! `SCH_CONNECTIVITY::BUS_SCHEMA::Parse` do: vectors (`D[0..7]`), groups (`I2C{SDA SCL}`), and
//! aliases.

use {
    crate::names::escape_net_name,
    kanga_kicad_symbol::unescape,
    std::collections::{BTreeMap, BTreeSet},
};

/// The most members a bus may have, in all. KiCad has no limit, but a range such as
/// `D[0..2000000000]`, or aliases that each repeat the one before, would exhaust memory; such
/// text is not taken as a bus.
pub(crate) const MAX_MEMBERS: usize = 1 << 16;

/// The most aliases and members a bus's text may be expanded through, counting aliases that
/// stand for nothing.
const MAX_STEPS: usize = 4 * MAX_MEMBERS;

/// The deepest aliases may nest.
const MAX_DEPTH: usize = 64;

/// Bus aliases: a name and the members it stands for.
pub(crate) type BusAliases = BTreeMap<String, Vec<String>>;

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
    pub name: String,

    /// The name without group prefixes, such as `SDA`.
    pub local_name: String,

    /// The prefixes of the inner named groups (not the outermost).
    pub group_path: Vec<String>,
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
    /// malformed, or an alias that refers to itself.
    pub fn parse(text: &str, aliases: &BusAliases) -> Option<Self> {
        let mut parser = Parser {
            aliases: aliases.iter().map(|(k, v)| (k.trim().to_owned(), v)).collect(),
            active: BTreeSet::new(),
            steps: 0,
            schema: BusSchema {
                shape: Shape::Group,
                prefix: String::new(),
                prefix_end: 0,
                leaves: Vec::new(),
            },
        };

        parser.expand(text, "", &[], true).then_some(parser.schema)
    }

    /// Whether this bus has every member `other` has, and more (by name).
    pub fn strictly_contains(&self, other: &Self) -> bool {
        let mine: BTreeSet<&str> = self.leaves.iter().map(|l| l.name.as_str()).collect();
        let mut theirs = BTreeSet::new();

        for leaf in &other.leaves {
            if !mine.contains(leaf.name.as_str()) {
                return false;
            }

            theirs.insert(leaf.name.as_str());
        }

        theirs.len() < mine.len()
    }
}

/// KiCad's `SCH_CONNECTIVITY::Align`: which members of `left` match which of `right` (by
/// position, or by name between two groups), and which match none.
pub(crate) fn align(left: &BusSchema, right: &BusSchema) -> (Vec<(usize, usize)>, Vec<usize>) {
    let by_name = left.shape == Shape::Group && right.shape == Shape::Group;
    let mut candidates: BTreeMap<(&[String], &str), Vec<usize>> = BTreeMap::new();

    if by_name {
        for (index, leaf) in right.leaves.iter().enumerate().rev() {
            candidates.entry((&leaf.group_path, &leaf.local_name)).or_default().push(index);
        }
    }

    let (mut matched, mut unmapped) = (Vec::new(), Vec::new());

    for (index, leaf) in left.leaves.iter().enumerate() {
        let partner = if by_name {
            candidates
                .get_mut(&(leaf.group_path.as_slice(), leaf.local_name.as_str()))
                .and_then(Vec::pop)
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
    aliases: BTreeMap<String, &'a Vec<String>>,
    active: BTreeSet<String>,
    steps: usize,
    schema: BusSchema,
}

impl Parser<'_> {
    fn expand(&mut self, text: &str, prefix: &str, path: &[String], root: bool) -> bool {
        let plain = unescape(text);

        if let Some(vector) = parse_vector(&plain) {
            // A range too long to expand makes the whole bus invalid, rather than a plain member.
            let Ok((vector_prefix, members)) = vector else { return false };

            if root {
                self.schema.shape = Shape::Vector;
                self.schema.prefix = escape_net_name(&vector_prefix);
            }

            return members.iter().all(|member| self.add_leaf(member, prefix, path));
        }

        if let Some((group_prefix, members, prefix_end)) = parse_group(&plain) {
            let mut path = path.to_vec();

            if root {
                self.schema.shape = Shape::Group;
                self.schema.prefix = escape_net_name(&group_prefix);

                match find_prefix_end(text, &plain, prefix_end) {
                    Some(end) => self.schema.prefix_end = end,
                    None => return false,
                }
            } else if !group_prefix.is_empty() {
                path.push(escape_net_name(&group_prefix));
            }

            let prefix = if group_prefix.is_empty() {
                prefix.to_owned()
            } else {
                format!("{prefix}{group_prefix}.")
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

    fn expand_member(&mut self, text: &str, prefix: &str, path: &[String]) -> bool {
        let key = unescape(text).replace("\\ ", " ").trim().to_owned();

        let Some(members) = self.aliases.get(&key).copied() else {
            return self.expand(text, prefix, path, false);
        };

        if !self.step() || self.active.len() >= MAX_DEPTH || !self.active.insert(key.clone()) {
            return false;
        }

        for member in members {
            let member = member.trim();

            if !member.is_empty() && !self.expand_member(&escape_net_name(member), prefix, path) {
                return false;
            }
        }

        self.active.remove(&key);
        true
    }

    /// Adds a member, or returns `false` if the bus would have too many.
    fn add_leaf(&mut self, local: &str, prefix: &str, path: &[String]) -> bool {
        if self.schema.leaves.len() >= MAX_MEMBERS || !self.step() {
            return false;
        }

        self.schema.leaves.push(Leaf {
            name: escape_net_name(&format!("{prefix}{local}")),
            local_name: escape_net_name(local),
            group_path: path.to_vec(),
        });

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
    let source: String = plain.chars().take(plain_end).collect();
    let chars: Vec<char> = escaped.chars().collect();
    let matches = |offset: usize| {
        chars.get(offset) == Some(&'{')
            && unescape(&chars[..offset].iter().collect::<String>()) == source
    };

    let guess = escape_net_name(&source).chars().count();

    if matches(guess) {
        return Some(guess);
    }

    (0..chars.len()).find(|&offset| matches(offset))
}

fn is_super_sub_overbar(c: char) -> bool {
    matches!(c, '_' | '^' | '~')
}

/// Whether the character at `at` follows an odd number of backslashes.
fn is_escaped(chars: &[char], at: usize) -> bool {
    chars[..at].iter().rev().take_while(|c| **c == '\\').count() % 2 == 1
}

/// A vector bus whose range has more than [`MAX_MEMBERS`] members.
#[derive(Debug, Eq, PartialEq)]
pub(crate) struct TooManyMembers;

/// KiCad's `NET_SETTINGS::ParseBusVector`: the prefix and members of `PREFIX[FIRST..LAST]`, or
/// `None` if `bus` is not a vector bus.
pub(crate) fn parse_vector(bus: &str) -> Option<Result<(String, Vec<String>), TooManyMembers>> {
    let chars: Vec<char> = bus.chars().collect();
    let len = chars.len();
    let mut i = 0;
    let mut prefix: Vec<char> = Vec::new();
    let mut nesting: i32 = 0;
    let mut wraps_name = false;
    let mut quoted = false;

    while i < len {
        let c = chars[i];

        if c == '"' && !is_escaped(&chars, i) {
            quoted = !quoted;
            i += 1;
            continue;
        }

        if quoted {
            if c == '\\' && i + 1 < len {
                i += 1;
            }

            prefix.push(chars[i]);
            i += 1;
            continue;
        }

        match c {
            '{' if i > 0 && is_super_sub_overbar(chars[i - 1]) => {
                nesting += 1;
                prefix.push('{');
                i += 1;
                continue;
            }
            '{' => return None,
            '}' => {
                nesting -= 1;
                prefix.push('}');
                i += 1;
                continue;
            }
            '\\' if chars.get(i + 1) == Some(&' ') => {
                prefix.push(' ');
                i += 2;
                continue;
            }
            ' ' | ']' => return None,
            '[' => {
                if nesting > 0
                    && let Some(open) = prefix.iter().rposition(|c| *c == '{')
                    && open > 0
                    && is_super_sub_overbar(prefix[open - 1])
                {
                    if open == prefix.len() - 1 {
                        // The formatting decorates the range, not the name (`D_{[1..2]}`).
                        prefix.truncate(open - 1);
                    } else {
                        wraps_name = true;
                    }
                }

                break;
            }
            _ => {}
        }

        prefix.push(c);
        i += 1;
    }

    // The first number, up to `..`.
    i += 1;

    if i >= len {
        return None;
    }

    let mut digits = String::new();
    let (begin, mut width, mut padded);

    loop {
        if i >= len {
            return None;
        }

        if chars[i] == '.' && chars.get(i + 1) == Some(&'.') {
            begin = digits.parse::<i64>().ok()?;
            width = digits.chars().count();
            padded = width > 1 && digits.starts_with('0');
            i += 2;
            break;
        }

        if !chars[i].is_ascii_digit() {
            return None;
        }

        digits.push(chars[i]);
        i += 1;
    }

    // The last number, up to `]`.
    digits.clear();
    let end;

    loop {
        if i >= len {
            return None;
        }

        if chars[i] == ']' {
            end = digits.parse::<i64>().ok()?;
            padded |= digits.chars().count() > 1 && digits.starts_with('0');
            width = width.max(digits.chars().count());
            i += 1;
            break;
        }

        if !chars[i].is_ascii_digit() {
            return None;
        }

        digits.push(chars[i]);
        i += 1;
    }

    let mut suffix = String::new();

    for &c in &chars[i..] {
        match c {
            '}' => {
                nesting -= 1;

                if wraps_name {
                    suffix.push(c);
                }
            }
            '+' | '-' | 'P' | 'N' => suffix.push(c),
            _ => return None,
        }
    }

    if nesting != 0 || begin == end {
        return None;
    }

    let (begin, end) = (begin.min(end), begin.max(end));

    if usize::try_from(end - begin).map_or(true, |count| count >= MAX_MEMBERS) {
        return Some(Err(TooManyMembers));
    }

    let prefix: String = prefix.into_iter().collect();
    let members = (begin..=end)
        .map(|index| {
            let number = index.to_string();
            let padding = if padded { width.saturating_sub(number.len()) } else { 0 };
            format!("{prefix}{}{number}{suffix}", "0".repeat(padding))
        })
        .collect();

    Some(Ok((prefix, members)))
}

/// KiCad's `NET_SETTINGS::ParseBusGroup`: the prefix, members (escaped for nets, with spaces as
/// `\ `), and the prefix's length in characters, of `PREFIX{A B C}`.
pub(crate) fn parse_group(group: &str) -> Option<(String, Vec<String>, usize)> {
    let chars: Vec<char> = group.chars().collect();
    let len = chars.len();
    let mut i = 0;
    let mut prefix = String::new();
    let mut nesting: i32 = 0;
    let mut quoted = false;
    let escape_spaces = |member: &str| escape_net_name(&member.replace(' ', "\\ "));

    while i < len {
        let c = chars[i];

        if c == '"' && !is_escaped(&chars, i) {
            quoted = !quoted;
            i += 1;
            continue;
        }

        if quoted {
            if c == '\\' && i + 1 < len {
                i += 1;
            }

            prefix.push(chars[i]);
            i += 1;
            continue;
        }

        match c {
            '{' if i > 0 && is_super_sub_overbar(chars[i - 1]) => {
                nesting += 1;
                prefix.push('{');
                i += 1;
                continue;
            }
            '{' => break,
            '}' => {
                nesting -= 1;
                prefix.push('}');
                i += 1;
                continue;
            }
            '\\' if chars.get(i + 1) == Some(&' ') => {
                prefix.push(' ');
                i += 2;
                continue;
            }
            ' ' | '[' | ']' => return None,
            _ => {}
        }

        prefix.push(c);
        i += 1;
    }

    if nesting != 0 {
        return None;
    }

    let prefix_end = i;
    i += 1;

    if i >= len {
        return None;
    }

    let mut members = Vec::new();
    let mut member = String::new();
    quoted = false;

    while i < len {
        let c = chars[i];

        if c == '"' && !is_escaped(&chars, i) {
            quoted = !quoted;
            i += 1;
            continue;
        }

        if quoted {
            if c == '\\' && i + 1 < len {
                i += 1;
            }

            member.push(chars[i]);
            i += 1;
            continue;
        }

        match c {
            '{' if i > 0 && is_super_sub_overbar(chars[i - 1]) => {
                nesting += 1;
                member.push('{');
            }
            '{' => return None,
            '}' if nesting > 0 => {
                nesting -= 1;
                member.push('}');
            }
            '}' => {
                if !member.is_empty() {
                    members.push(escape_spaces(&member));
                }

                return Some((prefix, members, prefix_end));
            }
            '\\' if chars.get(i + 1) == Some(&' ') => {
                member.push(' ');
                i += 1;
            }
            ' ' | ',' => {
                if !member.is_empty() {
                    members.push(escape_spaces(&member));
                }

                member.clear();
            }
            _ => member.push(c),
        }

        i += 1;
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(schema: &BusSchema) -> Vec<&str> {
        schema.leaves.iter().map(|l| l.name.as_str()).collect()
    }

    #[test]
    fn vectors() {
        let none = BusAliases::new();
        let d = BusSchema::parse("D[0..3]", &none).unwrap();
        assert_eq!(d.shape, Shape::Vector);
        assert_eq!(d.prefix, "D");
        assert_eq!(names(&d), ["D0", "D1", "D2", "D3"]);

        assert_eq!(names(&BusSchema::parse("A[3..1]", &none).unwrap()), ["A1", "A2", "A3"]);
        assert_eq!(names(&BusSchema::parse("A[08..10]", &none).unwrap()), ["A08", "A09", "A10"]);
        assert_eq!(names(&BusSchema::parse("LVDS[0..1]+", &none).unwrap()), ["LVDS0+", "LVDS1+"]);
        assert!(BusSchema::parse("D[0..0]", &none).is_none());
        assert!(BusSchema::parse("D0", &none).is_none());
        assert!(BusSchema::parse("D[0..2000000000]", &none).is_none());
    }

    #[test]
    fn groups_and_aliases() {
        let mut aliases = BusAliases::new();
        aliases.insert("SPI".to_owned(), vec!["MOSI".to_owned(), "MISO".to_owned()]);
        aliases.insert("LOOP".to_owned(), vec!["LOOP".to_owned()]);

        let group = BusSchema::parse("I2C{SDA SCL}", &aliases).unwrap();
        assert_eq!(group.shape, Shape::Group);
        assert_eq!((group.prefix.as_str(), group.prefix_end), ("I2C", 3));
        assert_eq!(names(&group), ["I2C.SDA", "I2C.SCL"]);
        assert_eq!(group.leaves[0].local_name, "SDA");

        // Aliases and vectors inside a group; a brace inside a member is not allowed.
        let nested = BusSchema::parse("{SPI D[0..1]}", &aliases).unwrap();
        assert_eq!(names(&nested), ["MOSI", "MISO", "D0", "D1"]);
        assert!(BusSchema::parse("{SPI CTRL{A}}", &aliases).is_none());

        // An alias whose member is a named group nests it.
        aliases.insert("CTRL".to_owned(), vec!["CTRL{A}".to_owned()]);
        let nested = BusSchema::parse("BUS{CTRL}", &aliases).unwrap();
        assert_eq!(names(&nested), ["BUS.CTRL.A"]);
        assert_eq!(nested.leaves[0].group_path, ["CTRL"]);

        assert!(BusSchema::parse("{LOOP}", &aliases).is_none());
        assert!(BusSchema::parse("X{", &aliases).is_none());

        let a = BusSchema::parse("{A B C}", &aliases).unwrap();
        let ab = BusSchema::parse("{B A}", &aliases).unwrap();
        assert!(a.strictly_contains(&ab) && !ab.strictly_contains(&a));
        assert_eq!(align(&ab, &a), (vec![(0, 1), (1, 0)], vec![]));
    }

    #[test]
    fn limits() {
        let mut aliases = BusAliases::new();

        // Too many members in all, though each vector is within the limit.
        assert!(BusSchema::parse("{A[0..40000] B[0..40000]}", &aliases).is_none());

        // A vector too long to expand makes a group invalid, rather than a plain member.
        assert!(BusSchema::parse("{D[0..65536]}", &aliases).is_none());
        assert_eq!(
            BusSchema::parse("{D[0..65535]}", &aliases).map(|s| s.leaves.len()),
            Some(65536)
        );

        // Aliases that each repeat the one before.
        aliases.insert("E0".to_owned(), vec!["X".to_owned(), "X".to_owned()]);

        for level in 1..40 {
            let before = format!("E{}", level - 1);
            aliases.insert(format!("E{level}"), vec![before.clone(), before]);
        }

        assert!(BusSchema::parse("{E39}", &aliases).is_none());
        assert_eq!(BusSchema::parse("{E3}", &aliases).map(|s| s.leaves.len()), Some(16));

        // Aliases nested too deeply.
        aliases.clear();

        for level in 0..100 {
            aliases.insert(format!("N{level}"), vec![format!("N{}", level + 1)]);
        }

        assert!(BusSchema::parse("{N0}", &aliases).is_none());
        assert!(BusSchema::parse("{N50}", &aliases).is_some());
    }
}
