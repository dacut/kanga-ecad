//! References to nets.

use kanga_kicad_sexpr::{
    Atom, AtomKind, Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr, Value,
};

/// The net an item is connected to: `(net "GND")`.
///
/// Files before version `20251028` named nets by number, `(net 3)`, with numbers defined in the
/// board's net list. Those are kept as [`NetRef::Number`] for the board to resolve; items read
/// from current files always have [`NetRef::Name`].
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum NetRef {
    /// A net by name.
    Name(String),

    /// A net by its number in a legacy board's net list.
    Number(u32),
}

impl NetRef {
    /// Reads `(net ...)` as KiCad's `parseNet` does: a number is a legacy net number and anything
    /// else a name. Net 0 and the empty name are KiCad's "no net", read as `None`.
    pub fn decode(d: ListDecoder<'_>, ctx: &Context) -> Result<Option<Self>, DecodeError> {
        let value: Value = d.clone().single_value()?;

        let net = match value.as_atom() {
            Some(atom) if atom.kind() == AtomKind::Number => {
                let number = i64::from_sexpr(&value, ctx)?;
                u32::try_from(number).ok().filter(|&n| n > 0).map(Self::Number)
            }
            Some(_) => Some(String::from_sexpr(&value, ctx)?)
                .filter(|name| !name.is_empty())
                .map(Self::Name),
            None => return Err(DecodeError::expected("a net name", &value)),
        };

        Ok(net)
    }

    /// Builds `(net ...)`.
    pub fn encode(&self, ctx: &Context) -> Result<List, EncodeError> {
        let value = match self {
            Self::Name(name) => name.to_sexpr(ctx)?,
            Self::Number(number) => Atom::number(number.to_string())?.into(),
        };

        Ok(List::named("net")?.with(value))
    }
}

/// Reading the single value of a list without decoding it.
trait SingleValue {
    fn single_value(self) -> Result<Value, DecodeError>;
}

impl SingleValue for ListDecoder<'_> {
    fn single_value(mut self) -> Result<Value, DecodeError> {
        let value = self.next_value().cloned().ok_or_else(|| self.missing("a net"))?;
        self.finish()?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_sexpr::parse};

    const CTX: Context = Context::new(0);

    fn decode(src: &str) -> Result<Option<NetRef>, DecodeError> {
        let value = parse(src).unwrap();
        NetRef::decode(ListDecoder::new(&value, "net").unwrap(), &CTX)
    }

    #[test]
    fn forms() {
        assert_eq!(decode("(net \"GND\")").unwrap(), Some(NetRef::Name("GND".into())));
        assert_eq!(decode("(net GND)").unwrap(), Some(NetRef::Name("GND".into())));
        assert_eq!(decode("(net \"3\")").unwrap(), Some(NetRef::Name("3".into())));
        assert_eq!(decode("(net 3)").unwrap(), Some(NetRef::Number(3)));
        assert_eq!(decode("(net 0)").unwrap(), None);
        assert_eq!(decode("(net -1)").unwrap(), None);
        assert_eq!(decode("(net \"\")").unwrap(), None);
        assert!(decode("(net)").is_err());
        assert!(decode("(net 1 \"GND\")").is_err());
        assert!(decode("(net (x))").is_err());

        let net = NetRef::Name("/a b".into());
        assert_eq!(Value::from(net.encode(&CTX).unwrap()).to_string(), "(net \"/a b\")");
    }
}
