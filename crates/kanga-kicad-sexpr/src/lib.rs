//! Reading and writing the S-expression syntax used by KiCad's file formats (`.kicad_pcb`,
//! `.kicad_sch`, `.kicad_sym`, `.kicad_mod`, `.kicad_wks`, `.kicad_dru`, `*-lib-table`, ...).
//!
//! This crate deals with syntax: it turns text into a tree of [`Value`]s and back. It knows
//! nothing about what any particular list means; typed data models are layered on top of it by
//! implementing [`FromSexpr`] and [`ToSexpr`] (see the [`convert`] module).
//!
//! # Fidelity
//!
//! The goal is that a file written by KiCad, parsed and written back unchanged by this crate, is
//! byte-for-byte identical to the original. To that end:
//!
//! - Tokenization follows KiCad's `DSNLEXER` (in non-Specctra mode): the same whitespace set, the
//!   same rule for telling numbers from symbols, the same escape sequences in quoted strings, and
//!   the same `#` line comments. Library tables, which KiCad reads with a different grammar, are
//!   supported through [`StringSyntax::LibraryTable`].
//! - Atoms remember whether they were a bare symbol, a number, or a quoted string. Numbers keep
//!   their original text, so `1.270` is not rewritten as `1.27`.
//! - Output goes through [`prettify`], a direct port of KiCad's `KICAD_FORMAT::Prettify`, with
//!   its quirks intact, and new numbers are formatted as KiCad formats them (see [`number`]).
//!
//! Things that are *not* preserved: whitespace (it is always regenerated, as KiCad does), the
//! escaping style of quoted strings (KiCad only ever writes `\n`, `\r`, `\\` and `\"`), and
//! comments that are not at the top level (KiCad discards these too).
//!
//! # Example
//!
//! ```
//! use kanga_kicad_sexpr::{FormatMode, parse};
//!
//! let value = parse(r#"(at 1.27 -2.54 90) "#).unwrap();
//! let list = value.as_list().unwrap();
//! assert_eq!(list.head(), Some("at"));
//! assert_eq!(list.args()[0].as_f64(), Some(1.27));
//! assert_eq!(value.to_kicad_string(FormatMode::Normal), "(at 1.27 -2.54 90)\n");
//! ```

pub mod convert;
pub mod number;

mod error;
mod parse;
mod prettify;
mod span;
mod value;
mod write;

pub use {
    convert::{
        Context, DecodeError, DecodeErrorKind, EncodeError, Entry, FileFormat, Flag, FromSexpr,
        ListDecoder, ReadError, ToSexpr, from_str, pair, shorten,
    },
    error::{BuildError, ParseError, ParseErrorKind},
    parse::{
        MAX_DEPTH, ParseOptions, StringSyntax, parse, parse_document, parse_document_with,
        parse_with,
    },
    prettify::{FormatMode, prettify},
    span::{Location, Locator, Span},
    value::{Atom, AtomKind, Comment, Document, Item, List, Value},
};
