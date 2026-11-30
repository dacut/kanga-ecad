//! ZIP archives, read and written in memory.
//!
//! ```
//! use kanga_zip::{ZipArchive, ZipEntry};
//!
//! let mut archive = ZipArchive::new();
//! archive.insert(ZipEntry::new("notes/readme.txt", b"Hello, world. Hello, world. Hello!"));
//! archive.insert(ZipEntry::stored("mimetype", b"text/plain"));
//!
//! let bytes = archive.to_bytes().unwrap();
//! let read = ZipArchive::read(&bytes).unwrap();
//! assert_eq!(read.get("notes/readme.txt").unwrap().data().unwrap(), b"Hello, world. Hello, world. Hello!");
//! ```
//!
//! This covers what archives of files need and nothing that needs a file system or a clock, so
//! it works the same in WebAssembly: entries are stored or deflated; ZIP64 archives (over 4 GiB
//! or 65,535 entries) are read and written; archives with data before them (such as
//! self-extracting ones) are read; and names are decoded as UTF-8, from Info-ZIP Unicode Path
//! fields, or as code page 437. Entries compressed with other methods are kept and written back
//! unchanged, but cannot be read; encrypted entries can be listed, but neither read nor written.
//! Malformed input gives an error, never a panic.
//!
//! An entry keeps its data as stored, so copying an archive does not recompress anything, and
//! [`ZipEntry::data`] checks the CRC-32 of what it decompresses.

mod crc;
mod names;
mod read;
mod time;
mod write;

use std::{error::Error, fmt};

pub use {crc::crc32, time::ZipTime};

/// Deflate's compression level for new entries (zlib's default).
const LEVEL: u8 = 6;

/// How an entry's data is stored.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Method {
    /// As is.
    Stored,

    /// Compressed with Deflate.
    Deflated,

    /// Another method, by its ZIP code; such entries can be copied but not read.
    Other(u16),
}

impl Method {
    /// The method's ZIP code.
    pub fn code(self) -> u16 {
        match self {
            Self::Stored => 0,
            Self::Deflated => 8,
            Self::Other(code) => code,
        }
    }

    fn from_code(code: u16) -> Self {
        match code {
            0 => Self::Stored,
            8 => Self::Deflated,
            code => Self::Other(code),
        }
    }
}

/// A file or directory in an archive.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ZipEntry {
    name: String,
    modified: ZipTime,
    method: Method,
    crc32: u32,
    size: u64,
    stored: Vec<u8>,
    encrypted: bool,
    unix_mode: Option<u32>,

    /// The general-purpose flags as read; zero for new entries.
    flags: u16,
}

impl ZipEntry {
    /// A file holding `data`, compressed with Deflate unless that would not make it smaller.
    pub fn new(name: impl Into<String>, data: &[u8]) -> Self {
        let compressed = miniz_oxide::deflate::compress_to_vec(data, LEVEL);

        if compressed.len() < data.len() {
            Self::with_stored(name.into(), Method::Deflated, crc32(data), data.len(), compressed)
        } else {
            Self::stored(name, data)
        }
    }

    /// A file holding `data` uncompressed.
    pub fn stored(name: impl Into<String>, data: &[u8]) -> Self {
        Self::with_stored(name.into(), Method::Stored, crc32(data), data.len(), data.to_vec())
    }

    /// A directory. A `/` is added to the name if it does not end with one.
    pub fn directory(name: impl Into<String>) -> Self {
        let mut name = name.into();

        if !name.ends_with('/') {
            name.push('/');
        }

        Self::with_stored(name, Method::Stored, 0, 0, Vec::new())
    }

    fn with_stored(name: String, method: Method, crc32: u32, size: usize, stored: Vec<u8>) -> Self {
        Self {
            name,
            modified: ZipTime::MIN,
            method,
            crc32,
            size: size as u64,
            stored,
            encrypted: false,
            unix_mode: None,
            flags: 0,
        }
    }

    /// Returns this entry with its modification time set.
    pub fn with_modified(mut self, modified: ZipTime) -> Self {
        self.modified = modified;
        self
    }

    /// Returns this entry with its Unix permissions and file type (as in `st_mode`) set.
    pub fn with_unix_mode(mut self, mode: u32) -> Self {
        self.unix_mode = Some(mode);
        self
    }

    /// Returns this entry with another name.
    pub fn with_name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// The entry's name: its path in the archive, with `/` separators (and a trailing `/` for a
    /// directory). It is as recorded, so it may be unsafe to use as a path as it is.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// When the file was last modified.
    pub fn modified(&self) -> ZipTime {
        self.modified
    }

    /// How the data is stored.
    pub fn method(&self) -> Method {
        self.method
    }

    /// The CRC-32 of the data.
    pub fn crc32(&self) -> u32 {
        self.crc32
    }

    /// The size of the data.
    pub fn size(&self) -> u64 {
        self.size
    }

    /// The size of the data as stored.
    pub fn stored_size(&self) -> u64 {
        self.stored.len() as u64
    }

    /// Whether this is a directory.
    pub fn is_dir(&self) -> bool {
        self.name.ends_with('/')
    }

    /// Whether the data is encrypted (which this crate can neither read nor write).
    pub fn is_encrypted(&self) -> bool {
        self.encrypted
    }

    /// The Unix permissions and file type, if recorded.
    pub fn unix_mode(&self) -> Option<u32> {
        self.unix_mode
    }

    /// The data, decompressed and checked against its CRC-32.
    pub fn data(&self) -> Result<Vec<u8>, ZipError> {
        let corrupt = |what: &str| ZipError::Corrupt(format!("{}: {what}", self.name));

        if self.encrypted {
            return Err(ZipError::Unsupported(format!("{}: encrypted", self.name)));
        }

        let size =
            usize::try_from(self.size).map_err(|_| corrupt("too large for this platform"))?;

        let data = match self.method {
            Method::Stored => self.stored.clone(),
            Method::Deflated => {
                miniz_oxide::inflate::decompress_to_vec_with_limit(&self.stored, size)
                    .map_err(|e| corrupt(&format!("cannot inflate ({:?})", e.status)))?
            }
            Method::Other(code) => {
                return Err(ZipError::Unsupported(format!(
                    "{}: compression method {code}",
                    self.name
                )));
            }
        };

        if data.len() != size {
            return Err(corrupt(&format!("{} bytes instead of {size}", data.len())));
        }

        if crc32(&data) != self.crc32 {
            return Err(corrupt("checksum mismatch"));
        }

        Ok(data)
    }
}

/// An archive: its entries, in order.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ZipArchive {
    entries: Vec<ZipEntry>,
}

impl ZipArchive {
    /// An empty archive.
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads an archive from its bytes, using its central directory. Entries' data is not
    /// checked until it is read.
    pub fn read(bytes: &[u8]) -> Result<Self, ZipError> {
        read::read(bytes).map(|entries| Self { entries })
    }

    /// The archive's bytes, with entries in order and their sizes in their local headers (no
    /// data descriptors), so it can also be read from start to end.
    pub fn to_bytes(&self) -> Result<Vec<u8>, ZipError> {
        write::write(&self.entries)
    }

    /// The entries, in order. Names need not be unique.
    pub fn entries(&self) -> &[ZipEntry] {
        &self.entries
    }

    /// The entries, in order.
    pub fn into_entries(self) -> Vec<ZipEntry> {
        self.entries
    }

    /// The first entry named `name`.
    pub fn get(&self, name: &str) -> Option<&ZipEntry> {
        self.entries.iter().find(|entry| entry.name == name)
    }

    /// Replaces the first entry with the same name, or adds `entry` at the end.
    pub fn insert(&mut self, entry: ZipEntry) {
        match self.entries.iter_mut().find(|existing| existing.name == entry.name) {
            Some(existing) => *existing = entry,
            None => self.entries.push(entry),
        }
    }

    /// Adds `entry` at the end, even if another has its name.
    pub fn push(&mut self, entry: ZipEntry) {
        self.entries.push(entry);
    }

    /// Removes and returns the first entry named `name`.
    pub fn remove(&mut self, name: &str) -> Option<ZipEntry> {
        let index = self.entries.iter().position(|entry| entry.name == name)?;
        Some(self.entries.remove(index))
    }
}

impl FromIterator<ZipEntry> for ZipArchive {
    fn from_iter<I: IntoIterator<Item = ZipEntry>>(iter: I) -> Self {
        Self { entries: iter.into_iter().collect() }
    }
}

/// An error reading or writing an archive.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ZipError {
    /// The bytes are not a ZIP archive (there is no end of central directory record).
    NotZip,

    /// The archive's structure is broken or truncated.
    Malformed(String),

    /// An entry's data is damaged.
    Corrupt(String),

    /// The archive uses something this crate does not support (multiple disks, encryption, or
    /// a compression method other than Deflate).
    Unsupported(String),
}

impl fmt::Display for ZipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotZip => f.write_str("not a ZIP archive"),
            Self::Malformed(what) => write!(f, "malformed ZIP archive: {what}"),
            Self::Corrupt(what) => write!(f, "corrupt entry {what}"),
            Self::Unsupported(what) => write!(f, "unsupported: {what}"),
        }
    }
}

impl Error for ZipError {}
