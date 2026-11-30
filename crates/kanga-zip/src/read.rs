//! Reading archives through their central directory.

use {
    crate::{Method, ZipEntry, ZipError, ZipTime, names},
    std::ops::Range,
};

const LOCAL_HEADER: u32 = 0x0403_4b50;
const CENTRAL_HEADER: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
const ZIP64_END: u32 = 0x0606_4b50;
const ZIP64_LOCATOR: u32 = 0x0706_4b50;

/// How many possible end records are tried.
const MAX_CANDIDATES: usize = 8;

/// The optional digital signature record, which may follow the central directory's headers.
const SIGNATURE: u32 = 0x0505_4b50;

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

    /// Where the end record is.
    record: u64,
}

/// A central directory as read from one possible end record: its entries (each without its
/// data, and where that data is), and the parts of the input the archive occupies.
struct Reading {
    end: u64,
    entries: Vec<(ZipEntry, Range<u64>)>,
    occupied: Vec<Range<u64>>,
}

pub(crate) fn read(data: &[u8]) -> Result<Vec<ZipEntry>, ZipError> {
    let bytes = Bytes(data);
    let mut readings = Vec::new();
    let mut first_error = None;

    // A comment, or an entry's data, may hold what looks like an end record, so every candidate
    // is read. With more than are tried, the real one may be among those left out.
    let candidates = end_records(bytes);

    if candidates.len() > MAX_CANDIDATES {
        return Err(malformed(&format!(
            "more than {MAX_CANDIDATES} possible end records, so which ends the archive is unclear"
        )));
    }

    for end in candidates {
        match find_directory(bytes, end).and_then(|directory| read_directory(bytes, &directory)) {
            Ok(reading) => readings.push(reading),
            Err(error) => {
                first_error.get_or_insert(error);
            }
        }
    }

    // One inside another's entries or directory is part of that archive's data, not its end.
    // Of the rest, the first in the order tried is taken; failing that (each inside another),
    // the first.
    let inside_another = |i: usize| {
        let end = readings[i].end;
        readings
            .iter()
            .enumerate()
            .any(|(j, other)| j != i && other.occupied.iter().any(|range| range.contains(&end)))
    };
    let chosen = (0..readings.len()).find(|&i| !inside_another(i)).unwrap_or(0);

    let Some(reading) = readings.into_iter().nth(chosen) else {
        return Err(first_error.unwrap_or(ZipError::NotZip));
    };

    // The data is copied only now, so that candidates not taken cost no memory for it.
    reading
        .entries
        .into_iter()
        .map(|(mut entry, range)| {
            entry.stored = bytes
                .slice(range.start, range.end - range.start)
                .ok_or_else(|| malformed(&format!("{}: data", entry.name)))?
                .to_vec();
            Ok(entry)
        })
        .collect()
}

/// Reads the entries of the central directory described by `directory`.
fn read_directory(bytes: Bytes, directory: &Directory) -> Result<Reading, ZipError> {
    let data = bytes.0;

    // Data before the archive (as in a self-extracting archive) moves everything by the
    // difference between where the directory is and where the end record says it is.
    let start = directory
        .end
        .checked_sub(directory.size)
        .ok_or_else(|| malformed("central directory size"))?;
    let shift =
        start.checked_sub(directory.offset).ok_or_else(|| malformed("central directory offset"))?;

    let capacity =
        usize::try_from(directory.count.min(directory.size / CENTRAL_SIZE as u64)).unwrap_or(0);
    let mut entries = Vec::with_capacity(capacity);
    let mut occupied = Vec::with_capacity(capacity + 1);
    let mut at = start;

    // Entries' data does not overlap, so all of it fits in the input. Holding to that keeps
    // headers that share data from multiplying the memory used.
    let mut budget = data.len() as u64;

    for _ in 0..directory.count {
        let (entry, local, data, next) = read_entry(bytes, at, shift, &mut budget)?;
        occupied.push(local..data.end);
        entries.push((entry, data));
        at = next;
    }

    // The entries fill the directory, but for an optional signature record at its end.
    let signed = bytes.u32(at) == Some(SIGNATURE)
        && bytes.u16(at + 4).is_some_and(|size| at + 6 + u64::from(size) == directory.end);

    if at != directory.end && !signed {
        return Err(malformed("the entry count does not match the central directory's size"));
    }

    // The directory, and any ZIP64 end record and locator, up to the end record.
    occupied.push(start..directory.record);
    Ok(Reading { end: directory.record, entries, occupied })
}

/// The places an end of central directory record may be, within the last 64 KiB (its comment's
/// limit), in the order to try them. First those whose comment runs exactly to the end of the
/// input, earliest first: a later one is inside the earlier one's comment. Then, tolerating data
/// after the archive, those whose comment merely fits, latest first.
fn end_records(bytes: Bytes) -> Vec<u64> {
    let len = bytes.0.len();
    let Some(last) = len.checked_sub(END_SIZE) else { return Vec::new() };
    let first = last.saturating_sub(usize::from(MAX16));

    let comment_end = |at: usize| {
        (bytes.u32(at as u64) == Some(END))
            .then(|| bytes.u16(at as u64 + 20).map(|comment| at + END_SIZE + usize::from(comment)))
            .flatten()
    };

    // Real archives have one, rarely two (with a stored archive near the end); the limit keeps
    // hostile input from forcing many reads of large directories.
    let exact = (first..=last).filter(|&at| comment_end(at) == Some(len));
    let fitting = (first..=last).rev().filter(|&at| comment_end(at).is_some_and(|end| end < len));
    // One more than are tried is collected, to tell when there are too many.
    exact.chain(fitting).take(MAX_CANDIDATES + 1).map(|at| at as u64).collect()
}

/// Reads the end record at `end`, and the ZIP64 end record it refers to, if any.
fn find_directory(bytes: Bytes, end: u64) -> Result<Directory, ZipError> {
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
        record: end,
    };

    // A ZIP64 end record, found through the locator just before the end record.
    if let Some(locator) = end.checked_sub(LOCATOR_SIZE as u64)
        && bytes.u32(locator) == Some(ZIP64_LOCATOR)
    {
        let recorded = bytes.u64(locator + 8).ok_or_else(|| malformed("ZIP64 locator"))?;

        // The record ends at the locator: its size field counts what follows that field,
        // including any extensible data. It is where the locator says or, with data before the
        // archive, found by searching back from the locator.
        let ends_at_locator = |at: u64| {
            bytes.u32(at) == Some(ZIP64_END)
                && bytes.u64(at + 4).is_some_and(|size| {
                    at.checked_add(12).and_then(|e| e.checked_add(size)) == Some(locator)
                })
        };

        let zip64 = std::iter::once(recorded)
            .chain((0..=locator.saturating_sub(ZIP64_END_SIZE as u64)).rev())
            .find(|&at| ends_at_locator(at))
            .ok_or_else(|| malformed("ZIP64 end record"))?;

        let field = |offset| bytes.u64(zip64 + offset).ok_or_else(|| malformed("ZIP64 end record"));
        directory = Directory {
            count: field(32)?,
            size: field(40)?,
            offset: field(48)?,
            end: zip64,
            record: end,
        };
    }

    Ok(directory)
}

/// Reads the central directory header at `at`, and finds the entry's data through its local
/// header. Returns the entry (without its data), where its local header starts, where its data
/// is, and where the next header starts.
fn read_entry(
    bytes: Bytes,
    at: u64,
    shift: u64,
    budget: &mut u64,
) -> Result<(ZipEntry, u64, Range<u64>, u64), ZipError> {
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
    *budget = budget
        .checked_sub(stored_size)
        .ok_or_else(|| malformed(&format!("{name}: data overlaps another entry's")))?;

    if bytes.slice(data_at, stored_size).is_none() {
        return Err(malformed(&format!("{name}: data")));
    }

    let entry = ZipEntry {
        name,
        modified: ZipTime::from_dos(time, date),
        method: Method::from_code(method),
        crc32,
        size,
        stored: Vec::new(),
        // Traditional (bit 0) or strong (bit 6) encryption.
        encrypted: flags & 0x0041 != 0,
        flags,
        unix_mode: (made_by >> 8 == HOST_UNIX && external >> 16 != 0).then_some(external >> 16),
    };

    Ok((entry, local, data_at..data_at + stored_size, name_at + name_len + extra_len + comment_len))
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
