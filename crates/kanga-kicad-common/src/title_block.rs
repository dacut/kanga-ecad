//! Title blocks.

use {
    crate::util::{pair, single},
    kanga_kicad_sexpr::{
        Context, DecodeError, EncodeError, FromSexpr, List, ListDecoder, ToSexpr, Value,
    },
};

/// The number of numbered comments in a title block.
pub const COMMENT_COUNT: usize = 9;

/// A drawing's title block: `(title_block (title "Amp") (rev "B") (comment 1 "Draft"))`.
#[derive(Clone, Debug, Default, Eq, Hash, PartialEq)]
pub struct TitleBlock {
    /// `(title ...)`.
    pub title: String,

    /// `(date ...)`.
    pub date: String,

    /// `(rev ...)`.
    pub revision: String,

    /// `(company ...)`.
    pub company: String,

    /// `(comment 1 ...)` through `(comment 9 ...)`.
    pub comments: [String; COMMENT_COUNT],
}

impl TitleBlock {
    /// Whether every entry is empty. KiCad does not write an empty title block, so owners should
    /// skip it in that case.
    pub fn is_empty(&self) -> bool {
        [&self.title, &self.date, &self.revision, &self.company]
            .into_iter()
            .chain(&self.comments)
            .all(String::is_empty)
    }
}

/// Reads `(title_block ...)` as KiCad's `parseTITLE_BLOCK` does.
impl FromSexpr for TitleBlock {
    fn from_sexpr(value: &Value, ctx: &Context) -> Result<Self, DecodeError> {
        let mut d = ListDecoder::new(value, "title_block")?;
        let mut block = Self::default();

        for child in d.children() {
            let mut child = child?;

            match child.head() {
                "title" => block.title = single(child, ctx)?,
                "date" => block.date = single(child, ctx)?,
                "rev" => block.revision = single(child, ctx)?,
                "company" => block.company = single(child, ctx)?,

                "comment" => {
                    let number_value = child.peek().unwrap_or(child.value());
                    let number: usize = child.next::<u8>(ctx)?.into();

                    let Some(slot) = number.checked_sub(1).and_then(|i| block.comments.get_mut(i))
                    else {
                        return Err(DecodeError::invalid(
                            format!("invalid title block comment number {number}"),
                            number_value,
                        ));
                    };

                    *slot = child.single(ctx)?;
                }

                _ => return Err(child.unexpected()),
            }
        }

        Ok(block)
    }
}

/// Writes `(title_block ...)` as KiCad's `TITLE_BLOCK::Format` does, omitting empty entries.
impl ToSexpr for TitleBlock {
    fn to_sexpr(&self, ctx: &Context) -> Result<Value, EncodeError> {
        let mut list = List::named("title_block")?;

        for (name, text) in [
            ("title", &self.title),
            ("date", &self.date),
            ("rev", &self.revision),
            ("company", &self.company),
        ] {
            if !text.is_empty() {
                list.push(pair(name, text, ctx)?);
            }
        }

        for (number, text) in (1u8..).zip(&self.comments) {
            if !text.is_empty() {
                list.push(
                    List::named("comment")?.with(number.to_sexpr(ctx)?).with(text.to_sexpr(ctx)?),
                );
            }
        }

        Ok(list.into())
    }
}

#[cfg(test)]
mod tests {
    use {super::*, kanga_kicad_sexpr::parse};

    const CTX: Context = Context::new(0);

    fn decode(src: &str) -> Result<TitleBlock, DecodeError> {
        TitleBlock::from_sexpr(&parse(src).unwrap(), &CTX)
    }

    #[test]
    fn round_trip() {
        let src = "(title_block (title \"Amp\") (date \"2026-11-29\") (rev \"B\") (company \"Kanga\") \
                   (comment 1 \"Draft\") (comment 9 \"Last\"))";
        let block = decode(src).unwrap();
        assert_eq!(block.comments[0], "Draft");
        assert_eq!(block.comments[8], "Last");
        assert_eq!(block.to_sexpr(&CTX).unwrap(), parse(src).unwrap());
    }

    #[test]
    fn empty_entries_omitted() {
        let block = decode("(title_block (title \"\") (rev 3))").unwrap();
        assert_eq!(block.revision, "3");
        assert_eq!(block.to_sexpr(&CTX).unwrap().to_string(), "(title_block (rev \"3\"))");
        assert!(TitleBlock::default().is_empty());
        assert!(!block.is_empty());
    }

    #[test]
    fn errors() {
        assert!(decode("(title_block (comment 0 \"x\"))").is_err());
        assert!(decode("(title_block (comment 10 \"x\"))").is_err());
        assert!(decode("(title_block (comment 1))").is_err());
        assert!(decode("(title_block (title))").is_err());
        assert!(decode("(title_block (author \"x\"))").is_err());
    }
}
