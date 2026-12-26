//! The size and resolution of images, from their headers.
//!
//! This is what is needed to place an image in a drawing, without decoding it:
//!
//! ```
//! use kanga_image_header::{Format, Header};
//!
//! let mut bmp = b"BM".to_vec();
//! bmp.resize(14, 0);
//! bmp.extend([40, 0, 0, 0, 20, 0, 0, 0, 10, 0, 0, 0]);
//! let header = Header::read(&bmp).unwrap();
//! assert_eq!((header.format, header.width, header.height), (Format::Bmp, 20, 10));
//! assert_eq!(header.resolution, None);
//! ```

/// A kind of image file.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Format {
    /// PNG.
    Png,

    /// JPEG.
    Jpeg,

    /// GIF.
    Gif,

    /// BMP.
    Bmp,
}

impl Format {
    /// The format's media type, such as `image/png`.
    pub const fn media_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Gif => "image/gif",
            Self::Bmp => "image/bmp",
        }
    }
}

/// How large pixels are meant to be.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Resolution {
    /// Pixels per meter.
    PerMeter(u32),

    /// Pixels per centimeter.
    PerCentimeter(u32),

    /// Pixels per inch.
    PerInch(u32),

    /// Pixels per something the image does not say. The number is often still meant to be per inch,
    /// but may also be 1, to say that pixels are square.
    Unknown(u32),
}

/// What an image's header says.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Header {
    /// The kind of file.
    pub format: Format,

    /// The width in pixels, which is never zero.
    pub width: u32,

    /// The height in pixels, which is never zero.
    pub height: u32,

    /// The horizontal resolution, if it is given. It is only read from PNG and JPEG files.
    pub resolution: Option<Resolution>,
}

impl Header {
    /// Reads the header of an image file, or gives `None` if it is damaged, has no pixels, or is
    /// not of a known [`Format`]. The rest of the file is not looked at.
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let header = if let Some(rest) = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n") {
            png(rest)
        } else if let Some(rest) = bytes.strip_prefix(b"\xff\xd8") {
            jpeg(rest)
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            let side = |at| Some(u16::from_le_bytes(array(bytes, at)?).into());
            Some(Self { format: Format::Gif, width: side(6)?, height: side(8)?, resolution: None })
        } else if bytes.starts_with(b"BM") {
            bmp(bytes)
        } else {
            None
        };
        header.filter(|header| header.width > 0 && header.height > 0)
    }
}

fn array<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..)?.first_chunk().copied()
}

fn png(mut bytes: &[u8]) -> Option<Header> {
    let mut header = None;
    let mut resolution = None;

    // Chunks: the length of the content, the name, the content, and a checksum.
    while let (Some(length), Some(name)) = (array(bytes, 0), array::<4>(bytes, 4)) {
        let length = u32::from_be_bytes(length) as usize;
        let Some(content) = bytes.get(8..).and_then(|rest| rest.get(..length)) else { break };
        match &name {
            b"IHDR" => {
                let side = |at| Some(u32::from_be_bytes(array(content, at)?));
                header = Some((side(0)?, side(4)?));
            }
            b"pHYs" => {
                let count = u32::from_be_bytes(array(content, 0)?);
                resolution = Some(match content.get(8) {
                    Some(1) => Resolution::PerMeter(count),
                    _ => Resolution::Unknown(count),
                });
            }
            // The resolution has to be before the pixels.
            b"IDAT" | b"IEND" => break,
            _ => {}
        }
        // The checksum may be cut off.
        bytes = bytes.get(8 + length + 4..).unwrap_or_default();
    }

    let (width, height) = header?;
    Some(Header { format: Format::Png, width, height, resolution })
}

fn jpeg(mut bytes: &[u8]) -> Option<Header> {
    let mut resolution = None;

    loop {
        // A marker: any number of FF bytes, and the marker's code.
        let (&first, rest) = bytes.split_first()?;
        let code = *rest.first()?;
        if first != 0xff || code == 0xff {
            // libjpeg also skips what is between segments.
            bytes = rest;
            continue;
        }

        let rest = &rest[1..];
        match code {
            // These have no content.
            0x00 | 0x01 | 0xd0..=0xd8 => {
                bytes = rest;
                continue;
            }
            // The end, and the start of the pixels, before the size was given.
            0xd9 | 0xda => return None,
            _ => {}
        }

        // The length includes itself.
        let length = usize::from(u16::from_be_bytes(array(rest, 0)?));
        let content = rest.get(2..length)?;
        match code {
            // The frame header, for all ways of compression.
            0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                let side = |at| Some(u16::from_be_bytes(array(content, at)?).into());
                let (height, width) = (side(1)?, side(3)?);
                return Some(Header { format: Format::Jpeg, width, height, resolution });
            }
            0xe0 if content.starts_with(b"JFIF\0") => {
                let count = u16::from_be_bytes(array(content, 8)?).into();
                resolution = Some(match content[7] {
                    1 => Resolution::PerInch(count),
                    2 => Resolution::PerCentimeter(count),
                    _ => Resolution::Unknown(count),
                });
            }
            _ => {}
        }
        bytes = &rest[length..];
    }
}

fn bmp(bytes: &[u8]) -> Option<Header> {
    // The oldest version of the header has smaller fields.
    let (width, height) = if u32::from_le_bytes(array(bytes, 14)?) == 12 {
        let side = |at| Some(u16::from_le_bytes(array(bytes, at)?).into());
        (side(18)?, side(20)?)
    } else {
        // The height is negative if the rows are stored from the top.
        let side = |at| Some(i32::from_le_bytes(array(bytes, at)?).unsigned_abs());
        (side(18)?, side(22)?)
    };
    Some(Header { format: Format::Bmp, width, height, resolution: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(name: &[u8; 4], content: &[u8]) -> Vec<u8> {
        let length = u32::try_from(content.len()).unwrap().to_be_bytes();
        [&length, &name[..], content, &[0; 4]].concat()
    }

    fn png_file(chunks: &[Vec<u8>]) -> Vec<u8> {
        [b"\x89PNG\r\n\x1a\n".to_vec(), chunks.concat()].concat()
    }

    const SIZE: [u8; 13] = [0, 0, 1, 0, 0, 0, 0, 5, 8, 2, 0, 0, 0];

    #[test]
    fn png() {
        let density = [0, 0, 0x0e, 0xc4, 0, 0, 0x0e, 0xc4, 1];
        let file = png_file(&[chunk(b"IHDR", &SIZE), chunk(b"pHYs", &density)]);
        let expected = Header {
            format: Format::Png,
            width: 256,
            height: 5,
            resolution: Some(Resolution::PerMeter(3780)),
        };
        assert_eq!(Header::read(&file), Some(expected));

        // Too late.
        let file =
            png_file(&[chunk(b"IHDR", &SIZE), chunk(b"IDAT", b"pixels"), chunk(b"pHYs", &density)]);
        assert_eq!(Header::read(&file), Some(Header { resolution: None, ..expected }));
        assert_eq!(Header::read(&png_file(&[chunk(b"IHDR", &[0; 13])])), None);
    }

    #[test]
    fn jpeg() {
        let mut file = b"\xff\xd8\xff\xe0\x00\x10JFIF\0\x01\x01\x01\x00\x60\x00\x60\0\0".to_vec();
        file.extend(b"\xff\xfe\x00\x04hi\xff\xff\xc2\x00\x0b\x08\x00\x10\x01\x00\x01\0\0\0");
        let expected = Header {
            format: Format::Jpeg,
            width: 256,
            height: 16,
            resolution: Some(Resolution::PerInch(96)),
        };
        assert_eq!(Header::read(&file), Some(expected));
    }

    #[test]
    fn gif() {
        let header = Header::read(b"GIF89a\x02\x01\x03\x00").unwrap();
        assert_eq!((header.format, header.width, header.height), (Format::Gif, 258, 3));
    }

    #[test]
    fn damaged_files_do_not_panic() {
        let density = chunk(b"pHYs", &[0, 0, 0, 1, 0, 0, 0, 1, 0]);
        let files = [
            png_file(&[chunk(b"IHDR", &SIZE), density]),
            b"\xff\xd8\xff\xe0\x00\x10JFIF\0\x01\x01\x02\x00\x60\x00\x60\0\0\xff\xc0\0\x07\x08\0\x01\0\x01"
                .to_vec(),
            b"GIF87a\x02\x01\x03\x00".to_vec(),
            [&b"BM"[..], &[0; 12], &[12, 0, 0, 0, 1, 0, 1, 0]].concat(),
        ];

        for file in files {
            assert!(Header::read(&file).is_some());
            for at in 0..file.len() {
                Header::read(&file[..at]);
                for value in 0..=255 {
                    let mut changed = file.clone();
                    changed[at] = value;
                    Header::read(&changed);
                }
            }
        }
    }
}
