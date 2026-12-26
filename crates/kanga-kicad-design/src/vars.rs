//! Text variables (`${VALUE}`, `${R1:VALUE}`, `${SHEETNAME}`, and the like), resolved as KiCad's
//! `SCH_SYMBOL::ResolveTextVar`, `SCH_SHEET::ResolveTextVar`, `SCHEMATIC::ResolveTextVar`, and
//! the title block's and project's resolvers do.

use {
    crate::{
        Attributes, Design,
        sheet::sheet_attributes,
        symbol::{field_text, symbol_attributes, unit_name, variant_lib_symbol},
        text::{TextBudget, expand_text_vars, finalize, resolve_text_vars},
    },
    kanga_kicad_common::{Budget, Property, TitleBlock, Uuid},
    kanga_kicad_schematic::{
        PlacedPin, SHEET_FILE_FIELD, SHEET_NAME_FIELD, SHEET_REF_SUFFIX_FIELD, Variant,
    },
    kanga_kicad_symbol::{Pin, Symbol, unescape},
};

/// Field names that simulation models use; a symbol without them reads them as empty.
const SIM_FIELDS: [&str; 6] =
    ["SIM.DEVICE", "SIM.TYPE", "SIM.PINS", "SIM.PARAMS", "SIM.LIBRARY", "SIM.NAME"];

/// Functions of a pin number, such as `${NET_NAME(3)}`.
const PIN_FUNCTIONS: [&str; 9] = [
    "SHORT_NET_NAME(",
    "NET_NAME(",
    "NET_CLASS(",
    "PIN_NAME(",
    "PIN_BASE_NAME(",
    "PIN_ALT_LIST(",
    "REFERENCE(",
    "SHORT_REFERENCE(",
    "UNIT(",
];

/// Functions that need the connectivity of the design.
const NET_FUNCTIONS: [&str; 3] = ["SHORT_NET_NAME(", "NET_NAME(", "NET_CLASS("];

/// Gives the names of the nets in a design, for text that shows them. The names of nets are escaped as KiCad
/// escapes them (`/` in a name is `{slash}`).
pub trait ItemNets {
    /// The name of the net or bus that the item `item` in sheet use `sheet` is on, if any. For a
    /// symbol's pin, `item` is
    /// [the pin's UUID](kanga_kicad_schematic::PlacedSymbol::placed_pins).
    fn net_name(&self, sheet: usize, item: Uuid) -> Option<&str>;

    /// The name that net or bus has on the item's own sheet, without a path.
    fn short_net_name(&self, sheet: usize, item: Uuid) -> Option<&str>;

    /// The name of the net class of that net or bus.
    fn net_class(&self, sheet: usize, item: Uuid) -> Option<&str>;
}

/// What is known of a design's nets when text that can show them is resolved.
#[derive(Clone, Copy, Default)]
pub enum Nets<'a> {
    /// Nothing. Text variables that need the nets, and those for the results of simulations, are
    /// left as written.
    #[default]
    Unknown,

    /// They are being found, which the text itself is needed for. The same text variables are
    /// empty.
    Pending,

    /// Their names. The results of simulations show as missing (`--`).
    Known(&'a dyn ItemNets),
}

/// Resolves the text variables in a design's text (see [`Design::text`]).
///
/// They are resolved as KiCad does, except:
///
/// - expressions (`@{...}`) are left as written;
/// - so are variables that need the design's nets (`${NET_NAME(1)}` and the like) or results from
///   the simulator (`${OP}`) unless the [nets](Nets) are known, object properties
///   (`${PROPERTY.*}`), the version control hash, and the variant's description;
/// - `${CURRENT_DATE}` and `${CURRENT_TIME_HH_MM_SS}` resolve only when the
///   [options](crate::DesignOptions) give them.
#[derive(Clone, Copy)]
pub struct DesignText<'a> {
    design: &'a Design<'a>,
    nets: Nets<'a>,
    budget: &'a Budget,
}

impl DesignText<'_> {
    /// The text of the symbol use's field `name` as KiCad shows it (KiCad's
    /// `SCH_FIELD::GetShownText`), with text variables resolved, or `None` if the symbol has no
    /// such field. `Reference` is the [reference with the unit](crate::DesignSymbol::unit_reference).
    pub fn shown_field(&self, symbol: usize, name: &str) -> Option<String> {
        let use_ = self.design.symbols.get(symbol)?;
        let index = use_.symbol.properties.iter().position(|p| p.name == name)?;
        let run = self.run();
        let variant = self.design.variant();
        Some(finalize(self.design.symbol_field_shown(&run, symbol, index, variant, 0)))
    }

    /// `text` with the text variables in it resolved for the symbol use `symbol`, as in one of
    /// its fields.
    pub fn resolve_symbol_text(&self, symbol: usize, text: &str) -> String {
        if symbol >= self.design.symbols.len() {
            return text.to_owned();
        }

        let run = self.run();
        let variant = self.design.variant();
        finalize(resolve_text_vars(text, 0, &run.budget, &|token, depth| {
            self.design.symbol_var(&run, symbol, variant, token, depth + 1)
        }))
    }

    /// `text` with the text variables in it resolved for the sheet use `sheet`, as in text
    /// drawn on that sheet's schematic.
    pub fn resolve_sheet_text(&self, sheet: usize, text: &str) -> String {
        self.resolve_sheet_text_with(sheet, text, |_| None)
    }

    /// Like [`resolve_sheet_text`](Self::resolve_sheet_text), for text of something with
    /// variables of its own, such as a label. `variables` gives their values, and comes before the
    /// sheet's.
    pub fn resolve_sheet_text_with(
        &self,
        sheet: usize,
        text: &str,
        variables: impl Fn(&str) -> Option<String>,
    ) -> String {
        if sheet >= self.design.sheets.len() {
            return text.to_owned();
        }

        let run = self.run();
        finalize(resolve_text_vars(text, 0, &run.budget, &|token, depth| {
            variables(token).or_else(|| self.design.sheet_var(&run, sheet, token, depth + 1))
        }))
    }

    /// The text of the field `name` of the sheet use's box as KiCad shows it, with text variables
    /// resolved. Empty for a top-level sheet, which has no box, and for fields it does not have.
    pub fn shown_sheet_field(&self, sheet: usize, name: &str) -> String {
        if sheet >= self.design.sheets.len() {
            return String::new();
        }
        finalize(self.design.sheet_field_shown(&self.run(), sheet, name, 0))
    }

    fn run(&self) -> Run<'_> {
        Run { budget: TextBudget::new(self.budget), nets: self.nets }
    }
}

impl Design<'_> {
    /// Resolves text variables in the design's text, with what is known of its nets.
    ///
    /// The text counts toward the design's [budget](Self::budget). Variables are left as written once
    /// that is exceeded.
    pub fn text<'a>(&'a self, nets: Nets<'a>) -> DesignText<'a> {
        DesignText { design: self, nets, budget: &self.budget }
    }

    /// Resolves text for files, which does not count toward the design's budget. How much one piece
    /// of text can expand to is still limited.
    fn text_for_files<'a>(&'a self, budget: &'a Budget) -> DesignText<'a> {
        DesignText { design: self, nets: Nets::Unknown, budget }
    }

    /// [`DesignText::shown_field`] without the design's nets, and without counting toward its
    /// [budget](Self::budget).
    pub fn shown_field(&self, symbol: usize, name: &str) -> Option<String> {
        self.text_for_files(&Budget::unlimited()).shown_field(symbol, name)
    }

    /// [`DesignText::resolve_symbol_text`] without the design's nets, and without counting toward
    /// its [budget](Self::budget).
    pub fn resolve_symbol_text(&self, symbol: usize, text: &str) -> String {
        self.text_for_files(&Budget::unlimited()).resolve_symbol_text(symbol, text)
    }

    /// [`DesignText::resolve_sheet_text`] without the design's nets, and without counting toward its
    /// [budget](Self::budget).
    pub fn resolve_sheet_text(&self, sheet: usize, text: &str) -> String {
        self.text_for_files(&Budget::unlimited()).resolve_sheet_text(sheet, text)
    }

    /// `text` with the project's text variables in it resolved, as KiCad's `ExpandTextVars` with
    /// only a project does (for title blocks in netlists, for example): the project's own
    /// variables, `${PROJECTNAME}`, and the current date and time when the
    /// [options](crate::DesignOptions) give them. Other variables are left as written. This does not
    /// count toward the design's [budget](Self::budget).
    pub fn resolve_project_text(&self, text: &str) -> String {
        let budget = Budget::unlimited();
        let budget = TextBudget::new(&budget);
        expand_text_vars(text, 0, &|token| {
            self.project_var(token).and_then(|value| budget.charge(value))
        })
    }

    /// The name of the symbol use's unit, with the project's separator before it (KiCad's
    /// `SCH_SYMBOL::SubReference`): `A` for unit 1 by default.
    pub fn unit_name(&self, symbol: usize) -> String {
        self.symbols.get(symbol).map_or_else(String::new, |use_| {
            unit_name(use_.lib_symbol, use_.unit, &self.unit_naming, true)
        })
    }

    /// The name of unit `unit` of the symbol use's symbol (KiCad's `SCH_SYMBOL::SubReference`),
    /// with the project's separator before it if `with_separator` is set.
    pub fn unit_name_of(&self, symbol: usize, unit: i32, with_separator: bool) -> String {
        self.symbols.get(symbol).map_or_else(String::new, |use_| {
            unit_name(use_.lib_symbol, unit, &self.unit_naming, with_separator)
        })
    }

    /// The names of the project's template fields (`schematic.drawing.field_names`): fields
    /// symbols are expected to have, which read as empty where a symbol lacks them.
    pub fn template_field_names(&self) -> Vec<String> {
        self.template_names().map(str::to_owned).collect()
    }

    fn template_names(&self) -> impl Iterator<Item = &str> {
        let names = self.project.file.json.pointer(&["schematic", "drawing", "field_names"]);

        names
            .and_then(|names| names.as_array())
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.get("name")?.as_str())
    }

    /// The symbol use's attributes in `variant`, with those of its sheets.
    pub(crate) fn attributes_in(&self, symbol: usize, variant: Option<&str>) -> Attributes {
        let Some(use_) = self.symbols.get(symbol) else { return Attributes::default() };

        if variant == self.variant() {
            return use_.attributes;
        }

        let data = self.variant_data(symbol, variant);
        symbol_attributes(use_.symbol, data).or(self.sheet_attributes_in(use_.sheet, variant))
    }

    fn variant(&self) -> Option<&str> {
        self.variant.as_deref()
    }

    /// The sheet use's attributes in `variant`, with those of the sheets containing it.
    fn sheet_attributes_in(&self, sheet: usize, variant: Option<&str>) -> Attributes {
        if variant == self.variant() {
            return self.sheets.get(sheet).map(|s| s.attributes).unwrap_or_default();
        }

        let mut all = Attributes::default();
        let mut at = Some(sheet);
        let mut steps = 0;

        while let Some(index) = at
            && steps <= self.sheets.len()
        {
            let use_ = &self.sheets[index];

            if let Some(box_) = use_.sheet {
                all = all.or(sheet_attributes(box_, use_.instance, variant));
            }

            at = use_.parent;
            steps += 1;
        }

        all
    }

    /// The symbol use's instance data for `variant`.
    fn variant_data(&self, symbol: usize, variant: Option<&str>) -> Option<&Variant> {
        let use_ = self.symbols.get(symbol)?;
        variant.and_then(|name| use_.instance?.variants.get(name))
    }

    /// The definition `variant` replaces the symbol use's with, if any.
    fn replacement(&self, symbol: usize, variant: Option<&str>) -> Option<&Symbol> {
        let use_ = self.symbols.get(symbol)?;

        if variant == self.variant() {
            return use_.variant_lib_symbol;
        }

        let schematic = self.sheets.get(use_.sheet)?.schematic?;
        variant_lib_symbol(
            schematic,
            use_.symbol,
            use_.lib_symbol,
            self.variant_data(symbol, variant),
        )
    }

    /// A field's text, resolved (KiCad's `SCH_FIELD::GetShownText` on a symbol).
    fn symbol_field_shown(
        &self,
        run: &Run<'_>,
        symbol: usize,
        index: usize,
        variant: Option<&str>,
        depth: usize,
    ) -> String {
        let use_ = &self.symbols[symbol];
        let Some(property) = use_.symbol.properties.get(index) else { return String::new() };
        let data = self.variant_data(symbol, variant);

        // One of these is copied.
        let written = self.field_as_written(symbol, property, variant);
        let texts = [use_.unit_reference.as_str(), &property.value, written];
        if texts.into_iter().any(|text| run.budget.all().lend_for_text(text).is_err()) {
            return String::new();
        }

        // The field's own text is unescaped; a variant's is used as written.
        let text = if property.name == "Reference" {
            use_.unit_reference.clone()
        } else if data.is_some_and(|data| data.fields.contains_key(&property.name))
            || self.replacement(symbol, variant).is_some_and(|replacement| {
                replacement.property(&property.name).is_some_and(|f| !f.value.is_empty())
            })
        {
            written.to_owned()
        } else {
            unescape(&property.value)
        };

        if !text.contains("${") && !text.contains("@{") {
            return text;
        }

        resolve_text_vars(&text, depth, &run.budget, &|token, depth| {
            self.symbol_var(run, symbol, variant, token, depth + 1)
        })
    }

    /// A field's text in `variant` as written, by name (KiCad's `GetFieldText`).
    fn symbol_field_text(&self, symbol: usize, name: &str, variant: Option<&str>) -> String {
        let property = self.symbols[symbol].symbol.property(name);
        property.map_or("", |field| self.field_as_written(symbol, field, variant)).to_owned()
    }

    fn field_as_written<'a>(
        &'a self,
        symbol: usize,
        property: &'a Property,
        variant: Option<&str>,
    ) -> &'a str {
        field_text(
            property,
            &self.symbols[symbol].base_reference,
            self.variant_data(symbol, variant),
            self.replacement(symbol, variant),
        )
    }

    /// KiCad's `SCH_SYMBOL::ResolveTextVar`.
    fn symbol_var(
        &self,
        run: &Run<'_>,
        symbol: usize,
        variant: Option<&str>,
        token: &str,
        depth: usize,
    ) -> Option<String> {
        let use_ = &self.symbols[symbol];

        let is_result = is_operating_point(token);
        if is_result || NET_FUNCTIONS.iter().any(|f| token.starts_with(f)) {
            match run.nets {
                Nets::Unknown => return None,
                Nets::Pending => return Some(String::new()),
                Nets::Known(_) if is_result => {
                    return Some(self.missing_result(run, symbol, token));
                }
                Nets::Known(_) => {}
            }
        }

        if token.contains(':') {
            return Some(self.cross_reference(run, token, depth + 1));
        }

        for (index, property) in use_.symbol.properties.iter().enumerate() {
            // A field whose text is only a reference to itself stops resolution of any token,
            // leaving the token's name: KiCad checks this before comparing names.
            let own = property.value.bytes().filter(|byte| *byte != b' ');
            let reference = b"${".iter().chain(property.name.as_bytes()).chain(b"}");

            if own.map(|byte| byte.to_ascii_lowercase()).eq(reference.map(u8::to_ascii_lowercase)) {
                return Some(token.to_owned());
            }

            if token.eq_ignore_ascii_case(&property.name) {
                return Some(if property.name == "Reference" {
                    use_.unit_reference.clone()
                } else {
                    self.symbol_field_shown(run, symbol, index, variant, depth + 1)
                });
            }
        }

        if SIM_FIELDS.contains(&token) {
            return Some(String::new());
        }

        if self.template_names().any(|name| token == name || token == name.to_uppercase()) {
            return Some(String::new());
        }

        let flag = |on: bool, text: &str| Some(if on { text.to_owned() } else { String::new() });
        let lib_id = &use_.symbol.lib_id;

        match token {
            "FOOTPRINT_LIBRARY" | "FOOTPRINT_NAME" => {
                let footprint = use_
                    .symbol
                    .properties
                    .iter()
                    .position(|p| p.name == "Footprint")
                    .map(|index| self.symbol_field_shown(run, symbol, index, variant, depth + 1))
                    .unwrap_or_default();
                let mut parts = footprint.split(':').filter(|_| !footprint.is_empty());
                let library = parts.next().unwrap_or_default();
                let name = parts.next().unwrap_or_default();
                return Some(if token == "FOOTPRINT_LIBRARY" { library } else { name }.to_owned());
            }
            "UNIT" => return Some(unit_name(use_.lib_symbol, use_.unit, &self.unit_naming, true)),
            "SHORT_REFERENCE" => return Some(use_.reference.clone()),
            "SYMBOL_LIBRARY" => {
                return Some(lib_id.split_once(':').map_or("", |(lib, _)| lib).to_owned());
            }
            "SYMBOL_NAME" => {
                return Some(lib_id.split_once(':').map_or(lib_id.as_str(), |(_, n)| n).to_owned());
            }
            "SYMBOL_DESCRIPTION" => {
                let description = use_.lib_symbol.and_then(Symbol::description);
                return Some(description.map(unescape).unwrap_or_default());
            }
            "SYMBOL_KEYWORDS" => {
                return Some(
                    use_.lib_symbol.map(|lib| unescape(&lib.keywords)).unwrap_or_default(),
                );
            }
            "SYMBOL_IS_POWER" => return flag(use_.is_power(), "Power Symbol"),
            "SYMBOL_IS_LOCAL_POWER" => {
                let local = use_
                    .lib_symbol
                    .is_some_and(|lib| lib.power == Some(kanga_kicad_symbol::Power::Local));
                return flag(local, "Local Power Symbol");
            }
            "EXCLUDE_FROM_BOM" => {
                return flag(
                    self.attributes_in(symbol, variant).exclude_from_bom,
                    "Excluded from BOM",
                );
            }
            "EXCLUDE_FROM_BOARD" => {
                let excluded = self.attributes_in(symbol, variant).exclude_from_board;
                return flag(excluded, "Excluded from board");
            }
            "EXCLUDE_FROM_SIM" => {
                let excluded = self.attributes_in(symbol, variant).exclude_from_sim;
                return flag(excluded, "Excluded from simulation");
            }
            "DNP" => return flag(self.attributes_in(symbol, variant).dnp, "DNP"),
            _ => {}
        }

        if PIN_FUNCTIONS.iter().any(|f| token.starts_with(f)) {
            return self.pin_function(run, symbol, token);
        }

        // Object properties are not modelled.
        if token.starts_with("PROPERTY.") {
            return None;
        }

        self.sheet_var(run, use_.sheet, token, depth + 1)
    }

    /// What a symbol shows for the result of a simulation when there is none: `--`, or `?` for one
    /// of a pin that its simulation model does not have.
    ///
    /// Models are not read, so all pins of a symbol that has one are taken to be in it.
    fn missing_result(&self, run: &Run<'_>, symbol: usize, token: &str) -> String {
        let use_ = &self.symbols[symbol];
        let pin = token.strip_prefix("OP:").map(|rest| rest.split('.').next().unwrap_or_default());
        let Some(pin) = pin.map(str::to_lowercase).filter(|pin| !pin.is_empty() && pin != "power")
        else {
            return "--".to_owned();
        };

        let pins = self.shown_pins(run, symbol);
        let is_set = |name| use_.symbol.property(name).is_some_and(|field| !field.value.is_empty());
        let prefix = use_.reference.chars().next().unwrap_or_default();
        // Two-pin parts with these references have a model made from their value.
        let has_model = ["Sim.Device", "Sim.Library", "Sim.Name"].into_iter().any(is_set)
            || (pins.len() == 2 && "RLCVI".contains(prefix) && is_set("Value"));
        let found = pins.iter().any(|placed| {
            let name = placed.alternate.unwrap_or(&placed.pin.name);
            name.to_lowercase() == pin || placed.pin.number.to_lowercase() == pin
        });
        if has_model && found { "--" } else { "?" }.to_owned()
    }

    /// The pins of a symbol use's unit and body style.
    fn shown_pins(&self, run: &Run<'_>, symbol: usize) -> Vec<PlacedPin<'_>> {
        let use_ = &self.symbols[symbol];
        let unit = u32::try_from(use_.unit).unwrap_or(0);
        let body_style = u32::try_from(use_.symbol.body_style).unwrap_or(0);
        let pins = use_.lib_symbol.map(|lib| use_.placed_pins(lib, run.budget.all()));
        let pins = pins.unwrap_or_default();
        pins.into_iter().filter(|pin| pin.part.is_part_of(unit, body_style)).collect()
    }

    /// What `NET_NAME(n)`, `SHORT_NET_NAME(n)`, or `NET_CLASS(n)` gives for a pin of a symbol use,
    /// which is empty if the pin is not on a net.
    fn net_function(&self, run: &Run<'_>, symbol: usize, number: &str, token: &str) -> String {
        let Nets::Known(nets) = run.nets else { return String::new() };
        let sheet = self.symbols[symbol].sheet;
        let pin = self.shown_pins(run, symbol).into_iter().find(|pin| pin.pin.number == number);
        let Some(pin) = pin else { return String::new() };

        if token.starts_with("SHORT_NET_NAME(") {
            let name = nets.short_net_name(sheet, pin.uuid).unwrap_or_default();
            if name.to_lowercase().starts_with("unconnected") { "NC" } else { name }.to_owned()
        } else {
            let name = if token.starts_with("NET_CLASS(") {
                nets.net_class(sheet, pin.uuid)
            } else {
                nets.net_name(sheet, pin.uuid)
            };
            name.unwrap_or_default().to_owned()
        }
    }

    /// The functions of a pin number, in [`PIN_FUNCTIONS`].
    fn pin_function(&self, run: &Run<'_>, symbol: usize, token: &str) -> Option<String> {
        let use_ = &self.symbols[symbol];
        let number = token.split_once('(').map_or("", |(_, rest)| rest);
        let number = number.rsplit_once(')').map_or(number, |(inside, _)| inside);
        let lib = use_.lib_symbol?;
        let is_net = NET_FUNCTIONS.iter().any(|f| token.starts_with(f));
        let all_pins = || {
            lib.units.iter().flat_map(|unit| {
                unit.items.iter().filter_map(|item| item.as_pin()).map(move |pin| (unit, pin))
            })
        };
        let alternates =
            |pin: &Pin| pin.alternates.keys().map(String::as_str).collect::<Vec<_>>().join(", ");

        if ["REFERENCE(", "SHORT_REFERENCE(", "UNIT("].iter().any(|f| token.starts_with(f)) {
            let (unit, _) = all_pins().find(|(_, pin)| pin.number == number)?;
            let unit = i32::try_from(unit.unit).unwrap_or(0);

            return Some(if token.starts_with("REFERENCE(") {
                if unit == 0 {
                    use_.reference.clone()
                } else {
                    let suffix = &self.sheets[use_.sheet].ref_suffix;
                    let name = unit_name(use_.lib_symbol, unit, &self.unit_naming, false);
                    format!("{}{name}{suffix}", use_.base_reference)
                }
            } else if token.starts_with("SHORT_REFERENCE(") {
                use_.reference.clone()
            } else if unit == 0 {
                String::new()
            } else {
                unit_name(use_.lib_symbol, unit, &self.unit_naming, false)
            });
        }

        // The pins of the unit and body style shown come first.
        let own_unit = u32::try_from(use_.unit).unwrap_or(0);
        let body_style = u32::try_from(use_.symbol.body_style).unwrap_or(0);
        let shown = |unit: &kanga_kicad_symbol::Unit| unit.is_part_of(own_unit, body_style);

        if let Some((_, pin)) = all_pins().find(|(unit, pin)| shown(unit) && pin.number == number) {
            if is_net {
                return Some(self.net_function(run, symbol, number, token));
            }

            return Some(if token.starts_with("PIN_NAME(") {
                selected_alternate(use_.symbol, &pin.number).unwrap_or_else(|| pin.name.clone())
            } else if token.starts_with("PIN_BASE_NAME(") {
                pin.name.clone()
            } else {
                alternates(pin)
            });
        }

        let Some((unit, pin)) = all_pins().find(|(_, pin)| pin.number == number) else {
            return Some(format!("<Unresolved: pin {number}>"));
        };

        if token.starts_with("PIN_BASE_NAME(") {
            return Some(pin.name.clone());
        } else if token.starts_with("PIN_ALT_LIST(") {
            return Some(alternates(pin));
        }

        // Another unit's pin: find where that unit is placed.
        let unit = i32::try_from(unit.unit).unwrap_or(0);
        let placed = self
            .symbols
            .iter()
            .position(|other| other.reference == use_.reference && other.unit == unit);

        let Some(placed) = placed else {
            let name = unit_name(use_.lib_symbol, unit, &self.unit_naming, false);
            return Some(format!("<Unit {name} not placed>"));
        };

        if is_net {
            return Some(self.net_function(run, placed, number, token));
        }

        Some(
            selected_alternate(self.symbols[placed].symbol, &pin.number)
                .unwrap_or_else(|| pin.name.clone()),
        )
    }

    /// KiCad's `SCH_SHEET::ResolveTextVar`, for the sheet use `sheet`.
    fn sheet_var(&self, run: &Run<'_>, sheet: usize, token: &str, depth: usize) -> Option<String> {
        let use_ = self.sheets.get(sheet)?;

        if token.contains(':') {
            return Some(self.cross_reference(run, token, depth + 1));
        }

        match use_.sheet {
            Some(box_) => {
                for property in &box_.properties {
                    let name = match property.name.as_str() {
                        SHEET_NAME_FIELD => "SHEETNAME",
                        SHEET_FILE_FIELD => "SHEETFILE",
                        name => name,
                    };

                    if token == name {
                        return Some(self.sheet_field_shown(run, sheet, &property.name, depth + 1));
                    }
                }
            }
            None if token == "SHEETNAME" => return Some(use_.path.name.clone()),
            None if token == "SHEETFILE" => return Some(use_.path.file.clone()),
            None => {}
        }

        if let Some(value) =
            use_.schematic.and_then(|s| self.title_block_var(run, &s.title_block, token))
        {
            return Some(value);
        }

        let flag = |on: bool, text: &str| Some(if on { text.to_owned() } else { String::new() });

        match token {
            "#" => return Some(use_.path.page.clone()),
            "##" => return Some(self.sheets.len().to_string()),
            "SHEETPATH" => return Some(self.sheet_path_text(run, sheet, depth + 1)),
            "EXCLUDE_FROM_BOM" => {
                return flag(use_.attributes.exclude_from_bom, "Excluded from BOM");
            }
            "EXCLUDE_FROM_BOARD" => {
                return flag(use_.attributes.exclude_from_board, "Excluded from board");
            }
            "EXCLUDE_FROM_SIM" => {
                return flag(use_.attributes.exclude_from_sim, "Excluded from simulation");
            }
            "DNP" => return flag(use_.attributes.dnp, "DNP"),
            _ => {}
        }

        match use_.parent {
            Some(parent) => self.sheet_var(run, parent, token, depth + 1),
            None => self.schematic_var(run, sheet, token),
        }
    }

    /// A sheet box's field, resolved (KiCad's `SCH_FIELD::GetShownText` on a sheet).
    fn sheet_field_shown(&self, run: &Run<'_>, sheet: usize, name: &str, depth: usize) -> String {
        let use_ = &self.sheets[sheet];
        let Some(property) = use_.sheet.and_then(|b| b.properties.iter().find(|p| p.name == name))
        else {
            return String::new();
        };

        // The variant's text is used as written; the field's own is unescaped.
        let overridden = (name != SHEET_REF_SUFFIX_FIELD)
            .then(|| self.variant().and_then(|v| use_.instance?.variants.get(v)?.fields.get(name)))
            .flatten();
        let written = overridden.unwrap_or(&property.value);
        if run.budget.all().lend_for_text(written).is_err() {
            return String::new();
        }
        let text = overridden.cloned().unwrap_or_else(|| unescape(&property.value));

        if !text.contains("${") && !text.contains("@{") {
            return text;
        }

        resolve_text_vars(&text, depth, &run.budget, &|token, depth| {
            self.sheet_var(run, sheet, token, depth + 1)
        })
    }

    /// KiCad's `SCH_SHEET_PATH::PathHumanReadable`: `/`, then the name of each sheet below the
    /// top level (and the top-level sheet's, if the project has several), each followed by `/`.
    fn sheet_path_text(&self, run: &Run<'_>, sheet: usize, depth: usize) -> String {
        let mut chain = Vec::new();
        let mut at = Some(sheet);

        while let Some(index) = at
            && chain.len() <= self.sheets.len()
        {
            chain.push(index);
            at = self.sheets[index].parent;
        }

        chain.reverse();
        let mut text = String::from("/");

        for (position, &index) in chain.iter().enumerate() {
            let use_ = &self.sheets[index];

            if position == 0 {
                if self.project.top_level.len() > 1 {
                    text.push_str(&use_.path.name);
                    text.push('/');
                }

                continue;
            }

            // KiCad shows the name (`FOR_GUI`), removing escapes, so an escaped reference in a
            // sheet name is expanded by the next pass over the text using the path.
            text.push_str(&finalize(self.sheet_field_shown(run, index, SHEET_NAME_FIELD, depth)));
            text.push('/');
        }

        text
    }

    /// KiCad's `SCHEMATIC::ResolveTextVar`, for the top-level sheet use `sheet`.
    fn schematic_var(&self, run: &Run<'_>, sheet: usize, token: &str) -> Option<String> {
        let use_ = self.sheets.get(sheet)?;
        let root_file = self.project.top_level.first().map(String::as_str).unwrap_or_default();

        match token {
            "#" => return Some(use_.path.page.clone()),
            "##" => return Some(self.sheets.len().to_string()),
            "SHEETPATH" => return Some(self.sheet_path_text(run, sheet, 0)),
            "SHEETNAME" => return Some(use_.path.name.clone()),
            "FILENAME" => return Some(root_file.rsplit('/').next().unwrap_or_default().to_owned()),
            "FILEPATH" => return Some(root_file.to_owned()),
            "PROJECTNAME" => return Some(self.project.name.clone()),
            "VARIANTNAME" | "VARIANT" => return Some(self.variant.clone().unwrap_or_default()),
            _ => {}
        }

        if let Some(value) =
            use_.schematic.and_then(|s| self.title_block_var(run, &s.title_block, token))
        {
            return Some(value);
        }

        self.project_var(token)
    }

    /// KiCad's `TITLE_BLOCK::TextVarResolver`: the title block's entries, with the project's
    /// variables in them expanded (each charged to the run's budget).
    fn title_block_var(
        &self,
        run: &Run<'_>,
        title_block: &TitleBlock,
        token: &str,
    ) -> Option<String> {
        let value = match token {
            "ISSUE_DATE" => &title_block.date,
            "CURRENT_DATE" => return self.current_date.clone(),
            "CURRENT_TIME_HH_MM_SS" => return self.current_time.clone(),
            "REVISION" => &title_block.revision,
            "TITLE" => &title_block.title,
            "COMPANY" => &title_block.company,
            _ => {
                let index = token
                    .strip_prefix("COMMENT")
                    .filter(|n| n.len() == 1)
                    .and_then(|n| n.parse::<usize>().ok())
                    .filter(|n| (1..=9).contains(n))?;
                title_block.comments.get(index - 1)?
            }
        };
        run.budget.all().lend_for_text(value).ok()?;

        let value = expand_text_vars(value, 0, &|token| {
            self.project_var(token).and_then(|value| run.budget.charge(value))
        });
        (value != format!("${{{token}}}")).then_some(value)
    }

    /// KiCad's `PROJECT::TextVarResolver`.
    fn project_var(&self, token: &str) -> Option<String> {
        match token {
            "PROJECTNAME" => Some(self.project.name.clone()),
            "CURRENT_DATE" => self.current_date.clone(),
            "CURRENT_TIME_HH_MM_SS" => self.current_time.clone(),
            _ => self.text_variables.get(token).cloned(),
        }
    }

    /// KiCad's `SCHEMATIC::ResolveCrossReference`: `REF:FIELD` or `REF:FIELD:VARIANT`, where
    /// `REF` is a symbol's or sheet's UUID (or path of UUIDs) or a symbol's reference.
    ///
    /// Depth grows through each resolver as in KiCad, so a target's own nested references can
    /// run out of depth and come back unresolved, to be resolved by the referring symbol's next
    /// pass, as KiCad does.
    fn cross_reference(&self, run: &Run<'_>, token: &str, depth: usize) -> String {
        let (reference, remainder) = token.split_once(':').unwrap_or((token, ""));
        let (field, variant) = match remainder.split_once(':') {
            Some((field, variant)) => (field, Some(variant)),
            None => (remainder, None),
        };

        let uuids: Option<Vec<Uuid>> =
            reference.split('/').filter(|s| !s.is_empty()).map(|s| s.parse().ok()).collect();

        if let Some(uuids) = uuids.filter(|uuids| !uuids.is_empty())
            && let Some((&uuid, sheet_path)) = uuids.split_last()
        {
            let in_path = |path: &[Uuid]| sheet_path.is_empty() || path == sheet_path;
            let symbol = self
                .symbols
                .iter()
                .position(|s| s.symbol.uuid == uuid && in_path(&self.sheets[s.sheet].path.path.0))
                .or_else(|| self.symbols.iter().position(|s| s.symbol.uuid == uuid));

            if let Some(symbol) = symbol {
                return self.resolve_on_symbol(run, symbol, field, variant, depth);
            }

            let sheet = self
                .sheets
                .iter()
                .position(|s| s.sheet.is_some_and(|b| b.uuid == uuid) && in_path(parent_of(s)))
                .or_else(|| {
                    self.sheets.iter().position(|s| s.sheet.is_some_and(|b| b.uuid == uuid))
                });

            if let Some(sheet) = sheet {
                return self.sheet_var(run, sheet, remainder, depth + 1).unwrap_or_else(|| {
                    let name = &self.sheets[sheet].path.name;
                    format!("<Unresolved: {name}:{remainder}>")
                });
            }
        }

        // A unit's reference (U1A) names that unit; a package's (U1), any of its units.
        let parts = self
            .symbols
            .iter()
            .enumerate()
            .filter(|(_, s)| s.lib_symbol.is_some() && !s.reference.starts_with('#'));
        let mut found = None;

        for (index, symbol) in parts {
            if symbol.unit_reference == reference {
                found = Some(index);
                break;
            }

            if found.is_none() && symbol.reference == reference {
                found = Some(index);
            }
        }

        match found {
            Some(symbol) => self.resolve_on_symbol(run, symbol, field, variant, depth),
            None => format!("<Unresolved: {reference}>"),
        }
    }

    /// Resolves `field` on the symbol use `symbol` in `variant` (none if not given), for a
    /// cross-reference.
    fn resolve_on_symbol(
        &self,
        run: &Run<'_>,
        symbol: usize,
        field: &str,
        variant: Option<&str>,
        depth: usize,
    ) -> String {
        self.symbol_var(run, symbol, variant, field, depth + 1)
            .unwrap_or_else(|| format!("<Unresolved: {}:{field}>", self.symbols[symbol].reference))
    }

    /// The field `name`'s text as written in `variant` for a symbol use, unresolved. Used by
    /// bills of materials, which resolve it themselves.
    pub fn field_text_in(
        &self,
        symbol: usize,
        name: &str,
        variant: Option<&str>,
    ) -> Option<String> {
        let use_ = self.symbols.get(symbol)?;
        use_.symbol.property(name)?;
        Some(self.symbol_field_text(symbol, name, variant))
    }
}

/// The path of the sheet containing a sheet use (the path its sheet box's instance is keyed by).
fn parent_of<'s>(sheet: &'s crate::DesignSheet<'_>) -> &'s [Uuid] {
    let path = &sheet.path.path.0;
    &path[..path.len().saturating_sub(1)]
}

/// The alternate function selected for pin `number` of a placed symbol.
fn selected_alternate(
    symbol: &kanga_kicad_schematic::PlacedSymbol,
    number: &str,
) -> Option<String> {
    symbol.alternate_of(number).map(str::to_owned)
}

/// Whether `token` asks for a simulation result: `OP`, optionally with `:pin` and
/// `.precision` and `range` (KiCad's `^OP(:[^.]*)?(.([0-9])?([a-zA-Z]*))?$`).
fn is_operating_point(token: &str) -> bool {
    let Some(rest) = token.strip_prefix("OP") else { return false };
    let rest = match rest.strip_prefix(':') {
        Some(pin) => pin.find('.').map_or("", |at| &pin[at..]),
        None => rest,
    };
    is_result_format(rest)
}

/// Whether a variable of a label asks for a simulation result: `OP`, optionally with `.precision`
/// and `range`, as in `OP.3mV` (KiCad's `^OP(.([0-9])?([a-zA-Z]*))?$`). Unlike symbols, labels have
/// no pins to choose from.
pub fn is_label_operating_point(name: &str) -> bool {
    name.strip_prefix("OP").is_some_and(is_result_format)
}

/// Whether `rest` is nothing, or a separator, a precision, and a range, all but the first of which
/// can be left out.
fn is_result_format(rest: &str) -> bool {
    if rest.is_empty() {
        return true;
    }

    // `.` in KiCad's pattern matches any one character.
    let mut chars = rest.chars();
    chars.next();
    let rest = chars.as_str();
    let rest = rest.strip_prefix(|c: char| c.is_ascii_digit()).unwrap_or(rest);
    rest.chars().all(|c| c.is_ascii_alphabetic())
}

/// What everything that one resolution does shares.
struct Run<'a> {
    budget: TextBudget<'a>,
    nets: Nets<'a>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operating_points() {
        // KiCad's pattern also takes `OPEN`, reading `E` as the separator.
        for token in ["OP", "OP:1", "OP:out.3V", "OP.2mA", "OP:power", "OPx", "OPEN"] {
            assert!(is_operating_point(token), "{token}");
        }

        for token in ["OP.2m3", "VALUE", "OP:1.2.3", "XOP"] {
            assert!(!is_operating_point(token), "{token}");
        }

        for token in ["OP", "OP.3mV", "OP:1", "OP:out"] {
            assert!(is_label_operating_point(token), "{token}");
        }

        for token in ["OP:out.3V", "OP:R1", "VALUE"] {
            assert!(!is_label_operating_point(token), "{token}");
        }
    }
}
