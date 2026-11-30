//! Writing archives.

use crate::{Method, ZipEntry, ZipError};

const LOCAL_HEADER: u32 = 0x0403_4b50;
const CENTRAL_HEADER: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
const ZIP64_END: u32 = 0x0606_4b50;
const ZIP64_LOCATOR: u32 = 0x0706_4b50;
const ZIP64_EXTRA: u16 = 0x0001;

const MAX16: u64 = 0xffff;
const MAX32: u64 = 0xffff_ffff;

/// "Version made by": Unix, ZIP specification 6.3.
const MADE_BY: u16 = 3 << 8 | 63;

/// Unix modes used when an entry has none: a regular file or directory, `rw-r--r--` or
/// `rwxr-xr-x`.
const FILE_MODE: u32 = 0o100_644;
const DIR_MODE: u32 = 0o040_755;

/// The MS-DOS directory attribute.
const DOS_DIRECTORY: u32 = 0x10;

/// A 32-bit field's value: the value, or all ones if it must be given in a ZIP64 field.
fn field32(value: u64) -> u32 {
    if value >= MAX32 { MAX32 as u32 } else { value as u32 }
}

/// Appends little-endian values.
trait Put {
    fn u16(&mut self, value: u16);
    fn u32(&mut self, value: u32);
    fn u64(&mut self, value: u64);
}

impl Put for Vec<u8> {
    fn u16(&mut self, value: u16) {
        self.extend_from_slice(&value.to_le_bytes());
    }

    fn u32(&mut self, value: u32) {
        self.extend_from_slice(&value.to_le_bytes());
    }

    fn u64(&mut self, value: u64) {
        self.extend_from_slice(&value.to_le_bytes());
    }
}

pub(crate) fn write(entries: &[ZipEntry]) -> Result<Vec<u8>, ZipError> {
    let total: usize = entries.iter().map(|e| e.stored.len() + 2 * e.name.len() + 140).sum();
    let mut out = Vec::with_capacity(total);
    let mut central = Vec::new();

    for entry in entries {
        let offset = out.len() as u64;
        let name = entry.name.as_bytes();
        let name_len = u16::try_from(name.len())
            .map_err(|_| ZipError::Unsupported(format!("{}: name too long", entry.name)))?;
        let stored_size = entry.stored.len() as u64;

        let sizes64 = entry.size >= MAX32 || stored_size >= MAX32;
        let offset64 = offset >= MAX32;

        let version_needed: u16 = if sizes64 || offset64 {
            45
        } else if entry.method == Method::Deflated || entry.is_dir() {
            20
        } else {
            10
        };

        // What decrypting an entry needs (its flags, extra fields, and data descriptor) is not
        // kept, so an encrypted entry cannot be written so that it can still be decrypted.
        if entry.encrypted {
            return Err(ZipError::Unsupported(format!(
                "{}: writing encrypted entries",
                entry.name
            )));
        }

        // UTF-8 names (bit 11). An entry compressed with another method keeps its other flags,
        // some of which say how to decompress it (such as Implode's dictionary size and number of
        // trees, in bits 1 and 2), except the data descriptor's (bit 3), as sizes are written in
        // the local header.
        let kept = match entry.method {
            Method::Other(_) => entry.flags & !(0x0001 | 0x0008 | 0x0040 | 0x0800),
            Method::Stored | Method::Deflated => 0,
        };
        let flags = kept | if name.is_ascii() { 0 } else { 0x0800 };
        let (time, date) = entry.modified.to_dos();

        let mut local_extra = Vec::new();

        if sizes64 {
            local_extra.u16(ZIP64_EXTRA);
            local_extra.u16(16);
            local_extra.u64(entry.size);
            local_extra.u64(stored_size);
        }

        let mut central_extra = Vec::new();

        if sizes64 || offset64 {
            let mut values = Vec::new();

            if sizes64 {
                values.extend([entry.size, stored_size]);
            }

            if offset64 {
                values.push(offset);
            }

            central_extra.u16(ZIP64_EXTRA);
            central_extra.u16(8 * values.len() as u16);
            values.into_iter().for_each(|value| central_extra.u64(value));
        }

        // The fields the local and central headers share.
        let common = |header: &mut Vec<u8>, extra_len: usize| {
            header.u16(version_needed);
            header.u16(flags);
            header.u16(entry.method.code());
            header.u16(time);
            header.u16(date);
            header.u32(entry.crc32);
            header.u32(if sizes64 { MAX32 as u32 } else { field32(stored_size) });
            header.u32(if sizes64 { MAX32 as u32 } else { field32(entry.size) });
            header.u16(name_len);
            header.u16(extra_len as u16);
        };

        out.u32(LOCAL_HEADER);
        common(&mut out, local_extra.len());
        out.extend_from_slice(name);
        out.extend_from_slice(&local_extra);
        out.extend_from_slice(&entry.stored);

        let mode = entry.unix_mode.unwrap_or(if entry.is_dir() { DIR_MODE } else { FILE_MODE });
        let dos = if entry.is_dir() { DOS_DIRECTORY } else { 0 };

        central.u32(CENTRAL_HEADER);
        central.u16(MADE_BY);
        common(&mut central, central_extra.len());
        central.u16(0); // Comment length.
        central.u16(0); // Disk number.
        central.u16(0); // Internal attributes.
        central.u32(mode << 16 | dos);
        central.u32(if offset64 { MAX32 as u32 } else { field32(offset) });
        central.extend_from_slice(name);
        central.extend_from_slice(&central_extra);
    }

    let directory_offset = out.len() as u64;
    let directory_size = central.len() as u64;
    let count = entries.len() as u64;
    out.extend_from_slice(&central);

    if count >= MAX16 || directory_size >= MAX32 || directory_offset >= MAX32 {
        let zip64_end = out.len() as u64;

        out.u32(ZIP64_END);
        out.u64(44); // The size of the rest of the record.
        out.u16(MADE_BY);
        out.u16(45);
        out.u32(0); // This disk.
        out.u32(0); // The directory's disk.
        out.u64(count);
        out.u64(count);
        out.u64(directory_size);
        out.u64(directory_offset);

        out.u32(ZIP64_LOCATOR);
        out.u32(0); // The ZIP64 end record's disk.
        out.u64(zip64_end);
        out.u32(1); // Disks.
    }

    let count16 = if count >= MAX16 { MAX16 as u16 } else { count as u16 };

    out.u32(END);
    out.u16(0); // This disk.
    out.u16(0); // The directory's disk.
    out.u16(count16);
    out.u16(count16);
    out.u32(field32(directory_size));
    out.u32(field32(directory_offset));
    out.u16(0); // Comment length.

    Ok(out)
}
