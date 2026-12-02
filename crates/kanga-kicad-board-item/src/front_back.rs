//! Settings given separately for the front and back of a pad or via.

use kanga_kicad_sexpr::{Atom, AtomKind, DecodeError, EncodeError, List, ListDecoder, Value};

/// A setting for each side of a pad or via, such as whether the solder mask covers it:
/// `(tenting (front yes) (back none))`.
///
/// `None` follows the board's setting.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct FrontBack {
    /// The front's setting.
    pub front: Option<bool>,

    /// The back's setting.
    pub back: Option<bool>,
}

impl FrontBack {
    /// Both sides set to `value`.
    pub const fn both(value: Option<bool>) -> Self {
        Self { front: value, back: value }
    }

    /// Whether either side is set.
    pub const fn is_set(self) -> bool {
        self.front.is_some() || self.back.is_some()
    }

    /// Reads `(name (front yes) (back none))` as KiCad's `parseFrontBackOptBool` does. With
    /// `legacy`, as for tenting, the older form `(tenting front back)` is also read, which names
    /// the sides that are set (`none` for neither).
    pub fn decode(mut d: ListDecoder<'_>, legacy: bool) -> Result<Self, DecodeError> {
        let mut setting = Self::default();

        while let Some(value) = d.next_value() {
            match value {
                Value::Atom(atom) if legacy && atom.kind() == AtomKind::Symbol => {
                    match atom.text() {
                        "front" => setting.front = Some(true),
                        "back" => setting.back = Some(true),
                        "none" => setting = Self::default(),
                        _ => return Err(DecodeError::expected("front, back, or none", value)),
                    }
                }
                Value::Atom(_) => {
                    return Err(DecodeError::expected("(front ...) or (back ...)", value));
                }
                Value::List(_) => {
                    let mut side = ListDecoder::any(value)?;
                    let target = match side.head() {
                        "front" => &mut setting.front,
                        "back" => &mut setting.back,
                        _ => return Err(side.unexpected()),
                    };
                    let flag = side.next_value().ok_or_else(|| side.missing("yes, no, or none"))?;
                    *target = match flag.as_symbol() {
                        Some("yes") => Some(true),
                        Some("no") => Some(false),
                        Some("none") => None,
                        _ => return Err(DecodeError::expected("yes, no, or none", flag)),
                    };
                    side.finish()?;
                }
            }
        }

        Ok(setting)
    }

    /// Builds `(name (front ...) (back ...))`, as KiCad writes both sides.
    pub fn encode(self, name: &str) -> Result<List, EncodeError> {
        let side = |side: &str, setting: Option<bool>| -> Result<List, EncodeError> {
            Ok(List::named(side)?.with(Atom::symbol(opt_bool_keyword(setting))?))
        };

        Ok(List::named(name)?.with(side("front", self.front)?).with(side("back", self.back)?))
    }
}

/// KiCad's keyword for an optional flag: `yes`, `no`, or `none`.
pub(crate) const fn opt_bool_keyword(value: Option<bool>) -> &'static str {
    match value {
        Some(true) => "yes",
        Some(false) => "no",
        None => "none",
    }
}

/// Reads `yes`, `no`, or `none` as KiCad's `parseOptBool` does.
pub(crate) fn decode_opt_bool(value: &Value) -> Result<Option<bool>, DecodeError> {
    match value.as_symbol() {
        Some("yes") => Ok(Some(true)),
        Some("no") => Ok(Some(false)),
        Some("none") => Ok(None),
        _ => Err(DecodeError::expected("yes, no, or none", value)),
    }
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_sexpr::parse};

    fn decode(src: &str, legacy: bool) -> Result<FrontBack, DecodeError> {
        let value = parse(src).unwrap();
        FrontBack::decode(ListDecoder::any(&value).unwrap(), legacy)
    }

    #[test]
    fn forms() {
        let setting = decode("(tenting (front yes) (back none))", false).unwrap();
        assert_eq!(setting, FrontBack { front: Some(true), back: None });
        assert_eq!(
            Value::from(setting.encode("tenting").unwrap()).to_string(),
            "(tenting (front yes) (back none))"
        );
        assert_eq!(
            decode("(plugging (back no))", false).unwrap(),
            FrontBack { front: None, back: Some(false) }
        );

        // The legacy form names the sides that are set.
        assert_eq!(
            decode("(tenting front)", true).unwrap(),
            FrontBack { front: Some(true), back: None }
        );
        assert_eq!(decode("(tenting front back none)", true).unwrap(), FrontBack::default());
        assert!(decode("(covering front)", false).is_err());
        assert!(decode("(tenting sideways)", true).is_err());
        assert!(decode("(tenting (front maybe))", false).is_err());
        assert!(decode("(tenting (top yes))", false).is_err());
        assert!(decode("(tenting (front))", false).is_err());
    }
}
