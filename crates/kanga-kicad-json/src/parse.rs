//! A JSON parser following nlohmann's rules, with comments allowed (KiCad's `IGNORE_COMMENTS`).

use {
    crate::{Json, MAX_DEPTH, ParseError},
    std::collections::BTreeMap,
};

pub(crate) fn parse(source: &str) -> Result<Json, ParseError> {
    let mut parser = Parser { source, bytes: source.as_bytes(), pos: 0 };

    // nlohmann skips a UTF-8 byte order mark.
    if source.starts_with('\u{feff}') {
        parser.pos = 3;
    }

    let value = parser.value(0)?;
    parser.skip_whitespace()?;

    if parser.pos < parser.bytes.len() {
        return Err(parser.error("unexpected content after the value"));
    }

    Ok(value)
}

struct Parser<'a> {
    source: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl Parser<'_> {
    fn error(&self, message: &str) -> ParseError {
        ParseError::new(message, self.source, self.pos)
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    /// Skips whitespace and `//` or `/* */` comments.
    fn skip_whitespace(&mut self) -> Result<(), ParseError> {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\n' | b'\r') => self.pos += 1,
                Some(b'/') => match self.bytes.get(self.pos + 1) {
                    Some(b'/') => {
                        self.pos += 2;

                        while self.peek().is_some_and(|b| b != b'\n' && b != b'\r') {
                            self.pos += 1;
                        }
                    }
                    Some(b'*') => {
                        let start = self.pos;
                        self.pos += 2;

                        loop {
                            match self.peek() {
                                None => {
                                    self.pos = start;
                                    return Err(self.error("unterminated comment"));
                                }
                                Some(b'*') if self.bytes.get(self.pos + 1) == Some(&b'/') => {
                                    self.pos += 2;
                                    break;
                                }
                                Some(_) => self.pos += 1,
                            }
                        }
                    }
                    _ => return Err(self.error("invalid comment")),
                },
                _ => return Ok(()),
            }
        }
    }

    fn expect_literal(&mut self, literal: &str, value: Json) -> Result<Json, ParseError> {
        if self.source[self.pos..].starts_with(literal) {
            self.pos += literal.len();
            Ok(value)
        } else {
            Err(self.error("invalid literal"))
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, ParseError> {
        self.skip_whitespace()?;

        match self.peek() {
            None => Err(self.error("unexpected end of input")),
            Some(b'n') => self.expect_literal("null", Json::Null),
            Some(b't') => self.expect_literal("true", Json::Bool(true)),
            Some(b'f') => self.expect_literal("false", Json::Bool(false)),
            Some(b'"') => self.string().map(Json::String),
            Some(b'[') => self.array(depth),
            Some(b'{') => self.object(depth),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => Err(self.error("unexpected character")),
        }
    }

    fn enter(&self, depth: usize) -> Result<usize, ParseError> {
        if depth >= MAX_DEPTH {
            return Err(self.error("arrays and objects nested too deeply"));
        }

        Ok(depth + 1)
    }

    fn array(&mut self, depth: usize) -> Result<Json, ParseError> {
        let depth = self.enter(depth)?;
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_whitespace()?;

        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Json::Array(items));
        }

        loop {
            items.push(self.value(depth)?);
            self.skip_whitespace()?;

            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Json::Array(items));
                }
                _ => return Err(self.error("expected ',' or ']'")),
            }
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json, ParseError> {
        let depth = self.enter(depth)?;
        self.pos += 1;
        let mut members = BTreeMap::new();
        self.skip_whitespace()?;

        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Json::Object(members));
        }

        loop {
            self.skip_whitespace()?;

            if self.peek() != Some(b'"') {
                return Err(self.error("expected a string key"));
            }

            let key = self.string()?;
            self.skip_whitespace()?;

            if self.peek() != Some(b':') {
                return Err(self.error("expected ':'"));
            }

            self.pos += 1;

            // A repeated key keeps its last value.
            let value = self.value(depth)?;
            members.insert(key, value);
            self.skip_whitespace()?;

            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Json::Object(members));
                }
                _ => return Err(self.error("expected ',' or '}'")),
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, ParseError> {
        let digits = self
            .source
            .get(self.pos..self.pos + 4)
            .filter(|d| d.bytes().all(|b| b.is_ascii_hexdigit()));

        match digits {
            Some(digits) => {
                self.pos += 4;
                u32::from_str_radix(digits, 16).map_err(|_| self.error("invalid \\u escape"))
            }
            None => Err(self.error("invalid \\u escape")),
        }
    }

    fn string(&mut self) -> Result<String, ParseError> {
        let start = self.pos;
        self.pos += 1;
        let mut out = String::new();

        loop {
            let run_start = self.pos;

            while self.peek().is_some_and(|b| b != b'"' && b != b'\\' && b >= 0x20) {
                self.pos += 1;
            }

            out.push_str(&self.source[run_start..self.pos]);

            match self.peek() {
                None => {
                    self.pos = start;
                    return Err(self.error("unterminated string"));
                }
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.pos += 1;
                    let escape = self.peek().ok_or_else(|| self.error("unterminated string"))?;
                    self.pos += 1;

                    match escape {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let mut code = self.hex4()?;

                            if (0xD800..0xDC00).contains(&code) {
                                if !self.source[self.pos..].starts_with("\\u") {
                                    return Err(self.error("unpaired surrogate"));
                                }

                                self.pos += 2;
                                let low = self.hex4()?;

                                if !(0xDC00..0xE000).contains(&low) {
                                    return Err(self.error("unpaired surrogate"));
                                }

                                code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                            } else if (0xDC00..0xE000).contains(&code) {
                                return Err(self.error("unpaired surrogate"));
                            }

                            out.push(
                                char::from_u32(code)
                                    .ok_or_else(|| self.error("invalid \\u escape"))?,
                            );
                        }
                        _ => {
                            self.pos -= 1;
                            return Err(self.error("invalid escape"));
                        }
                    }
                }
                Some(_) => return Err(self.error("control character in string")),
            }
        }
    }

    fn number(&mut self) -> Result<Json, ParseError> {
        let start = self.pos;
        let negative = self.peek() == Some(b'-');

        if negative {
            self.pos += 1;
        }

        let digits = |p: &mut Self| {
            let begin = p.pos;

            while p.peek().is_some_and(|b| b.is_ascii_digit()) {
                p.pos += 1;
            }

            p.pos - begin
        };

        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                digits(self);
            }
            _ => return Err(self.error("invalid number")),
        }

        let mut is_float = false;

        if self.peek() == Some(b'.') {
            self.pos += 1;
            is_float = true;

            if digits(self) == 0 {
                return Err(self.error("invalid number"));
            }
        }

        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            is_float = true;

            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }

            if digits(self) == 0 {
                return Err(self.error("invalid number"));
            }
        }

        // A leading zero may not be followed by more digits.
        if self.peek().is_some_and(|b| b.is_ascii_digit()) {
            return Err(self.error("invalid number"));
        }

        let text = &self.source[start..self.pos];

        if !is_float {
            if negative {
                if let Ok(n) = text.parse::<i64>() {
                    return Ok(Json::Int(n));
                }
            } else if let Ok(n) = text.parse::<u64>() {
                return Ok(Json::UInt(n));
            }
        }

        // As nlohmann's parser: a value too large for a double is an error (one too small becomes
        // zero).
        match text.parse::<f64>() {
            Ok(value) if value.is_finite() => Ok(Json::Float(value)),
            Ok(_) => Err(ParseError::new("number overflow", self.source, start)),
            Err(_) => Err(ParseError::new("invalid number", self.source, start)),
        }
    }
}
