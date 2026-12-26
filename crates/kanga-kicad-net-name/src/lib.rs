//! The names of nets and buses, as KiCad writes them.
//!
//! ```
//! use {
//!     kanga_kicad_common::Budget,
//!     kanga_kicad_net_name::{escape_net_name, expand_bus, parse_group, parse_vector},
//! };
//!
//! // `/` separates sheets in the names of nets, so it is escaped in the names of labels.
//! assert_eq!(escape_net_name("CS/WR"), "CS{slash}WR");
//!
//! // Short names can have very many members, so there can be a limit for the memory they take.
//! let budget = Budget::unlimited();
//!
//! let data = parse_vector("D[0..2]", &budget).unwrap().unwrap();
//! assert_eq!(data.prefix, "D");
//! assert_eq!(data.members().collect::<Vec<_>>(), ["D0", "D1", "D2"]);
//!
//! let i2c = parse_group("I2C{SDA SCL}", &budget).unwrap();
//! assert_eq!((i2c.prefix.as_str(), i2c.members.join(" ")), ("I2C", "SDA SCL".to_owned()));
//!
//! assert_eq!(expand_bus("{A[1..2] B}", &budget), ["A1", "A2", "B"]);
//! assert_eq!(expand_bus("VCC", &budget), ["VCC"]);
//! ```

use {
    kanga_kicad_common::Budget,
    std::{
        error::Error,
        fmt::{self, Write as _},
    },
};

/// The most members a bus may have. KiCad has no limit, but a range such as `D[0..2000000000]`
/// would exhaust memory.
pub const MAX_MEMBERS: usize = 1 << 16;

/// The most bytes the names of the members of a bus may have together. Each has the prefix of the bus,
/// so a long one would exhaust memory too.
pub const MAX_MEMBER_BYTES: usize = 1 << 22;

/// The name of a vector bus, such as `D[0..7]`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VectorBus {
    /// The text before the range.
    pub prefix: String,

    /// The text after the range.
    suffix: String,

    /// The first and last number.
    range: [i64; 2],

    /// The least number of digits.
    width: usize,

    /// The most bytes that the name of a member has.
    longest: usize,
}

impl VectorBus {
    /// How many members there are.
    pub fn count(&self) -> usize {
        let [first, last] = self.range;
        // This was checked when the name was read.
        usize::try_from(last - first).map_or(usize::MAX, |count| count + 1)
    }

    /// The names of the members, in order, with the prefix.
    pub fn members(&self) -> impl Iterator<Item = String> {
        let Self { prefix, suffix, range: [first, last], width, .. } = self;
        (*first..=*last).map(move |index| {
            // Without this, there would be room for up to twice as much.
            let mut member = String::with_capacity(self.longest);
            let _ = write!(member, "{prefix}{index:0>width$}{suffix}");
            member
        })
    }
}

/// The name of a group bus, such as `I2C{SDA SCL}`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GroupBus {
    /// The text before the list of members, which can be empty.
    pub prefix: String,

    /// The members, without the prefix. They are escaped for nets, with spaces as `\ `, and can be
    /// buses or aliases of buses themselves.
    pub members: Vec<String>,

    /// Where the list of members starts in the name, in characters.
    pub prefix_end: usize,
}

/// A bus has more than [`MAX_MEMBERS`] members, or their names more than [`MAX_MEMBER_BYTES`], or
/// there is not enough memory for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TooManyMembers;

impl fmt::Display for TooManyMembers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a bus has too many members, or too long names for them")
    }
}

impl Error for TooManyMembers {}

/// Escapes `text` for a net name, as KiCad's `EscapeString(…, CTX_NETNAME)` does: `/` becomes
/// `{slash}` (as `/` separates sheets in names), and line breaks are dropped. The result has room
/// for [`escaped_len`] bytes.
pub fn escape_net_name(text: &str) -> String {
    let mut out = String::with_capacity(escaped_len(text));

    for c in text.chars() {
        match c {
            '/' => out.push_str("{slash}"),
            '\n' | '\r' => {}
            _ => out.push(c),
        }
    }

    out
}

/// The most bytes that text has once it is [escaped](escape_net_name).
pub fn escaped_len(text: &str) -> usize {
    let longer = text.matches('/').count().saturating_mul("{slash}".len() - 1);
    text.len().saturating_add(longer)
}

/// The members of a bus, with those of the buses in it, or the name itself if it is not a bus, as
/// KiCad's `NET_SETTINGS::ForEachBusMember` gives them: members of groups are without the group's
/// prefix, and aliases stay as they are.
///
/// Names are taken as they are written, so the `{slash}` of an escaped name makes a group. A bus with
/// more than [`MAX_MEMBERS`] members in all, or more than [`MAX_MEMBER_BYTES`] in their names, is not
/// expanded. If `budget` is not enough, there are none, not even the name.
pub fn expand_bus(name: &str, budget: &Budget) -> Vec<String> {
    let mut members = Vec::new();
    match add_members(name, &mut members, &mut 0, budget) {
        Ok(()) => members,
        // What there was too much of is not needed anymore, but still counts.
        Err(TooManyMembers) => {
            drop(members);
            let has_room = budget.spend_all([size_of::<String>(), name.len()]).is_ok();
            if has_room { vec![name.to_owned()] } else { Vec::new() }
        }
    }
}

fn add_members(
    name: &str,
    members: &mut Vec<String>,
    bytes: &mut usize,
    budget: &Budget,
) -> Result<(), TooManyMembers> {
    let over_budget = |_| TooManyMembers;

    if let Some(vector) = parse_vector(name, budget) {
        let vector = vector?;
        budget.spend_each(vector.count(), vector.longest).map_err(over_budget)?;
        for member in vector.members() {
            *bytes += member.len();
            budget.push(members, member).map_err(over_budget)?;
        }
    } else if let Some(group) = parse_group(name, budget) {
        for member in &group.members {
            // Each is shorter than the name it is in, and groups cannot be nested as written.
            add_members(member, members, bytes, budget)?;
        }
    } else {
        budget.spend(name.len()).map_err(over_budget)?;
        *bytes += name.len();
        budget.push(members, name.to_owned()).map_err(over_budget)?;
    }
    let is_too_many = members.len() > MAX_MEMBERS || *bytes > MAX_MEMBER_BYTES;
    if is_too_many { Err(TooManyMembers) } else { Ok(()) }
}

fn is_super_sub_overbar(c: char) -> bool {
    matches!(c, '_' | '^' | '~')
}

/// Whether the character at `at` follows an odd number of backslashes.
fn is_escaped(chars: &[char], at: usize) -> bool {
    chars[..at].iter().rev().take_while(|c| **c == '\\').count() % 2 == 1
}

/// Reads the name of a vector bus, `PREFIX[FIRST..LAST]`, as KiCad's `NET_SETTINGS::ParseBusVector`
/// does, or gives `None` if `bus` is not one. What is around the range is charged to `budget`.
pub fn parse_vector(bus: &str, budget: &Budget) -> Option<Result<VectorBus, TooManyMembers>> {
    let Ok(_loan) = budget.lend_for_text(bus) else { return Some(Err(TooManyMembers)) };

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

    if budget.spend(bus.len()).is_err() {
        return Some(Err(TooManyMembers));
    }

    let mut prefix: String = prefix.into_iter().collect();
    prefix.shrink_to_fit();
    suffix.shrink_to_fit();
    let longest = prefix.len() + width + suffix.len();

    if usize::try_from(end - begin).map_or(true, |count| {
        count >= MAX_MEMBERS || (count + 1).saturating_mul(longest) > MAX_MEMBER_BYTES
    }) {
        return Some(Err(TooManyMembers));
    }

    let width = if padded { width } else { 0 };
    Some(Ok(VectorBus { prefix, suffix, range: [begin, end], width, longest }))
}

/// Reads the name of a group bus, `PREFIX{A B C}`, as KiCad's `NET_SETTINGS::ParseBusGroup` does,
/// or gives `None` if `group` is not one, or if `budget` is not enough for it.
pub fn parse_group(group: &str, budget: &Budget) -> Option<GroupBus> {
    let _loan = budget.lend_for_text(group).ok()?;
    budget.spend(group.len()).ok()?;
    let chars: Vec<char> = group.chars().collect();
    let len = chars.len();
    let mut i = 0;
    let mut prefix = String::new();
    let mut nesting: i32 = 0;
    let mut quoted = false;
    let escaped = |member: &str| {
        // This is copied once to escape the spaces, with room for up to twice as much.
        let bytes = escaped_len(member).saturating_add(member.matches(' ').count());
        budget.spend(bytes).ok()?;
        let _copy = budget.lend(bytes.saturating_mul(2)).ok()?;
        Some(escape_net_name(&member.replace(' ', "\\ ")))
    };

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

    prefix.shrink_to_fit();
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
                    budget.push(&mut members, escaped(&member)?).ok()?;
                }

                return Some(GroupBus { prefix, members, prefix_end });
            }
            '\\' if chars.get(i + 1) == Some(&' ') => {
                member.push(' ');
                i += 1;
            }
            ' ' | ',' => {
                if !member.is_empty() {
                    budget.push(&mut members, escaped(&member)?).ok()?;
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

    fn read_vector(name: &str) -> Option<Result<VectorBus, TooManyMembers>> {
        parse_vector(name, &Budget::unlimited())
    }

    fn read_group(name: &str) -> Option<GroupBus> {
        parse_group(name, &Budget::unlimited())
    }

    fn vector(name: &str) -> Vec<String> {
        let vector = read_vector(name).unwrap().unwrap();
        let members: Vec<String> = vector.members().collect();
        assert_eq!(vector.count(), members.len());
        assert!(members.iter().all(|member| member.len() <= vector.longest));
        members
    }

    #[test]
    fn vectors() {
        assert_eq!(vector("D[0..3]"), ["D0", "D1", "D2", "D3"]);
        assert_eq!(vector("A[3..1]"), ["A1", "A2", "A3"]);
        assert_eq!(vector("A[08..10]"), ["A08", "A09", "A10"]);
        assert_eq!(vector("LVDS[0..1]+"), ["LVDS0+", "LVDS1+"]);
        assert_eq!(vector("~{CS[0..1]}"), ["~{CS0}", "~{CS1}"]);
        for name in ["D[0..0]", "D0", "D[0..", "D[a..b]", "D X[0..1]"] {
            assert_eq!(read_vector(name), None, "{name}");
        }
        assert_eq!(read_vector("D[0..2000000000]"), Some(Err(TooManyMembers)));

        // Each member has all of the prefix, or as many digits.
        let long = "D".repeat(100_000);
        assert_eq!(read_vector(&format!("{long}[0..65535]")), Some(Err(TooManyMembers)));
        assert_eq!(vector(&format!("{long}[0..1]")).len(), 2);
        let long = "0".repeat(100_000);
        assert_eq!(read_vector(&format!("D[{long}..65535]")), Some(Err(TooManyMembers)));
    }

    #[test]
    fn groups() {
        let group = read_group(r#"USB{D+ "V BUS",A/B}"#).unwrap();
        assert_eq!((group.prefix.as_str(), group.prefix_end), ("USB", 3));
        assert_eq!(group.members, ["D+", r"V\ BUS", "A{slash}B"]);
        for name in ["X", "X{", "X{A{B}}", "~{X}"] {
            assert_eq!(read_group(name), None, "{name}");
        }
    }

    #[test]
    fn buses_in_buses() {
        let expand_bus = |name: &str| super::expand_bus(name, &Budget::unlimited());
        assert_eq!(
            expand_bus("M{A[0..1] ALIAS ~{B[2..3]}}"),
            ["A0", "A1", "ALIAS", "~{B2}", "~{B3}"]
        );
        assert_eq!(expand_bus("/CS{slash}WR"), ["slash"]);
        let several = format!("{{{}}}", format!("{}[0..30] ", "A".repeat(100_000)).repeat(2));
        assert_eq!(expand_bus(&several), [several.as_str()]);
        let long = "{A[0..40000] B[0..40000]}";
        assert_eq!(expand_bus(long), [long]);
    }

    /// Members are not made if there is no room for them.
    #[test]
    fn memory() {
        let budget = Budget::new(1_000);
        assert_eq!(expand_bus("D[0..1]", &budget), ["D0", "D1"]);
        assert!(!budget.is_exceeded());
        assert_eq!(expand_bus("{A D[0..999]}", &budget), [""; 0]);
        assert!(budget.is_exceeded());

        // Neither is the name copied.
        let long = "x".repeat(10_000);
        let budget = Budget::new(1);
        assert_eq!(expand_bus(&long, &budget), [""; 0]);

        // If there are only too many, there is still room for it.
        let budget = Budget::new(10_000);
        assert_eq!(expand_bus("D[0..99999]", &budget), ["D[0..99999]"]);
        assert!(!budget.is_exceeded());
    }

    /// Names have no room for more than what is charged.
    #[test]
    fn capacity() {
        let long = "ä/".repeat(100);
        assert_eq!(escape_net_name(&long).capacity(), escaped_len(&long));
        for name in [format!("{long}[0..99]"), format!("{long}{{{long}[0..9] {long} A}}")] {
            let budget = Budget::unlimited();
            let members = expand_bus(&name, &budget);
            let names = members.iter().map(String::capacity).sum::<usize>();
            let list = members.capacity() * size_of::<String>();
            assert!((names + list) as u64 <= budget.spent(), "{names} {list} {}", budget.spent());
            assert!(members.iter().all(|member| member.capacity() <= member.len() + 1));

            let prefix = match read_vector(&name) {
                Some(vector) => vector.unwrap().prefix,
                None => read_group(&name).unwrap().prefix,
            };
            assert_eq!(prefix.capacity(), prefix.len());
        }
    }

    #[test]
    fn memory_for_reading() {
        let long = "A ".repeat(1_000);
        for name in [format!("{{{long}}}"), format!("{{{}}}", "/".repeat(1_000))] {
            let budget = Budget::new(20_000);
            assert_eq!(parse_group(&name, &budget), None);
            // It stops with the first member that there is no room for.
            assert!(budget.is_exceeded() && budget.spent() < 40_000, "{}", budget.spent());
        }
        let budget = Budget::new(10);
        assert_eq!(parse_vector("D[0..1]", &budget), Some(Err(TooManyMembers)));
    }
}
