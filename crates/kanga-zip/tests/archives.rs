//! Reading archives other tools wrote, writing archives, and surviving damaged ones.
//!
//! `tests/data` holds archives written by Python's `zipfile` (streamed, so with data
//! descriptors; and with ZIP64 fields) and by Info-ZIP's `zip`.

use kanga_zip::{Method, ZipArchive, ZipEntry, ZipError, ZipTime, crc32};

fn fixture(name: &str) -> ZipArchive {
    let path = format!("{}/tests/data/{name}", env!("CARGO_MANIFEST_DIR"));
    ZipArchive::read(&std::fs::read(path).unwrap()).unwrap()
}

fn summary(archive: &ZipArchive) -> Vec<(&str, Method, usize)> {
    archive.entries().iter().map(|e| (e.name(), e.method(), e.data().unwrap().len())).collect()
}

#[test]
fn python_streamed() {
    let archive = fixture("python_streamed.zip");
    assert_eq!(
        summary(&archive),
        [
            ("dir/", Method::Stored, 0),
            ("stored.txt", Method::Stored, 12),
            ("dir/deflated.txt", Method::Deflated, 2200),
            ("Größe.txt", Method::Deflated, 12),
        ]
    );

    assert!(archive.entries()[0].is_dir());
    assert_eq!(archive.get("stored.txt").unwrap().data().unwrap(), b"stored data\n");
    assert_eq!(
        archive.get("dir/deflated.txt").unwrap().data().unwrap(),
        b"deflate me ".repeat(200)
    );
    assert_eq!(archive.get("Größe.txt").unwrap().data().unwrap(), "ünïcödé\n".as_bytes());
    assert_eq!(
        archive.get("dir/deflated.txt").unwrap().modified(),
        ZipTime::new(2024, 2, 29, 23, 59, 58).unwrap()
    );
}

#[test]
fn python_zip64_fields() {
    let archive = fixture("python_zip64.zip");
    assert_eq!(archive.entries().len(), 3);
    assert_eq!(archive.get("file2.txt").unwrap().data().unwrap(), b"entry 2 ".repeat(50));
}

#[test]
fn info_zip() {
    let archive = fixture("infozip.zip");
    let names: Vec<&str> = archive.entries().iter().map(ZipEntry::name).collect();
    assert_eq!(names, ["a.txt", "sub/", "sub/b.txt"]);

    let script = archive.get("sub/b.txt").unwrap();
    assert_eq!(script.unix_mode(), Some(0o100_755));
    assert_eq!(script.data().unwrap(), b"line of text\n".repeat(500));
    assert_eq!(script.modified(), ZipTime::new(2022, 3, 4, 15, 16, 18).unwrap());
    assert_eq!(archive.get("sub/").unwrap().unix_mode(), Some(0o040_755));
}

#[test]
fn round_trip() {
    let time = ZipTime::new(2026, 11, 29, 10, 20, 30).unwrap();
    let archive: ZipArchive = [
        ZipEntry::stored("mimetype", b"application/example"),
        ZipEntry::new("text/long.txt", &b"compressible ".repeat(1000)).with_modified(time),
        ZipEntry::new("tiny", b"x"),
        ZipEntry::directory("empty"),
        ZipEntry::new("bin/run.sh", b"#!/bin/sh\n").with_unix_mode(0o100_755),
        ZipEntry::new("名前.txt", "内容".as_bytes()),
    ]
    .into_iter()
    .collect();

    // Incompressible data is stored.
    assert_eq!(archive.get("tiny").unwrap().method(), Method::Stored);
    assert_eq!(archive.get("text/long.txt").unwrap().method(), Method::Deflated);
    assert_eq!(archive.get("empty/").unwrap().name(), "empty/");

    let bytes = archive.to_bytes().unwrap();
    let read = ZipArchive::read(&bytes).unwrap();
    assert_eq!(read.entries().len(), 6);

    for (written, read) in archive.entries().iter().zip(read.entries()) {
        assert_eq!(written.name(), read.name());
        assert_eq!(written.data().unwrap(), read.data().unwrap());
        assert_eq!(written.modified(), read.modified());
        assert_eq!(written.crc32(), read.crc32());
    }

    assert_eq!(read.get("bin/run.sh").unwrap().unix_mode(), Some(0o100_755));
    assert_eq!(read.get("tiny").unwrap().unix_mode(), Some(0o100_644));

    // The first entry starts the file, uncompressed and without an extra field, so its name
    // and data can be found at fixed offsets (as OpenDocument does with `mimetype`).
    assert_eq!(&bytes[30..38], b"mimetype");
    assert_eq!(&bytes[38..57], b"application/example");

    // Writing what was read gives the same bytes.
    assert_eq!(read.to_bytes().unwrap(), bytes);
}

#[test]
fn editing() {
    let mut archive = ZipArchive::new();
    archive.insert(ZipEntry::new("a", b"one"));
    archive.insert(ZipEntry::new("b", b"two"));
    archive.insert(ZipEntry::new("a", b"three"));
    assert_eq!(archive.entries().len(), 2);
    assert_eq!(archive.entries()[0].data().unwrap(), b"three");

    archive.push(ZipEntry::new("a", b"duplicate"));
    assert_eq!(archive.entries().len(), 3);
    assert_eq!(archive.remove("a").unwrap().data().unwrap(), b"three");
    assert_eq!(archive.get("a").unwrap().data().unwrap(), b"duplicate");
    assert!(archive.remove("missing").is_none());
}

#[test]
fn data_before_the_archive() {
    let archive: ZipArchive = [ZipEntry::new("inside.txt", b"found it")].into_iter().collect();
    let mut bytes = b"#!/bin/sh\necho self-extracting stub\nexit 0\n".to_vec();
    bytes.extend(archive.to_bytes().unwrap());

    let read = ZipArchive::read(&bytes).unwrap();
    assert_eq!(read.get("inside.txt").unwrap().data().unwrap(), b"found it");
}

#[test]
fn many_entries_use_zip64() {
    let archive: ZipArchive = (0..70_000).map(|i| ZipEntry::stored(format!("{i}"), b"")).collect();
    let bytes = archive.to_bytes().unwrap();

    // The ZIP64 end record and its locator come before the end record.
    let end = bytes.len() - 22;
    assert_eq!(&bytes[end - 20..end - 16], &0x0706_4b50u32.to_le_bytes());

    let read = ZipArchive::read(&bytes).unwrap();
    assert_eq!(read.entries().len(), 70_000);
    assert_eq!(read.entries()[69_999].name(), "69999");

    // With a prefix too.
    let mut prefixed = vec![0u8; 1000];
    prefixed.extend(&bytes);
    assert_eq!(ZipArchive::read(&prefixed).unwrap().entries().len(), 70_000);
}

#[test]
fn unreadable_entries_are_copied() {
    let archive: ZipArchive =
        [ZipEntry::new("doc.txt", &b"text ".repeat(100))].into_iter().collect();
    let mut bytes = archive.to_bytes().unwrap();

    // Mark the entry as using method 14 (LZMA) in both headers, and as encrypted.
    let central = bytes.len() - 22 - (46 + 7);
    for header in [0, central] {
        let method = header + if header == 0 { 8 } else { 10 };
        bytes[method..method + 2].copy_from_slice(&14u16.to_le_bytes());
    }

    let read = ZipArchive::read(&bytes).unwrap();
    let entry = &read.entries()[0];
    assert_eq!(entry.method(), Method::Other(14));
    assert!(matches!(entry.data(), Err(ZipError::Unsupported(_))));
    assert_eq!(ZipArchive::read(&read.to_bytes().unwrap()).unwrap(), read);

    // An entry with another method keeps the flags it needs (Implode's are bits 1 and 2), but not
    // the data descriptor's (bit 3), as sizes are written in the local header.
    let mut implode = bytes.clone();
    for header in [0, central] {
        let (method, flags) = if header == 0 { (8, 6) } else { (10, 8) };
        implode[header + method..header + method + 2].copy_from_slice(&6u16.to_le_bytes());
        implode[header + flags..header + flags + 2].copy_from_slice(&0b1110u16.to_le_bytes());
    }

    let copied = ZipArchive::read(&implode).unwrap().to_bytes().unwrap();
    let copied_central = copied.len() - 22 - (46 + 7);
    assert_eq!(u16::from_le_bytes([copied[6], copied[7]]), 0b0110);
    assert_eq!(
        u16::from_le_bytes([copied[copied_central + 8], copied[copied_central + 9]]),
        0b0110
    );

    bytes[central + 8] |= 1;
    let read = ZipArchive::read(&bytes).unwrap();
    assert!(read.entries()[0].is_encrypted());
    assert!(matches!(read.entries()[0].data(), Err(ZipError::Unsupported(_))));
}

#[test]
fn encrypted_entries_are_not_written() {
    let archive: ZipArchive = [ZipEntry::new("doc.txt", b"text")].into_iter().collect();
    let mut bytes = archive.to_bytes().unwrap();
    let central = bytes.len() - 22 - (46 + 7);
    bytes[central + 8] |= 1;

    let read = ZipArchive::read(&bytes).unwrap();
    assert!(matches!(read.to_bytes(), Err(ZipError::Unsupported(_))));
}

/// The end record of `bytes`, which has no comment.
fn end_record(bytes: &[u8]) -> usize {
    bytes.len() - 22
}

#[test]
fn entry_count_must_match_the_directory() {
    let archive: ZipArchive = ["a", "b", "c"].into_iter().map(|n| ZipEntry::new(n, b"x")).collect();
    let bytes = archive.to_bytes().unwrap();
    let end = end_record(&bytes);

    for count in [0u16, 2, 4] {
        let mut damaged = bytes.clone();
        damaged[end + 8..end + 10].copy_from_slice(&count.to_le_bytes());
        damaged[end + 10..end + 12].copy_from_slice(&count.to_le_bytes());
        assert!(matches!(ZipArchive::read(&damaged), Err(ZipError::Malformed(_))), "{count}");
    }
}

#[test]
fn end_records_inside_comments_are_ignored() {
    let archive: ZipArchive = ["a", "b"].into_iter().map(|n| ZipEntry::new(n, b"x")).collect();
    let mut bytes = archive.to_bytes().unwrap();

    // A comment holding what looks like an empty archive's end record, then more text.
    let mut comment = 0x0605_4b50u32.to_le_bytes().to_vec();
    comment.extend([0; 18]);
    comment.extend(b"and some more comment");
    let end = end_record(&bytes);
    bytes[end + 20..end + 22].copy_from_slice(&(comment.len() as u16).to_le_bytes());
    bytes.extend(&comment);

    assert_eq!(ZipArchive::read(&bytes).unwrap().entries().len(), 2);

    // A comment that is itself a complete, empty end record, so that its own comment also ends
    // at the end of the input: the real record, whose comment holds it, is still found.
    let archive: ZipArchive = ["a", "b"].into_iter().map(|n| ZipEntry::new(n, b"x")).collect();
    let mut bytes = archive.to_bytes().unwrap();
    let mut fake = 0x0605_4b50u32.to_le_bytes().to_vec();
    fake.extend([0; 18]);
    let end = end_record(&bytes);
    bytes[end + 20..end + 22].copy_from_slice(&(fake.len() as u16).to_le_bytes());
    bytes.extend(&fake);
    assert_eq!(ZipArchive::read(&bytes).unwrap().entries().len(), 2);
}

#[test]
fn end_records_inside_entries_are_ignored() {
    // A stored file holding an empty archive's end record, whose comment would run exactly to
    // the end of the input, as the real record's (empty) comment does.
    let build = |comment_len: u16| {
        let mut data = b"before ".to_vec();
        data.extend(0x0605_4b50u32.to_le_bytes());
        data.extend([0; 16]);
        data.extend(comment_len.to_le_bytes());
        data.extend(b" after");
        let archive: ZipArchive = [ZipEntry::stored("data.bin", &data)].into_iter().collect();
        archive.to_bytes().unwrap()
    };

    let bytes = build(0);
    let fake = bytes.windows(4).position(|w| w == 0x0605_4b50u32.to_le_bytes()).unwrap();
    let bytes = build((bytes.len() - fake - 22) as u16);
    assert_eq!(bytes.windows(4).position(|w| w == 0x0605_4b50u32.to_le_bytes()), Some(fake));

    let read = ZipArchive::read(&bytes).unwrap();
    assert_eq!(read.entries().len(), 1);
    assert!(read.get("data.bin").unwrap().data().unwrap().starts_with(b"before "));
}

#[test]
fn too_many_possible_end_records_are_refused() {
    // Eight empty end records in a stored file, each with a comment reaching the end of the input,
    // so that with the real one there are more than are tried.
    let signature = 0x0605_4b50u32.to_le_bytes();
    let build = |comment_lens: &[u16]| {
        let mut data = Vec::new();

        for &len in comment_lens {
            data.extend(b"..");
            data.extend(signature);
            data.extend([0; 16]);
            data.extend(len.to_le_bytes());
        }

        let archive: ZipArchive = [ZipEntry::stored("data.bin", &data)].into_iter().collect();
        archive.to_bytes().unwrap()
    };
    let fakes = |bytes: &[u8]| -> Vec<usize> {
        let found = bytes.windows(4).enumerate().filter(|(_, w)| *w == signature);
        found.map(|(at, _)| at).filter(|&at| at < end_record(bytes)).collect()
    };

    for count in [7, 8] {
        let bytes = build(&vec![0; count]);
        let lens: Vec<u16> =
            fakes(&bytes).iter().map(|at| (bytes.len() - at - 22) as u16).collect();
        let bytes = build(&lens);
        assert_eq!(fakes(&bytes).len(), count);

        let read = ZipArchive::read(&bytes);

        if count < 8 {
            assert_eq!(read.unwrap().entries().len(), 1);
        } else {
            assert!(matches!(read, Err(ZipError::Malformed(_))));
        }
    }
}

#[test]
fn shared_data_is_refused() {
    let archive: ZipArchive = [ZipEntry::stored("big", &vec![7; 100_000])].into_iter().collect();
    let bytes = archive.to_bytes().unwrap();
    let end = end_record(&bytes);
    let (header_at, header) = (end - (46 + 3), bytes[end - (46 + 3)..end].to_vec());

    // Five central headers all pointing at the one entry's data.
    let mut damaged = bytes[..header_at].to_vec();
    (0..5).for_each(|_| damaged.extend(&header));
    let mut record = bytes[end..].to_vec();
    record[8..10].copy_from_slice(&5u16.to_le_bytes());
    record[10..12].copy_from_slice(&5u16.to_le_bytes());
    record[12..16].copy_from_slice(&(5 * header.len() as u32).to_le_bytes());
    damaged.extend(record);

    assert!(matches!(ZipArchive::read(&damaged), Err(ZipError::Malformed(_))));
}

#[test]
fn zip64_end_records_with_extensible_data() {
    let archive: ZipArchive = [ZipEntry::new("inside.txt", b"found it")].into_iter().collect();
    let bytes = archive.to_bytes().unwrap();
    let end = end_record(&bytes);
    let directory_size = u32::from_le_bytes(bytes[end + 12..end + 16].try_into().unwrap());
    let directory_offset = u32::from_le_bytes(bytes[end + 16..end + 20].try_into().unwrap());

    // The ZIP64 end record, with ten bytes of extensible data, and its locator.
    let mut zip64 = Vec::new();
    zip64.extend(0x0606_4b50u32.to_le_bytes());
    zip64.extend((44u64 + 10).to_le_bytes());
    zip64.extend([0x3f, 0x03, 45, 0]);
    zip64.extend([0; 8]);
    zip64.extend(1u64.to_le_bytes());
    zip64.extend(1u64.to_le_bytes());
    zip64.extend(u64::from(directory_size).to_le_bytes());
    zip64.extend(u64::from(directory_offset).to_le_bytes());
    zip64.extend([0xee; 10]);
    zip64.extend(0x0706_4b50u32.to_le_bytes());
    zip64.extend(0u32.to_le_bytes());
    zip64.extend((end as u64).to_le_bytes());
    zip64.extend(1u32.to_le_bytes());

    let mut with_zip64 = bytes[..end].to_vec();
    with_zip64.extend(&zip64);
    with_zip64.extend(&bytes[end..]);
    assert_eq!(ZipArchive::read(&with_zip64).unwrap().entries().len(), 1);

    // With data before the archive, the record is no longer where the locator says.
    let mut prefixed = vec![0u8; 100];
    prefixed.extend(&with_zip64);
    assert_eq!(
        ZipArchive::read(&prefixed).unwrap().get("inside.txt").unwrap().data().unwrap(),
        b"found it"
    );
}

#[test]
fn checksums_are_checked() {
    let archive: ZipArchive = [ZipEntry::stored("a.txt", b"original")].into_iter().collect();
    let mut bytes = archive.to_bytes().unwrap();
    let data = 30 + "a.txt".len();
    bytes[data] = b'O';

    let read = ZipArchive::read(&bytes).unwrap();
    assert!(matches!(read.entries()[0].data(), Err(ZipError::Corrupt(_))));
    assert_eq!(crc32(b"original"), read.entries()[0].crc32());
}

#[test]
fn not_archives() {
    assert_eq!(ZipArchive::read(b""), Err(ZipError::NotZip));
    assert_eq!(ZipArchive::read(b"just some text that is not an archive"), Err(ZipError::NotZip));
    assert_eq!(ZipArchive::read(&ZipArchive::new().to_bytes().unwrap()), Ok(ZipArchive::new()));
}

/// A small deterministic generator (xorshift), for repeatable damage.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// Damaged archives give errors, or entries whose reads give errors, but never panic.
#[test]
fn damage_never_panics() {
    let archive: ZipArchive = [
        ZipEntry::new("a/first.txt", &b"some text to compress ".repeat(40)),
        ZipEntry::stored("second.bin", &[1, 2, 3, 4, 5, 6, 7, 8]),
        ZipEntry::directory("dir"),
    ]
    .into_iter()
    .collect();
    let bytes = archive.to_bytes().unwrap();

    let exercise = |bytes: &[u8]| {
        if let Ok(read) = ZipArchive::read(bytes) {
            for entry in read.entries() {
                let _ = entry.data();
            }

            let _ = read.to_bytes();
        }
    };

    for len in 0..bytes.len() {
        exercise(&bytes[..len]);
        exercise(&bytes[len..]);
    }

    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);

    for _ in 0..20_000 {
        let mut damaged = bytes.clone();

        for _ in 0..1 + rng.below(4) {
            let at = rng.below(damaged.len());
            damaged[at] = match rng.below(3) {
                0 => 0xff,
                1 => 0,
                _ => rng.next() as u8,
            };
        }

        exercise(&damaged);
    }
}
