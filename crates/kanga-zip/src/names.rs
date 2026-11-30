//! Decoding entry names.

use crate::crc::crc32;

/// Code page 437's characters for bytes 0x80 to 0xff, which ZIP assumes for names not marked as
/// UTF-8.
const CP437_HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";

/// The Info-ZIP Unicode Path extra field, holding a UTF-8 name for a name in another encoding.
const UNICODE_PATH: u16 = 0x7075;

/// Decodes a name: as UTF-8 if flagged so, from a Unicode Path extra field that matches it, as
/// UTF-8 if it is valid UTF-8 anyway (many tools write UTF-8 without saying), or else as code
/// page 437.
pub(crate) fn decode(raw: &[u8], utf8: bool, extra: &[(u16, &[u8])]) -> String {
    if utf8 {
        return String::from_utf8_lossy(raw).into_owned();
    }

    let unicode = extra.iter().find(|(id, _)| *id == UNICODE_PATH).and_then(|(_, data)| {
        let (&version, rest) = data.split_first()?;
        let (crc, name) = rest.split_at_checked(4)?;
        let crc = u32::from_le_bytes(crc.try_into().ok()?);
        (version == 1 && crc == crc32(raw)).then(|| std::str::from_utf8(name).ok())?
    });

    // A Unicode Path field is explicit, so it comes before guessing that the name is UTF-8.
    if let Some(name) = unicode {
        return name.to_owned();
    }

    if let Ok(name) = std::str::from_utf8(raw) {
        return name.to_owned();
    }

    let high: Vec<char> = CP437_HIGH.chars().collect();
    raw.iter()
        .map(|&b| {
            if b < 0x80 {
                char::from(b)
            } else {
                high.get(usize::from(b - 0x80)).copied().unwrap_or('?')
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodings() {
        assert_eq!(CP437_HIGH.chars().count(), 128);
        assert_eq!(decode(b"plain.txt", false, &[]), "plain.txt");
        assert_eq!(decode("Größe.txt".as_bytes(), false, &[]), "Größe.txt");
        assert_eq!(decode(b"Gr\x94\xe1e.txt", false, &[]), "Größe.txt");

        let raw = b"\x81ber.txt";
        let mut field = vec![1];
        field.extend_from_slice(&crc32(raw).to_le_bytes());
        field.extend_from_slice("Über.txt".as_bytes());
        assert_eq!(decode(raw, false, &[(UNICODE_PATH, &field)]), "Über.txt");

        // An ASCII fallback name with a Unicode Path field takes the field's name.
        let mut field = vec![1];
        field.extend_from_slice(&crc32(b"Uber.txt").to_le_bytes());
        field.extend_from_slice("Über.txt".as_bytes());
        assert_eq!(decode(b"Uber.txt", false, &[(UNICODE_PATH, &field)]), "Über.txt");

        // A stale Unicode Path field (for another name) is ignored.
        assert_eq!(decode(b"\x81x", false, &[(UNICODE_PATH, &field)]), "üx");
    }
}
