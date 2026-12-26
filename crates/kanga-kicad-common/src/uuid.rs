//! UUIDs (KiCad's `KIID`).

use {
    kanga_kicad_sexpr::{
        Atom, Context, DecodeError, EncodeError, FromSexpr, ToSexpr, Value, shorten,
    },
    std::{error::Error, fmt, str::FromStr},
};

/// A 128-bit identifier, as KiCad uses to identify objects (`KIID`).
///
/// It is written as a quoted, lowercase, hyphenated string such as
/// `"5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e"`.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Uuid(pub [u8; 16]);

impl Uuid {
    /// The all-zero UUID, which KiCad uses to mean "none".
    pub const NIL: Self = Self([0; 16]);

    /// Whether this is [`NIL`](Self::NIL).
    pub fn is_nil(&self) -> bool {
        *self == Self::NIL
    }

    /// Advances to the next UUID, as KiCad's `KIID::Increment` does: the bytes, read as one
    /// big-endian number, plus one (wrapping around after the largest).
    pub fn increment(&mut self) {
        for byte in self.0.iter_mut().rev() {
            *byte = byte.wrapping_add(1);

            if *byte != 0 {
                break;
            }
        }
    }

    /// The UUID KiCad derives from a legacy 32-bit timestamp ID: zeros, then the timestamp in
    /// the last four bytes.
    pub fn from_legacy_timestamp(timestamp: u32) -> Self {
        let mut bytes = [0; 16];
        bytes[12..].copy_from_slice(&timestamp.to_be_bytes());
        Self(bytes)
    }

    /// Makes up a UUID for something that has none, given what it is part of (`self`) and a key
    /// that tells it apart from the other parts. The same input always gives the same UUID.
    ///
    /// It is of version 8, for private use, which KiCad never writes, so it cannot be mistaken for
    /// one from a file.
    pub fn derive(self, key: impl IntoIterator<Item = u8>) -> Self {
        // FNV-1a, which is simple, and good enough for the few things that need this.
        let mut hash = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d_u128;
        for byte in self.0.into_iter().chain(key) {
            hash ^= u128::from(byte);
            hash = hash.wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b);
        }

        let mut bytes = hash.to_be_bytes();
        bytes[6] = bytes[6] & 0x0f | 0x80;
        bytes[8] = bytes[8] & 0x3f | 0x80;
        Self(bytes)
    }
}

/// Parses a UUID the way KiCad's `KIID` constructor does:
///
/// - One to eight hex digits are a legacy timestamp (see
///   [`from_legacy_timestamp`](Uuid::from_legacy_timestamp)).
/// - Otherwise, 32 hex digits in either case, optionally hyphenated as `8-4-4-4-12` and
///   optionally enclosed in braces.
///
/// KiCad replaces a malformed UUID with a random one; this is an error instead.
impl FromStr for Uuid {
    type Err = ParseUuidError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let error = || ParseUuidError(shorten(s).into_owned());

        if !s.is_empty() && s.len() <= 8 && s.bytes().all(|b| b.is_ascii_hexdigit()) {
            let timestamp = u32::from_str_radix(s, 16).map_err(|_| error())?;
            return Ok(Self::from_legacy_timestamp(timestamp));
        }

        let inner = match s.strip_prefix('{') {
            Some(rest) => rest.strip_suffix('}').ok_or_else(error)?,
            None => s,
        };

        let hex: Vec<u8> = if inner.len() == 36 {
            let dashes_ok =
                inner.char_indices().all(|(i, c)| (c == '-') == matches!(i, 8 | 13 | 18 | 23));

            if !dashes_ok {
                return Err(error());
            }

            inner.bytes().filter(|&b| b != b'-').collect()
        } else if inner.len() == 32 {
            inner.bytes().collect()
        } else {
            return Err(error());
        };

        // `from_str_radix` would also accept a sign, as in `+1`.
        if !hex.iter().all(u8::is_ascii_hexdigit) {
            return Err(error());
        }

        let mut bytes = [0; 16];

        for (byte, pair) in bytes.iter_mut().zip(hex.as_chunks::<2>().0) {
            let pair = std::str::from_utf8(pair).map_err(|_| error())?;
            *byte = u8::from_str_radix(pair, 16).map_err(|_| error())?;
        }

        Ok(Self(bytes))
    }
}

/// Lowercase and hyphenated, as KiCad writes UUIDs.
impl fmt::Display for Uuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, byte) in self.0.iter().enumerate() {
            if matches!(i, 4 | 6 | 8 | 10) {
                f.write_str("-")?;
            }

            write!(f, "{byte:02x}")?;
        }

        Ok(())
    }
}

/// Reads a UUID from any atom (KiCad has written them both quoted and bare).
impl FromSexpr for Uuid {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let text = String::from_sexpr(value, ctx)?;
        text.parse().map_err(|e: ParseUuidError| DecodeError::invalid(e.to_string(), value))
    }
}

/// Writes a quoted string.
impl ToSexpr for Uuid {
    fn to_sexpr(&self, _ctx: &Context) -> Result<Value, EncodeError> {
        Ok(Atom::string(self.to_string()).into())
    }
}

/// An error parsing a [`Uuid`], with the start of the text that is not one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParseUuidError(String);

impl fmt::Display for ParseUuidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid UUID {:?}", self.0)
    }
}

impl Error for ParseUuidError {}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_sexpr::parse};

    const TEXT: &str = "5c0f6ac6-5e0c-4c8c-9a6b-2f8d3b3f6a7e";

    #[test]
    fn increment() {
        let mut uuid = Uuid::from_legacy_timestamp(0x1ff);
        uuid.increment();
        assert_eq!(uuid, Uuid::from_legacy_timestamp(0x200));

        let mut last = Uuid([0xff; 16]);
        last.increment();
        assert_eq!(last, Uuid::NIL);
    }

    #[test]
    fn parsing() {
        let uuid: Uuid = TEXT.parse().unwrap();
        assert_eq!(uuid.to_string(), TEXT);
        assert_eq!("5C0F6AC6-5E0C-4C8C-9A6B-2F8D3B3F6A7E".parse(), Ok(uuid));
        assert_eq!("5c0f6ac65e0c4c8c9a6b2f8d3b3f6a7e".parse(), Ok(uuid));
        assert_eq!(format!("{{{TEXT}}}").parse(), Ok(uuid));

        let legacy: Uuid = "5E8A3C1D".parse().unwrap();
        assert_eq!(legacy.to_string(), "00000000-0000-0000-0000-00005e8a3c1d");
        assert_eq!("a1".parse(), Ok(Uuid::from_legacy_timestamp(0xa1)));

        for bad in [
            "",
            "xyz",
            "5c0f6ac6-5e0c4-c8c-9a6b-2f8d3b3f6a7e",
            "{5c0f6ac6",
            "g".repeat(32).as_str(),
            "+1".repeat(16).as_str(),
            "+1+1+1+1-+1+1-+1+1-+1+1-+1+1+1+1+1+1",
        ] {
            assert!(bad.parse::<Uuid>().is_err(), "{bad}");
        }
    }

    #[test]
    fn sexpr() {
        let ctx = Context::new(0);
        let quoted = parse(&format!("\"{TEXT}\"")).unwrap();
        let uuid = Uuid::from_sexpr(&quoted, &ctx).unwrap();
        assert_eq!(uuid.to_sexpr(&ctx).unwrap(), quoted);
        assert_eq!(Uuid::from_sexpr(&parse(TEXT).unwrap(), &ctx).unwrap(), uuid);
        assert!(Uuid::from_sexpr(&parse("\"nope\"").unwrap(), &ctx).is_err());
        assert!(Uuid::NIL.is_nil());
    }
}
