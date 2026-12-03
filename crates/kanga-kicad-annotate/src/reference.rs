//! A symbol use's reference as annotation works on it (KiCad's `SCH_REFERENCE`).

use {
    kanga_kicad_common::{Uuid, str_num_cmp},
    kanga_kicad_design::Design,
    std::cmp::Ordering,
};

/// A symbol use being annotated or checked.
#[derive(Clone, Debug)]
pub(crate) struct Reference {
    /// The index in [`Design::symbols`].
    pub symbol: usize,

    /// The reference's letters once split (KiCad's `m_ref`); the whole reference before.
    pub prefix: String,

    /// The number, or -1 if there is none (`m_numRef`).
    pub number: i64,

    /// The number's text as written (`m_numRefStr`).
    pub number_text: String,

    /// Whether the use needs a number (`m_isNew`).
    pub is_new: bool,

    /// Whether annotation has dealt with it (`m_flag`).
    pub done: bool,

    pub unit: i32,

    /// The `Value` field as written, or `~` if empty.
    pub value: String,
    pub lib_id: String,
    pub unit_count: u32,
    pub is_power: bool,

    /// The sheet use's page number as a number.
    pub sheet_number: i64,
    pub x: i64,
    pub y: i64,
    pub uuid: Uuid,

    /// The sheet suffix the reference composes with, if it is annotated (`GetRefSuffix`).
    pub suffix: String,
}

impl Reference {
    /// The reference of symbol use `symbol`, unsplit.
    pub fn new(design: &Design<'_>, symbol: usize) -> Self {
        let use_ = &design.symbols[symbol];
        let value = use_.symbol.value().unwrap_or_default();
        let base = if use_.base_reference.is_empty() { "DefRef?" } else { &use_.base_reference };

        Self {
            symbol,
            prefix: base.to_owned(),
            number: -1,
            number_text: String::new(),
            is_new: false,
            done: false,
            unit: use_.unit,
            value: if value.is_empty() { "~".to_owned() } else { value.to_owned() },
            lib_id: use_.symbol.lib_id.clone(),
            unit_count: use_.unit_count(),
            is_power: use_.is_power(),
            sheet_number: design.sheets[use_.sheet].page_number,
            x: use_.symbol.position.x.to_i64(),
            y: use_.symbol.position.y.to_i64(),
            uuid: use_.symbol.uuid,
            suffix: use_.reference.get(base.len()..).unwrap_or_default().to_owned(),
        }
    }

    /// Splits the reference into letters and number (KiCad's `SCH_REFERENCE::Split`). A
    /// trailing `?`, or a last character that is not a digit, marks it as needing a number.
    pub fn split(&mut self) {
        self.number = -1;
        self.number_text.clear();

        if let Some(prefix) = self.prefix.strip_suffix('?') {
            self.is_new = true;
            self.prefix = prefix.to_owned();
            return;
        }

        if !self.prefix.ends_with(|c: char| c.is_ascii_digit()) {
            self.is_new = true;
            return;
        }

        // KiCad reads the text as bytes, so spaces, control characters, and (as signed chars)
        // non-ASCII characters run on with the digits.
        let in_run = |c: char| c.is_ascii_digit() || c <= ' ' || !c.is_ascii();

        if let Some((at, c)) = self.prefix.char_indices().rev().find(|(_, c)| !in_run(*c)) {
            let split = at + c.len_utf8();
            let rest = self.prefix[split..].to_owned();

            if rest.starts_with(|c: char| c.is_ascii_digit()) {
                self.number = leading_number(&rest);
            }

            self.number_text = rest;
            self.prefix.truncate(split);
        }
    }

    /// The number's text, or `?` if there is none (`GetRefNumber`).
    pub fn number_or_mark(&self) -> &str {
        if self.number < 0 { "?" } else { &self.number_text }
    }

    /// The letters and number with a unit, as annotation tracks units in use
    /// (`buildFullReference`).
    pub fn full(&self, unit: Option<i32>) -> String {
        format!("{}{}..{}", self.prefix, self.number_or_mark(), unit.unwrap_or(self.unit))
    }

    /// The reference annotation writes (KiCad's `SCH_REFERENCE::Annotate`): the letters and
    /// number, or the letters and `?`.
    pub fn written(&self) -> String {
        if self.number < 0 {
            format!("{}?", self.prefix)
        } else {
            format!("{}{}", self.prefix, self.number_text)
        }
    }

    /// The text of number `number` (`formatRefStr`): power symbols' are written with a leading
    /// zero.
    pub fn format_number(&self, number: i64) -> String {
        if self.is_power { format!("0{number}") } else { number.to_string() }
    }

    /// Orders by letters, naturally and ignoring case, then exactly (`CompareRef`).
    pub fn compare_ref(&self, other: &Self) -> Ordering {
        str_num_cmp(&self.prefix, &other.prefix, true).then_with(|| self.prefix.cmp(&other.prefix))
    }

    /// Orders by value, naturally, then exactly (`CompareValue`).
    pub fn compare_value(&self, other: &Self) -> Ordering {
        str_num_cmp(&self.value, &other.value, false).then_with(|| self.value.cmp(&other.value))
    }

    /// Whether the two are the same symbol on the same sheet use (`IsSameInstance`).
    pub fn same_instance(&self, other: &Self) -> bool {
        self.symbol == other.symbol
    }
}

/// `atoi`: the number the text starts with, saturating.
fn leading_number(text: &str) -> i64 {
    text.chars()
        .take_while(char::is_ascii_digit)
        .fold(0i64, |n, d| n.saturating_mul(10).saturating_add(i64::from(d as u8 - b'0')))
        .min(i64::from(i32::MAX))
}
