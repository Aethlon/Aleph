//! Deterministic image metadata nodes.
//!
//! VANTA does not look at pixels. It records what the container states: format
//! and dimensions, parsed from the file header. That is enough to make an image
//! a real node in the graph - it exists, it has a size, and a document that
//! names it can point at it - without pretending to understand the picture.

use vanta_core::{FileFingerprint, SymbolFingerprint, SymbolKind};

use crate::ir::{IrSymbol, IrUnit};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageMeta {
    pub format: &'static str,
    pub width: u32,
    pub height: u32,
}

/// Read dimensions from a header. `None` means "not a supported container";
/// zero dimensions mean "supported, but the size is vector or unparsed".
pub fn probe(bytes: &[u8], path: &str) -> Option<ImageMeta> {
    let lower = path.to_ascii_lowercase();

    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) && bytes.len() >= 24 {
        return Some(ImageMeta {
            format: "png",
            width: u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]),
            height: u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]),
        });
    }
    if bytes.len() >= 10 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        return Some(ImageMeta {
            format: "gif",
            width: u16::from_le_bytes([bytes[6], bytes[7]]) as u32,
            height: u16::from_le_bytes([bytes[8], bytes[9]]) as u32,
        });
    }
    if bytes.len() >= 26 && &bytes[0..2] == b"BM" {
        return Some(ImageMeta {
            format: "bmp",
            width: i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]).unsigned_abs(),
            height: i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]).unsigned_abs(),
        });
    }
    if bytes.len() >= 30 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        if &bytes[12..16] == b"VP8X" {
            let width = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
            let height = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
            return Some(ImageMeta {
                format: "webp",
                width,
                height,
            });
        }
        return Some(ImageMeta {
            format: "webp",
            width: 0,
            height: 0,
        });
    }
    if lower.ends_with(".svg") {
        let (width, height) = svg_size(bytes);
        return Some(ImageMeta {
            format: "svg",
            width,
            height,
        });
    }
    if bytes.len() > 4 && bytes[0] == 0xff && bytes[1] == 0xd8 {
        return jpeg_size(bytes).map(|(width, height)| ImageMeta {
            format: "jpeg",
            width,
            height,
        });
    }
    None
}

fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let mut i = 2usize;
    while i + 9 < bytes.len() {
        if bytes[i] != 0xff {
            i += 1;
            continue;
        }
        let marker = bytes[i + 1];
        if (0xc0..=0xc3).contains(&marker) {
            let height = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
            let width = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]) as u32;
            return Some((width, height));
        }
        let length = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
        if length < 2 {
            break;
        }
        i += 2 + length;
    }
    None
}

fn svg_size(bytes: &[u8]) -> (u32, u32) {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return (0, 0);
    };
    let head = &text[..text.len().min(4096)];
    (attribute(head, "width"), attribute(head, "height"))
}

fn attribute(text: &str, name: &str) -> u32 {
    let needle = format!("{name}=\"");
    let Some(start) = text.find(&needle) else {
        return 0;
    };
    let rest = &text[start + needle.len()..];
    let end = rest.find('"').unwrap_or(rest.len());
    rest[..end]
        .trim()
        .trim_end_matches("px")
        .parse::<f64>()
        .map(|value| value.round().max(0.0) as u32)
        .unwrap_or(0)
}

/// One node per image, named by its file, with its format and size on the
/// interface. No references: a picture does not name code.
pub fn extract_image(path: &str, format: &str, width: u32, height: u32) -> IrUnit {
    let name = path
        .rsplit('/')
        .next()
        .unwrap_or(path)
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(path)
        .to_string();
    let mut symbol = IrSymbol::new(name, SymbolKind::Class, 1, 1);
    symbol.interface = if width > 0 && height > 0 {
        format!("{format} · {width}×{height}")
    } else {
        format!("{format} · vector")
    };
    symbol.structure = format!("image:{format}");

    let shape = format!("{format}:{width}x{height}");
    let fingerprint = FileFingerprint::new(
        FileFingerprint::of_content(shape.as_bytes()),
        SymbolFingerprint::hash_bytes(0, shape.as_bytes()),
    );

    IrUnit::new(
        "image",
        path,
        vec![symbol],
        Vec::new(),
        Vec::new(),
        fingerprint,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_dimensions_come_from_the_ihdr_header() {
        let mut bytes = vec![0u8; 33];
        bytes[..8].copy_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        bytes[16..20].copy_from_slice(&1280u32.to_be_bytes());
        bytes[20..24].copy_from_slice(&720u32.to_be_bytes());
        let meta = probe(&bytes, "docs/hero.png").expect("png");
        assert_eq!(
            meta,
            ImageMeta {
                format: "png",
                width: 1280,
                height: 720
            }
        );
    }

    #[test]
    fn gif_dimensions_are_little_endian() {
        let mut bytes = vec![0u8; 13];
        bytes[..6].copy_from_slice(b"GIF89a");
        bytes[6..8].copy_from_slice(&320u16.to_le_bytes());
        bytes[8..10].copy_from_slice(&200u16.to_le_bytes());
        let meta = probe(&bytes, "docs/loop.gif").expect("gif");
        assert_eq!((meta.width, meta.height), (320, 200));
    }

    #[test]
    fn svg_reads_the_root_attributes() {
        let svg = br#"<svg width="640" height="480" viewBox="0 0 640 480"></svg>"#;
        let meta = probe(svg, "docs/logo.svg").expect("svg");
        assert_eq!((meta.format, meta.width, meta.height), ("svg", 640, 480));
    }
}
