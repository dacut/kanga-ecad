//! The net settings of projects.

use {
    crate::{
        class::{ClassSettings, DEFAULT_CLASS, EffectiveClass, NetClass},
        names::ClassNames,
        pattern::{MAX_REGEX_BYTES, Pattern, is_literal},
    },
    kanga_kicad_common::Budget,
    kanga_kicad_json::Json,
    kanga_kicad_net_name::{MAX_MEMBER_BYTES, MAX_MEMBERS, expand_bus},
    kanga_kicad_project::ProjectFile,
    std::{
        collections::{BTreeMap, BTreeSet, HashMap, HashSet},
        sync::Arc,
    },
};

/// The classes that the labels and rule areas of schematics put nets in, by the names of the nets.
pub type Assignments = BTreeMap<String, ClassNames>;

/// The priority of classes that are not in the project: only the default class comes after them.
const UNLISTED_PRIORITY: i32 = i32::MAX - 1;

/// The most patterns that those for buses may stand for, besides plain names. Each is compared with
/// every net, so a short pattern such as `/D.[0..65535]` would take very long.
const MAX_TO_MATCH: usize = 1 << 12;

/// After how many members of buses in patterns no more buses are expanded, even if some of these were
/// too many to use.
const MAX_TRIED: usize = 16 * MAX_MEMBERS;

/// The net classes of a project, and the patterns for the names of the nets in them.
#[derive(Clone, Debug)]
pub struct NetClasses {
    default: NetClass,
    default_effective: Arc<EffectiveClass>,

    /// The others, by name.
    others: BTreeMap<String, NetClass>,

    /// The classes of the nets with a certain name.
    named: HashMap<String, Vec<Arc<str>>>,

    /// The other patterns, with their classes.
    patterns: Vec<(Pattern, Arc<str>)>,
}

impl Default for NetClasses {
    /// Only the default class, with KiCad's settings for it.
    fn default() -> Self {
        Self::from_project_file(&ProjectFile::default(), &Budget::unlimited())
    }
}

impl NetClasses {
    /// The net classes in a project's file. Like KiCad, this brings the settings of older versions up
    /// to date. Classes and patterns that `budget` is not enough for are left out.
    pub fn from_project_file(file: &ProjectFile, budget: &Budget) -> Self {
        let settings = file.json.get("net_settings");
        let get = |name: &str| settings.and_then(|settings| settings.get(name));
        let array = |name: &str| get(name).and_then(Json::as_array);
        // Without a version, KiCad does not change anything.
        let version = get("meta").and_then(|meta| meta.get("version")).and_then(Json::as_i64);
        let is_before = |other: i64| version.is_some_and(|version| version < other);
        // Names are in up to four places. The settings of a class are only read after its name.
        let own = |text: &str| {
            budget.spend_each(4, size_of::<String>() + text.len()).ok().map(|()| text.to_owned())
        };
        let text = |entry: &Json, name: &str| own(entry.get(name)?.as_str()?);
        let mut shared: HashMap<String, Arc<str>> = HashMap::new();
        let mut share = |name: String| {
            shared.entry(name).or_insert_with_key(|name| name.as_str().into()).clone()
        };

        let built_in = ClassSettings::built_in();
        let mut default =
            NetClass { name: DEFAULT_CLASS.to_owned(), priority: i32::MAX, settings: built_in };
        let mut others = BTreeMap::new();
        let mut patterns = Vec::new();
        let mut next_priority = 0;

        for entry in array("classes").into_iter().flatten() {
            let Some(name) = text(entry, "name") else { continue };
            let profile = entry.get("tuning_profile").and_then(Json::as_str).map_or(0, str::len);
            if budget.spend_all([size_of::<NetClass>(), profile]).is_err() {
                break;
            }
            let mut settings = ClassSettings::read(entry);

            // Classes used to list their nets.
            if is_before(3) {
                let class = share(name.clone());
                let nets = entry.get("nets").and_then(Json::as_array).into_iter().flatten();
                patterns.extend(nets.filter_map(Json::as_str).map_while(|net| {
                    let net = own(net)?;
                    let net = if is_before(1) { update_overbars(&net) } else { net };
                    Some((net, class.clone()))
                }));
            }

            let is_default = name == DEFAULT_CLASS;
            let priority = if is_before(4) {
                // Their order gave the priority.
                next_priority += i32::from(!is_default);
                if is_default { i32::MAX } else { next_priority - 1 }
            } else {
                // Without one, KiCad puts a class before the others, even the default class.
                entry.get("priority").and_then(Json::as_f64).map_or(-1, |priority| priority as i32)
            };
            if is_before(5) {
                settings.tuning_profile = None;
            }

            if is_default {
                // KiCad keeps the colors that older versions could give this class in the file, but
                // does not use them.
                (settings.pcb_color, settings.schematic_color) = (None, None);
                settings.fill(&ClassSettings::built_in());
                default = NetClass { name, priority, settings };
            } else {
                others.insert(name.clone(), NetClass { name, priority, settings });
            }
        }

        if !is_before(3) || array("classes").is_none() {
            let entries = array("netclass_patterns").into_iter().flatten();
            patterns = entries
                .filter_map(|entry| {
                    Some((text(entry, "pattern")?, share(text(entry, "netclass")?)))
                })
                .collect();
        }

        let classes = vec![default.name.clone()];
        let default_effective = Arc::new(EffectiveClass::new(classes, default.settings.clone()));
        let mut classes = Self {
            default,
            default_effective,
            others,
            named: HashMap::new(),
            patterns: Vec::new(),
        };
        classes.add_patterns(patterns, budget);
        classes
    }

    /// Adds patterns with their classes. Those that are the names of buses stand for their members,
    /// unless there are too many of those.
    fn add_patterns(&mut self, patterns: Vec<(String, Arc<str>)>, budget: &Budget) {
        let mut seen = HashSet::new();
        // What the buses so far have come to.
        let (mut count, mut bytes, mut to_match) = (0, 0, 0);
        // How many members there were, with those that were too many.
        let mut tried = 0;
        let mut regex_bytes = MAX_REGEX_BYTES;

        for (pattern, class) in patterns {
            if budget.is_exceeded() {
                return;
            }
            let mut members =
                if tried <= MAX_TRIED { expand_bus(&pattern, budget) } else { Vec::new() };
            tried += members.len();
            if members.len() > 1 {
                let new_count = count + members.len();
                let new_bytes = bytes + members.iter().map(String::len).sum::<usize>();
                let new_to_match = to_match + members.iter().filter(|m| !is_literal(m)).count();
                if new_count > MAX_MEMBERS
                    || new_bytes > MAX_MEMBER_BYTES
                    || new_to_match > MAX_TO_MATCH
                {
                    members.clear();
                } else {
                    (count, bytes, to_match) = (new_count, new_bytes, new_to_match);
                }
            }
            if members.is_empty() {
                members.push(pattern);
            }
            // Classes with the same name share it, so its address is enough to compare them.
            let class_id = class.as_ptr() as usize;
            for member in members {
                // The name is in both of these, and lists have room for more than one class.
                let entries = size_of::<(String, usize)>()
                    + size_of::<(String, Vec<Arc<str>>)>()
                    + 4 * size_of::<Arc<str>>();
                if budget.spend_all([2 * entries, 2 * member.len()]).is_err() {
                    return;
                }
                if !seen.insert((member.clone(), class_id)) {
                    continue;
                }
                if is_literal(&member) {
                    self.named.entry(member).or_default().push(class.clone());
                } else {
                    let pattern = Pattern::new(&member, &mut regex_bytes, budget);
                    self.patterns.push((pattern, class.clone()));
                }
            }
        }
    }

    /// The default class, which nets are in that are in no other. It has no colors, even if the file
    /// has some for it.
    pub fn default_class(&self) -> &NetClass {
        &self.default
    }

    /// The default class as that of a net.
    pub fn default_effective(&self) -> &Arc<EffectiveClass> {
        &self.default_effective
    }

    /// The other classes of the project, by name.
    pub fn others(&self) -> impl Iterator<Item = &NetClass> {
        self.others.values()
    }

    /// The class to use for the net or bus with the name `net`, as [`Resolver::effective`] gives it.
    /// For more than one net, use a [`resolver`](Self::resolver).
    pub fn effective(&self, net: &str, assignments: &Assignments) -> Arc<EffectiveClass> {
        self.resolver(assignments, &Budget::unlimited()).effective(net)
    }

    /// Finds the classes of nets, given the classes that schematics put them in. If `budget` is not
    /// enough for one, the net gets the default class.
    pub fn resolver<'a>(
        &'a self,
        assignments: &'a Assignments,
        budget: &'a Budget,
    ) -> Resolver<'a> {
        let (combined, assigned) = (HashMap::new(), HashMap::new());
        Resolver { classes: self, assignments, budget, combined, assigned }
    }

    /// Makes one class of those with the given names, of which there is at least one.
    fn combine(&self, names: &BTreeSet<&str>) -> EffectiveClass {
        let none = ClassSettings::default();
        let mut classes: Vec<(i32, &str, &ClassSettings)> = names
            .iter()
            .map(|&name| {
                let listed = match name {
                    DEFAULT_CLASS => Some(&self.default),
                    name => self.others.get(name),
                };
                listed.map_or((UNLISTED_PRIORITY, name, &none), |class| {
                    (class.priority, name, &class.settings)
                })
            })
            .collect();
        classes.sort_by_key(|&(priority, name, _)| (priority, name));

        let mut settings = ClassSettings::default();
        for (_, _, other) in &classes {
            settings.fill(other);
        }
        let mut names: Vec<String> = classes.iter().map(|&(_, name, _)| name.to_owned()).collect();
        if settings.fill_shared(&self.default.settings) {
            names.push(self.default.name.clone());
        }
        EffectiveClass::new(names, settings)
    }
}

/// Finds the classes of nets. Nets that are in the same classes share the result.
#[derive(Clone, Debug)]
pub struct Resolver<'a> {
    classes: &'a NetClasses,
    assignments: &'a Assignments,
    budget: &'a Budget,

    /// Those so far, by the names of the classes in them.
    combined: HashMap<BTreeSet<&'a str>, Arc<EffectiveClass>>,

    /// Those of nets that match no patterns, by the address of what they are assigned.
    assigned: HashMap<usize, Arc<EffectiveClass>>,
}

impl<'a> Resolver<'a> {
    /// The class to use for the net or bus with the name `net`, escaped as KiCad escapes the names of
    /// nets.
    ///
    /// A bus that is in no class itself is in that of its members, if it is the same for all.
    pub fn effective(&mut self, net: &str) -> Arc<EffectiveClass> {
        let classes = self.classes;
        if net.is_empty() {
            return classes.default_effective.clone();
        }

        let mut names: BTreeSet<&'a str> = BTreeSet::new();
        names.extend(classes.named.get(net).into_iter().flatten().map(|class| &**class));
        let matching = classes.patterns.iter().filter(|(pattern, _)| pattern.matches(net));
        names.extend(matching.map(|(_, class)| &**class));

        let assigned = self.assignments.get(net);
        let address = assigned.and_then(ClassNames::address).filter(|_| names.is_empty());
        if let Some(class) = address.and_then(|address| self.assigned.get(&address)) {
            return class.clone();
        }

        names.extend(assigned.into_iter().flat_map(ClassNames::iter));
        if names.is_empty() {
            return self.class_of_members(net);
        }
        let class = match self.combined.get(&names) {
            Some(class) => class.clone(),
            None => {
                // The names are in a list and joined. Each net can be in other classes.
                let bytes =
                    names.iter().flat_map(|name| [size_of::<String>(), name.len(), name.len()]);
                if self.budget.spend_all(bytes.chain([size_of::<EffectiveClass>()])).is_err() {
                    return classes.default_effective.clone();
                }
                let class = Arc::new(classes.combine(&names));
                self.combined.insert(names, class.clone());
                class
            }
        };
        if let Some(address) = address {
            self.assigned.insert(address, class.clone());
        }
        class
    }

    fn class_of_members(&mut self, bus: &str) -> Arc<EffectiveClass> {
        let default = self.classes.default_effective.clone();
        let mut shared: Option<Arc<EffectiveClass>> = None;

        for member in expand_bus(bus, self.budget) {
            if member == bus {
                return default;
            }
            let class = self.effective(&member);
            if class.is_default() || shared.as_ref().is_some_and(|s| s.name != class.name) {
                return default;
            }
            shared.get_or_insert(class);
        }
        shared.unwrap_or(default)
    }
}

/// Changes the overbars of older versions, `~CS~`, to those of today, `~{CS}`, as KiCad's
/// `ConvertToNewOverbarNotation` does.
fn update_overbars(text: &str) -> String {
    if text == "~" {
        return text.to_owned();
    }

    let mut out = String::with_capacity(text.len() + 2);
    let mut in_overbar = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('~', Some('~')) => {
                chars.next();
                if chars.peek() == Some(&'{') {
                    return text.to_owned();
                }
                out.push('~');
            }
            // This is most likely changed already.
            ('~', Some('{')) => return text.to_owned(),
            ('~', _) => {
                out.push_str(if in_overbar { "}" } else { "~{" });
                in_overbar = !in_overbar;
            }
            (' ' | '}' | ')', _) if in_overbar => {
                out.extend(['}', c]);
                in_overbar = false;
            }
            _ => out.push(c),
        }
    }
    if in_overbar {
        out.push('}');
    }
    out
}

#[cfg(test)]
mod tests {
    use {
        super::*,
        kanga_kicad_common::{Color, LineStyle, PcbCoord, SchCoord},
    };

    fn classes(net_settings: &str) -> NetClasses {
        let source = format!(r#"{{ "net_settings": {net_settings} }}"#);
        NetClasses::from_project_file(&ProjectFile::parse(&source).unwrap(), &Budget::unlimited())
    }

    fn assignments(nets: &[(&str, &[&str])]) -> Assignments {
        let owned = |classes: &[&str]| classes.iter().copied().collect();
        nets.iter().map(|&(net, classes)| (net.to_owned(), owned(classes))).collect()
    }

    fn name(classes: &NetClasses, net: &str) -> String {
        classes.effective(net, &Assignments::new()).name.clone()
    }

    #[test]
    fn priorities() {
        let classes = classes(
            r#"{
                "meta": { "version": 5 },
                "classes": [
                    { "name": "Default", "priority": 2147483647, "wire_width": 8, "line_style": 1,
                      "schematic_color": "rgb(1, 2, 3)", "clearance": 0.15 },
                    { "name": "B", "priority": 1, "wire_width": 20, "bus_width": 30, "line_style": 2,
                      "schematic_color": "rgba(0, 0, 0, 0.000)" },
                    { "name": "A", "priority": 1, "wire_width": 10 },
                    { "name": "First", "priority": 0, "schematic_color": "rgb(255, 0, 0)" },
                    { "name": "Full", "priority": 9, "clearance": 1, "track_width": 1,
                      "via_diameter": 1, "via_drill": 1, "microvia_diameter": 1,
                      "microvia_drill": 1, "diff_pair_width": 1, "diff_pair_gap": 1,
                      "wire_width": 1, "bus_width": 1 }
                ],
                "netclass_patterns": [
                    { "pattern": "X*", "netclass": "B" }, { "pattern": "XY", "netclass": "A" },
                    { "pattern": "XYZ", "netclass": "First" }, { "pattern": "F", "netclass": "Full" }
                ]
            }"#,
        );
        let default = classes.default_effective();
        assert_eq!(
            (default.line_style(), default.settings.schematic_color),
            (LineStyle::Dash, None)
        );
        assert_eq!(classes.default_class().settings.track_width, Some(PcbCoord::from_mm(0.2)));
        assert_eq!(classes.others().count(), 4);

        // The style and color of the default class are only for nets in no other.
        let b = classes.effective("X", &Assignments::new());
        assert_eq!((b.name.as_str(), b.wire_width()), ("B,Default", SchCoord::from_mils(20)));
        assert_eq!((b.line_style(), b.settings.schematic_color), (LineStyle::Dot, None));
        assert_eq!(b.settings.clearance, Some(PcbCoord::from_mm(0.15)));

        // Classes with the same priority go by name.
        let both = classes.effective("XY", &assignments(&[("XY", &["First", "New"])]));
        assert_eq!(both.classes, ["First", "A", "B", "New", "Default"]);
        assert_eq!(both.wire_width(), SchCoord::from_mils(10));
        assert_eq!(both.bus_width(), SchCoord::from_mils(30));
        assert_eq!(both.settings.schematic_color, Some(Color::rgba(255, 0, 0, 1.0)));

        assert_eq!(name(&classes, "F"), "Full");
        assert_eq!(
            classes.effective("F", &assignments(&[("F", &["Default"])])).name,
            "Full,Default"
        );
        let unlisted = classes.effective("N", &assignments(&[("N", &["New"])]));
        assert_eq!(unlisted.name, "New,Default");
        assert_eq!(
            (unlisted.wire_width(), unlisted.line_style()),
            (SchCoord::from_mils(8), LineStyle::Solid)
        );
        assert_eq!(name(&classes, ""), "Default");
    }

    #[test]
    fn buses() {
        let classes = classes(
            r#"{
                "classes": [{ "name": "Data" }, { "name": "Clock" }],
                "netclass_patterns": [
                    { "pattern": "/D[0..3]", "netclass": "Data" },
                    { "pattern": "S?A", "netclass": "Data" },
                    { "pattern": "{SCL /D[0..1]}", "netclass": "Clock" }
                ]
            }"#,
        );
        assert_eq!(name(&classes, "/D3"), "Data,Default");
        // The members in the pattern are escaped, so this is not the class of `/D0`.
        assert_eq!(name(&classes, "/D0"), "Data,Default");
        assert_eq!(name(&classes, "/D[0..3]"), "Data,Default");
        assert_eq!(name(&classes, "/D[2..4]"), "Default");
        // Members of groups are looked up without the prefix.
        assert_eq!(name(&classes, "/I2C{SDA SBA}"), "Data,Default");
        assert_eq!(name(&classes, "/I2C{SDA SCL}"), "Default");
        assert_eq!(name(&classes, "/I2C.SDA"), "Default");
        let members = assignments(&[("E0", &["Data"]), ("E1", &["Data"])]);
        assert_eq!(classes.effective("E[0..1]", &members).name, "Data,Default");
    }

    /// Patterns that are too large to expand stay as they are.
    #[test]
    fn large_buses() {
        let long = "D".repeat(70);
        let settings = |class: &str| {
            let patterns: Vec<String> = (0..4)
                .map(|n| {
                    format!(r#"{{ "pattern": "{n}{long}[0..16000]", "netclass": "{class}" }}"#)
                })
                .collect();
            format!(r#"{{ "netclass_patterns": [{}] }}"#, patterns.join(","))
        };
        let short = classes(&settings("A"));
        assert_eq!((short.named.len(), short.patterns.len()), (3 * 16001, 1));
        let many = classes(
            r#"{ "netclass_patterns": [
                { "pattern": "/A.[0..4000]", "netclass": "A" },
                { "pattern": "/B.[0..100]", "netclass": "A" },
                { "pattern": "/C.[0..90]", "netclass": "A" }
            ] }"#,
        );
        assert_eq!(many.patterns.len(), 4001 + 1 + 91);
        // The members share the name of the class.
        let shared = classes(&settings(&"C".repeat(1_000_000)));
        let classes = &shared.named[&format!("0{long}1")];
        assert!(Arc::ptr_eq(&classes[0], &shared.named[&format!("0{long}2")][0]));
        let none = Assignments::new();
        let unlimited = Budget::unlimited();
        let mut resolver = shared.resolver(&none, &unlimited);
        let first = resolver.effective(&format!("0{long}1"));
        assert!(Arc::ptr_eq(&first, &resolver.effective(&format!("1{long}2"))));
    }

    #[test]
    fn older_versions() {
        let entries = r#""classes": [
                { "name": "B", "nets": ["~CS~", "/X"], "priority": 7 }, { "name": "Default" },
                { "name": "A", "nets": ["~CS~"], "tuning_profile": "T" }
            ],
            "netclass_patterns": [{ "pattern": "P", "netclass": "A" }]"#;
        let with_version = |version: &str| classes(&format!("{{ {version} {entries} }}"));

        let oldest = with_version(r#""meta": { "version": 0 },"#);
        assert_eq!(name(&oldest, "~{CS}"), "B,A,Default");
        assert_eq!(
            (name(&oldest, "~CS~"), name(&oldest, "P")),
            ("Default".into(), "Default".into())
        );

        let next = with_version(r#""meta": { "version": 2 },"#);
        assert_eq!(
            (name(&next, "~CS~"), name(&next, "/X")),
            ("B,A,Default".into(), "B,Default".into())
        );

        let third = with_version(r#""meta": { "version": 3 },"#);
        assert_eq!(
            (name(&third, "~CS~"), name(&third, "P")),
            ("Default".into(), "A,Default".into())
        );
        let priorities = |classes: &NetClasses| -> Vec<(String, i32)> {
            classes.others().map(|class| (class.name.clone(), class.priority)).collect()
        };
        assert_eq!(priorities(&third), [("A".to_owned(), 1), ("B".to_owned(), 0)]);
        assert_eq!(third.effective("P", &Assignments::new()).settings.tuning_profile, None);

        let unknown = with_version("");
        assert_eq!(priorities(&unknown), [("A".to_owned(), -1), ("B".to_owned(), 7)]);
        assert_eq!(name(&unknown, "~CS~"), "Default");
    }

    #[test]
    fn overbars() {
        for (old, new) in [
            ("~", "~"),
            ("~CS", "~{CS}"),
            ("~CS~x", "~{CS}x"),
            ("a~B c", "a~{B} c"),
            ("a~~b", "a~b"),
            ("~{CS}~x~", "~{CS}~x~"),
            ("~~{x}", "~~{x}"),
        ] {
            assert_eq!(update_overbars(old), new, "{old}");
        }
    }

    #[test]
    fn memory() {
        let classes = NetClasses::default();
        let assigned = assignments(&[("A", &["First"]), ("B", &["Second"])]);
        let budget = Budget::new(size_of::<EffectiveClass>() as u64 + 100);
        let mut resolver = classes.resolver(&assigned, &budget);
        assert_eq!(resolver.effective("A").name, "First,Default");
        assert_eq!(resolver.effective("B").name, "Default");
        assert!(budget.is_exceeded());
        // This one is there already.
        assert_eq!(resolver.effective("A").name, "First,Default");

        // Classes, names, buses, and regular expressions in the project.
        let many =
            |entry: &dyn Fn(usize) -> String| (0..100).map(entry).collect::<Vec<_>>().join(",");
        let class = |i| format!(r#"{{ "name": "C{i}", "tuning_profile": "{i}" }}"#);
        let pattern = |pattern: &str| format!(r#"{{ "pattern": "{pattern}", "netclass": "A" }}"#);
        for settings in [
            format!(r#""classes": [{}]"#, many(&class)),
            format!(r#""netclass_patterns": [{}]"#, many(&|i| pattern(&format!("N{i}")))),
            format!(r#""netclass_patterns": [{}]"#, pattern("D[0..999]")),
            format!(r#""netclass_patterns": [{}]"#, pattern("(A|B)+")),
        ] {
            let file = format!(r#"{{ "net_settings": {{ {settings} }} }}"#);
            let budget = Budget::new(10_000);
            let classes =
                NetClasses::from_project_file(&ProjectFile::parse(&file).unwrap(), &budget);
            assert!(budget.is_exceeded(), "{settings}");
            assert!(classes.others.len() + classes.named.len() < 100, "{settings}");
        }
    }
}
