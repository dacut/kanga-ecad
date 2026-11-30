//! Reading archives through their central directory.

use crate::{Method, ZipEntry, ZipError, ZipTime, names};

const LOCAL_HEADER: u32 = 0x0403_4b50;
const CENTRAL_HEADER: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
const ZIP64_END: u32 = 0x0606_4b50;
const ZIP64_LOCATOR: u32 = 0x0706_4b50;

/// The ZIP64 extended information extra field.
const ZIP64_EXTRA: u16 = 0x0001;

/// A value in a 16- or 32-bit field meaning "see the ZIP64 record".
const MAX16: u16 = 0xffff;
const MAX32: u32 = 0xffff_ffff;

/// The fixed sizes of records.
const END_SIZE: usize = 22;
const ZIP64_END_SIZE: usize = 56;
const LOCATOR_SIZE: usize = 20;
const CENTRAL_SIZE: usize = 46;
const LOCAL_SIZE: usize = 30;

/// Unix, in the "version made by" field's high byte.
const HOST_UNIX: u16 = 3;

fn malformed(what: &str) -> ZipError {
    ZipError::Malformed(what.to_owned())
}

/// Little-endian fields of a byte slice, with every access checked.
#[derive(Clone, Copy)]
struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn slice(self, at: u64, len: u64) -> Option<&'a [u8]> {
        let start = usize::try_from(at).ok()?;
        let end = start.checked_add(usize::try_from(len).ok()?)?;
        self.0.get(start..end)
    }

    fn array<const N: usize>(self, at: u64) -> Option<[u8; N]> {
        self.slice(at, N as u64)?.try_into().ok()
    }

    fn u16(self, at: u64) -> Option<u16> {
        self.array(at).map(u16::from_le_bytes)
    }

    fn u32(self, at: u64) -> Option<u32> {
        self.array(at).map(u32::from_le_bytes)
    }

    fn u64(self, at: u64) -> Option<u64> {
        self.array(at).map(u64::from_le_bytes)
    }
}

/// Where the central directory is, as the end records give it.
struct Directory {
    count: u64,
    size: u64,
    offset: u64,

    /// Where the directory actually ends: at the ZIP64 end record if there is one, else at the
    /// end record.
    end: u64,
}

pub(crate) fn read(data: &[u8]) -> Result<Vec<ZipEntry>, ZipError> {
    let bytes = Bytes(data);
    let directory = find_directory(bytes)?;

    // Data before the archive (as in a self-extracting archive) moves everything by the
    // difference between where the directory is and where the end record says it is.
    let start = directory
        .end
        .checked_sub(directory.size)
        .ok_or_else(|| malformed("central directory size"))?;
    let shift =
        start.checked_sub(directory.offset).ok_or_else(|| malformed("central directory offset"))?;

    let mut entries = Vec::with_capacity(
        usize::try_from(directory.count.min(directory.size / CENTRAL_SIZE as u64)).unwrap_or(0),
    );
    let mut at = start;

    for _ in 0..directory.count {
        let (entry, next) = read_entry(bytes, at, shift)?;
        entries.push(entry);
        at = next;
    }

    Ok(entries)
}

/// Finds the end of central directory record, searching back over a comment of up to 64 KiB.
fn find_directory(bytes: Bytes) -> Result<Directory, ZipError> {
    let len = bytes.0.len();
    let last = len.checked_sub(END_SIZE).ok_or(ZipError::NotZip)?;
    let first = last.saturating_sub(usize::from(MAX16));

    let end = (first..=last)
        .rev()
        .find(|&at| {
            let at = at as u64;
            bytes.u32(at) == Some(END)
                && bytes
                    .u16(at + 20)
                    .is_some_and(|comment| at as usize + END_SIZE + usize::from(comment) <= len)
        })
        .ok_or(ZipError::NotZip)? as u64;

    let field16 = |offset| bytes.u16(end + offset).ok_or_else(|| malformed("end record"));
    let field32 = |offset| bytes.u32(end + offset).ok_or_else(|| malformed("end record"));

    if field16(4)? != 0 || field16(6)? != 0 {
        return Err(ZipError::Unsupported("archives on several disks".to_owned()));
    }

    let mut directory = Directory {
        count: u64::from(field16(10)?),
        size: u64::from(field32(12)?),
        offset: u64::from(field32(16)?),
        end,
    };

    // A ZIP64 end record, found through the locator just before the end record.
    if let Some(locator) = end.checked_sub(LOCATOR_SIZE as u64)
        && bytes.u32(locator) == Some(ZIP64_LOCATOR)
    {
        let recorded = bytes.u64(locator + 8).ok_or_else(|| malformed("ZIP64 locator"))?;

        // The record is where the locator says, or (with data before the archive) just
        // before the locator.
        let zip64 = [Some(recorded), locator.checked_sub(ZIP64_END_SIZE as u64)]
            .into_iter()
            .flatten()
            .find(|&at| bytes.u32(at) == Some(ZIP64_END))
            .ok_or_else(|| malformed("ZIP64 end record"))?;

        let field = |offset| bytes.u64(zip64 + offset).ok_or_else(|| malformed("ZIP64 end record"));
        directory =
            Directory { count: field(32)?, size: field(40)?, offset: field(48)?, end: zip64 };
    }

    Ok(directory)
}

/// Reads the central directory header at `at`, and the entry's data through its local header.
/// Returns the entry and where the next header starts.
fn read_entry(bytes: Bytes, at: u64, shift: u64) -> Result<(ZipEntry, u64), ZipError> {
    let header =
        |offset| bytes.u16(at + offset).ok_or_else(|| malformed("central directory header"));
    let header32 =
        |offset| bytes.u32(at + offset).ok_or_else(|| malformed("central directory header"));

    if header32(0)? != CENTRAL_HEADER {
        return Err(malformed("central directory header signature"));
    }

    let made_by = header(4)?;
    let flags = header(8)?;
    let method = header(10)?;
    let (time, date) = (header(12)?, header(14)?);
    let crc32 = header32(16)?;
    let mut stored_size = u64::from(header32(20)?);
    let mut size = u64::from(header32(24)?);
    let (name_len, extra_len, comment_len) =
        (u64::from(header(28)?), u64::from(header(30)?), u64::from(header(32)?));
    let external = header32(38)?;
    let mut offset = u64::from(header32(42)?);

    let name_at = at + CENTRAL_SIZE as u64;
    let raw_name = bytes.slice(name_at, name_len).ok_or_else(|| malformed("entry name"))?;
    let extra =
        bytes.slice(name_at + name_len, extra_len).ok_or_else(|| malformed("extra field"))?;
    let fields = extra_fields(extra);

    // ZIP64 values follow in this order, each only if its 32-bit field is saturated.
    if let Some((_, mut zip64)) = fields.iter().find(|(id, _)| *id == ZIP64_EXTRA).copied() {
        for value in [&mut size, &mut stored_size, &mut offset] {
            if *value == u64::from(MAX32)
                && let Some((field, rest)) = zip64.split_first_chunk::<8>()
            {
                *value = u64::from_le_bytes(*field);
                zip64 = rest;
            }
        }
    }

    let name = names::decode(raw_name, flags & 0x0800 != 0, &fields);

    // The data follows the local header, whose name and extra field may differ in length from
    // the central directory's.
    let local = offset.checked_add(shift).ok_or_else(|| malformed("entry offset"))?;
    let local_field = |offset| {
        bytes.u16(local + offset).ok_or_else(|| malformed(&format!("{name}: local header")))
    };

    if bytes.u32(local) != Some(LOCAL_HEADER) {
        return Err(malformed(&format!("{name}: local header signature")));
    }

    let data_at =
        local + LOCAL_SIZE as u64 + u64::from(local_field(26)?) + u64::from(local_field(28)?);
    let stored = bytes
        .slice(data_at, stored_size)
        .ok_or_else(|| malformed(&format!("{name}: data")))?
        .to_vec();

    let entry = ZipEntry {
        name,
        modified: ZipTime::from_dos(time, date),
        method: Method::from_code(method),
        crc32,
        size,
        stored,
        // Traditional (bit 0) or strong (bit 6) encryption.
        encrypted: flags & 0x0041 != 0,
        unix_mode: (made_by >> 8 == HOST_UNIX && external >> 16 != 0).then_some(external >> 16),
    };

    Ok((entry, name_at + name_len + extra_len + comment_len))
}

/// Splits an extra field into its (ID, data) blocks, ignoring a malformed tail.
fn extra_fields(mut extra: &[u8]) -> Vec<(u16, &[u8])> {
    let mut fields = Vec::new();

    while let Some((header, rest)) = extra.split_first_chunk::<4>() {
        let id = u16::from_le_bytes([header[0], header[1]]);
        let len = usize::from(u16::from_le_bytes([header[2], header[3]]));
        let Some((data, rest)) = rest.split_at_checked(len) else { break };
        fields.push((id, data));
        extra = rest;
    }

    fields
}
