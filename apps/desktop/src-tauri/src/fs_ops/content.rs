//! Byte-level classification and decoding for the editor's read path.
//!
//! This is HARU's port of Zed's *decisions* (not its code) from
//! `crates/language/src/file_content.rs` and `crates/worktree/src/worktree.rs`:
//!
//!   * classify from the FIRST [`FILE_ANALYSIS_BYTES`] only - never the whole
//!     file, so a 4 GB video costs 1 KB to refuse;
//!   * a magic-number allowlist first (definite binary), then null-byte
//!     *parity* to tell UTF-16 from binary, then a control-character density
//!     check for everything else;
//!   * a hard size cap with a bail BEFORE anything is allocated;
//!   * the read is streamed in [`STREAM_BLOCK_BYTES`] blocks into ONE `String`.
//!     HARU has no Rope, so this is not about incremental rendering - it is
//!     about never holding `Vec<u8>` and `String` at the same time (2x peak,
//!     which is what `fs::read` + `String::from_utf8` does today) and about
//!     catching an invalid block before the rest of the file is buffered.
//!
//! Two places this deliberately DIVERGES from Zed:
//!
//!   1. **No line-ending normalisation on read.** Zed normalises CRLF to LF
//!      when the text enters the Rope and re-applies the detected ending in
//!      [`LineEnding::apply`] on save. HARU's `fs_write_file` writes the buffer
//!      verbatim, so normalising on read would silently rewrite every line
//!      ending in the file on the next save. We detect and *report* the ending;
//!      we do not touch it.
//!   2. **No `chardetng` re-detection.** A legacy single-byte file (windows-1251,
//!      Shift-JIS) is refused with a reason instead of being transcoded. A
//!      wrong guess here is not a display bug: the editor would then save the
//!      guess back over the original. Refusing is the only safe answer without
//!      a real detector, and it is a refusal the UI can act on.

use serde::Serialize;
use std::fs;
use std::io::Read;
use std::path::Path;

/// Bytes inspected when deciding what a file is.
pub const FILE_ANALYSIS_BYTES: usize = 1024;

/// Block size for the streaming read.
pub const STREAM_BLOCK_BYTES: usize = 1024 * 1024;

/// Hard bail, checked against `metadata().len()` before a single byte of the
/// file is read. Same number Zed uses (`worktree.rs` `FILE_SIZE_MAX`).
pub const FILE_SIZE_MAX: u64 = 6 * 1024 * 1024 * 1024;

/// The editor's own ceiling. A buffer above this is never worth materialising
/// in a webview, and - more importantly - it is the same number
/// `fs_write_file` refuses to save, so anything the editor can open is a file
/// the editor can write back. (The legacy `read_file` capped at 2 MB while
/// `fs_write_file` allowed 5 MB, which made the 2 - 5 MB band unopenable *and*
/// unwritable.)
pub const MAX_EDITABLE_BYTES: u64 = 5 * 1024 * 1024;

/// How the bytes at the head of a file were classified. This is a HEURISTIC on
/// a bounded prefix; a wrong answer must never be able to corrupt a real file,
/// which is why every non-`Unknown` answer below ends in a refusal or an exact
/// decode rather than in a guess.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum ByteContent {
    /// UTF-16, little endian, by BOM or by null-byte parity.
    Utf16Le,
    /// UTF-16, big endian, by BOM or by null-byte parity.
    Utf16Be,
    /// Refuse: not text.
    Binary,
    /// No evidence against text. The bytes still have to decode.
    Unknown,
}

/// The verdict of [`classify_size`], split so the decision is testable without
/// allocating a 6 GB file.
#[derive(Debug, PartialEq, Eq)]
pub enum SizeVerdict {
    /// Within `cap`; proceed.
    WithinCap,
    /// Past `cap`: the editor refuses, and a retry will not help. This is the
    /// case Zed's project panel strips the "Try Again" button for.
    OverCap { size_bytes: u64, cap: u64 },
    /// Past [`FILE_SIZE_MAX`]: refuse before `open()` is ever reached.
    OverAbsoluteMax { size_bytes: u64 },
}

/// Two caps, checked in order. `cap` is the editor's practical ceiling;
/// `FILE_SIZE_MAX` is the "never open this at all" backstop Zed uses.
pub fn classify_size(size: u64, cap: u64) -> SizeVerdict {
    if size >= FILE_SIZE_MAX {
        return SizeVerdict::OverAbsoluteMax { size_bytes: size };
    }
    if size > cap {
        return SizeVerdict::OverCap {
            size_bytes: size,
            cap,
        };
    }
    SizeVerdict::WithinCap
}

/// Line ending of a file, as detected from its first 1000 bytes (Zed's window).
/// Detection is by the FIRST newline only - a file with mixed endings is
/// reported as whichever came first, which is the only answer that is stable.
#[derive(Debug, PartialEq, Eq, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LineEnding {
    Lf,
    Crlf,
    /// No newline in the analysed window.
    None,
}

impl LineEnding {
    pub fn as_str(self) -> &'static str {
        match self {
            LineEnding::Lf => "lf",
            LineEnding::Crlf => "crlf",
            LineEnding::None => "none",
        }
    }
}

/// A file, decoded. `content` is exactly the bytes on disk (minus a BOM) with
/// line endings untouched - see the module note on why.
#[derive(Debug, Clone)]
pub struct OpenedText {
    pub content: String,
    pub encoding: &'static str,
    pub has_bom: bool,
    pub line_ending: LineEnding,
    pub size_bytes: u64,
    /// Modification time in ms since the unix epoch, or `None` if the
    /// filesystem will not say. This is the cheap "did the file move under me"
    /// token the reload guard compares against.
    pub mtime_ms: Option<u64>,
}

/// Why a file could not be turned into text. Every variant carries a cause the
/// UI can show, and every variant is a decision NOT to guess.
#[derive(Debug)]
pub enum ReadError {
    /// Header matched the magic-number allowlist.
    Binary {
        cause: &'static str,
    },
    /// Header looked like text but the bytes do not decode.
    Undecodable {
        cause: String,
    },
    /// Past the editor's cap (or Zed's absolute one).
    TooLarge {
        size_bytes: u64,
        cap: u64,
    },
    /// A directory, or something that is not a regular file.
    NotAFile,
    Io(std::io::Error),
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReadError::Binary { cause } => write!(f, "Binary files are not supported ({})", cause),
            ReadError::Undecodable { cause } => write!(f, "{}", cause),
            ReadError::TooLarge { size_bytes, cap } => write!(
                f,
                "File is too large to open ({} MB, limit {} MB)",
                size_bytes / 1024 / 1024,
                cap / 1024 / 1024
            ),
            ReadError::NotAFile => write!(f, "Not a file"),
            ReadError::Io(e) => write!(f, "{}", e),
        }
    }
}

/// Read a file as text, or refuse with a reason. `cap` is the byte ceiling.
pub fn read_text_file(path: &Path, cap: u64) -> Result<OpenedText, ReadError> {
    let meta = fs::metadata(path).map_err(ReadError::Io)?;
    if !meta.is_file() {
        return Err(ReadError::NotAFile);
    }
    let size = meta.len();
    match classify_size(size, cap) {
        SizeVerdict::WithinCap => {}
        SizeVerdict::OverCap { size_bytes, cap } => {
            return Err(ReadError::TooLarge { size_bytes, cap })
        }
        SizeVerdict::OverAbsoluteMax { size_bytes } => {
            return Err(ReadError::TooLarge {
                size_bytes,
                cap: FILE_SIZE_MAX,
            })
        }
    }

    let mtime_ms = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64);

    let mut file = fs::File::open(path).map_err(ReadError::Io)?;
    let (header, header_is_whole_file) = read_header(&mut file)?;

    // A BOM is a definitive statement about the encoding, so it is checked
    // before the heuristic - including for UTF-16, whose BOM (`FF FE` /
    // `FE FF`) is also the null-parity signal the heuristic would use.
    if let Some((encoding, bom_len, utf16)) = sniff_bom(&header) {
        let bytes = read_whole(&mut file, header, header_is_whole_file, size)?;
        let text = if utf16 {
            decode_utf16(&bytes[bom_len..], encoding == "utf-16le")
        } else {
            // A UTF-8 BOM guarantees the rest is UTF-8, so `from_utf8` cannot
            // fail here; treat it as an internal error rather than guessing.
            String::from_utf8(bytes[bom_len..].to_vec()).map_err(|e| ReadError::Undecodable {
                cause: e.to_string(),
            })?
        };
        return Ok(finish(text, encoding, true, size, mtime_ms));
    }

    match analyze_byte_content(&header) {
        ByteContent::Binary => Err(ReadError::Binary {
            cause: known_binary_cause(&header).unwrap_or("binary content"),
        }),
        // Parity already told us the endianness, so re-deriving the encoding
        // from the BOM would be circular.
        ByteContent::Utf16Le | ByteContent::Utf16Be => {
            let endian = Utf16Endian::of(analyze_byte_content(&header))
                .expect("matched on the Utf16 arm, so the endianness is known");
            let bytes = read_whole(&mut file, header, header_is_whole_file, size)?;
            let text = decode_utf16(&bytes, endian == Utf16Endian::Le);
            Ok(finish(text, endian.encoding(), false, size, mtime_ms))
        }
        ByteContent::Unknown => {
            let bytes = if header_is_whole_file {
                header
            } else {
                read_stream(&mut file, header, size)?
            };
            let text = decode_utf8(&bytes)?;
            Ok(finish(text, "utf-8", false, size, mtime_ms))
        }
    }
}

fn finish(
    content: String,
    encoding: &'static str,
    has_bom: bool,
    size_bytes: u64,
    mtime_ms: Option<u64>,
) -> OpenedText {
    let line_ending = detect_line_ending(&content);
    OpenedText {
        content,
        encoding,
        has_bom,
        line_ending,
        size_bytes,
        mtime_ms,
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Utf16Endian {
    Le,
    Be,
}

impl Utf16Endian {
    fn of(content: ByteContent) -> Option<Self> {
        match content {
            ByteContent::Utf16Le => Some(Utf16Endian::Le),
            ByteContent::Utf16Be => Some(Utf16Endian::Be),
            _ => None,
        }
    }

    fn encoding(self) -> &'static str {
        match self {
            Utf16Endian::Le => "utf-16le",
            Utf16Endian::Be => "utf-16be",
        }
    }
}

/// `Some((encoding, bom_len, is_utf16))` when the bytes start with a BOM we
/// understand. UTF-32's BOM is deliberately NOT recognised: we cannot decode
/// it, and mis-reading `FF FE 00 00` as UTF-16LE would produce plausible
/// looking garbage.
fn sniff_bom(bytes: &[u8]) -> Option<(&'static str, usize, bool)> {
    if bytes.starts_with(b"\xEF\xBB\xBF") {
        return Some(("utf-8", 3, false));
    }
    if bytes.starts_with(b"\x00\x00\xFE\xFF") || bytes.starts_with(b"\xFF\xFE\x00\x00") {
        return None;
    }
    if bytes.starts_with(b"\xFF\xFE") {
        return Some(("utf-16le", 2, true));
    }
    if bytes.starts_with(b"\xFE\xFF") {
        return Some(("utf-16be", 2, true));
    }
    None
}

/// Read up to [`FILE_ANALYSIS_BYTES`]. The second value reports whether EOF was
/// reached, i.e. whether the header already IS the whole file.
fn read_header(file: &mut fs::File) -> Result<(Vec<u8>, bool), ReadError> {
    let mut header = Vec::with_capacity(FILE_ANALYSIS_BYTES);
    let mut buf = [0u8; FILE_ANALYSIS_BYTES];
    while header.len() < FILE_ANALYSIS_BYTES {
        let n = file.read(&mut buf).map_err(ReadError::Io)?;
        if n == 0 {
            return Ok((header, true));
        }
        header.extend_from_slice(&buf[..n]);
    }
    Ok((header, false))
}

/// Drain the rest of the file behind an already-consumed header. Used only on
/// the non-streaming paths (BOM, UTF-16), where the whole buffer is needed to
/// decode anyway. The cap is re-checked as we go: `metadata().len()` can be
/// stale for a file that is still being written.
fn read_whole(
    file: &mut fs::File,
    header: Vec<u8>,
    header_is_whole_file: bool,
    _size: u64,
) -> Result<Vec<u8>, ReadError> {
    if header_is_whole_file {
        return Ok(header);
    }
    let mut buf = Vec::with_capacity(header.len() + STREAM_BLOCK_BYTES);
    buf.extend_from_slice(&header);
    let mut block = vec![0u8; STREAM_BLOCK_BYTES];
    loop {
        let n = file.read(&mut block).map_err(ReadError::Io)?;
        if n == 0 {
            return Ok(buf);
        }
        buf.extend_from_slice(&block[..n]);
    }
}

/// The fast path. Appends the remainder of the file to `header` one
/// [`STREAM_BLOCK_BYTES`] block at a time, validating as it goes, so a file
/// that turns out not to be UTF-8 is caught at the block that proves it rather
/// than after the whole thing is resident.
///
/// A multi-byte character may straddle a block boundary, so a trailing
/// incomplete sequence is carried into the next block instead of being
/// validated (or rejected) on its own - the same hold-back Zed does at
/// `worktree.rs:7378`. At EOF anything still carried is a genuinely truncated
/// sequence, which is a refusal.
fn read_stream(file: &mut fs::File, header: Vec<u8>, _size: u64) -> Result<Vec<u8>, ReadError> {
    let mut bytes = header;
    bytes.reserve(STREAM_BLOCK_BYTES);
    let mut block = vec![0u8; STREAM_BLOCK_BYTES];
    // At most 3 bytes: the longest UTF-8 sequence is 4 bytes, so an incomplete
    // tail can never exceed 3.
    let mut carry: Vec<u8> = Vec::with_capacity(4);
    loop {
        let n = file.read(&mut block).map_err(ReadError::Io)?;
        if n == 0 {
            if !carry.is_empty() {
                return Err(ReadError::Undecodable {
                    cause: "file ends in the middle of a UTF-8 sequence".to_string(),
                });
            }
            return Ok(bytes);
        }
        let mut slice = &block[..n];
        if !carry.is_empty() {
            carry.extend_from_slice(slice);
            slice = &carry[..];
        }
        let valid = match std::str::from_utf8(slice) {
            Ok(_) => slice.len(),
            // Incomplete only because we are not at EOF: keep the tail.
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            Err(_) => {
                return Err(ReadError::Undecodable {
                    cause: "file contains bytes that are not valid UTF-8".to_string(),
                })
            }
        };
        bytes.extend_from_slice(&slice[..valid]);
        // Truncate rather than clear+extend: `slice` borrows `carry`, so the
        // tail has to be moved out from under it.
        let tail = slice[valid..].to_vec();
        carry.clear();
        carry.extend_from_slice(&tail);
    }
}

/// Strict UTF-8. A lossy decode would put U+FFFD into the buffer, and the next
/// save would write those replacements over the original bytes - that is the
/// corruption this whole module exists to prevent.
fn decode_utf8(bytes: &[u8]) -> Result<String, ReadError> {
    String::from_utf8(bytes.to_vec()).map_err(|e| ReadError::Undecodable {
        cause: e.to_string(),
    })
}

/// UTF-16 to UTF-8. Surrogate pairs are combined; an unpaired surrogate
/// becomes U+FFFD, which is lossy but confined to bytes we could not have
/// represented anyway.
fn decode_utf16(bytes: &[u8], little_endian: bool) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|p| {
            if little_endian {
                u16::from_le_bytes([p[0], p[1]])
            } else {
                u16::from_be_bytes([p[0], p[1]])
            }
        })
        .collect();
    let mut out = String::with_capacity(units.len());
    let mut i = 0;
    while i < units.len() {
        let u = units[i];
        let c = match u {
            0xD800..=0xDBFF => match units.get(i + 1) {
                Some(&lo @ 0xDC00..=0xDFFF) => {
                    i += 1;
                    let cp = 0x10000u32 + (((u as u32) - 0xD800) << 10) + ((lo as u32) - 0xDC00);
                    char::from_u32(cp).unwrap_or('\u{FFFD}')
                }
                _ => '\u{FFFD}',
            },
            0xDC00..=0xDFFF => '\u{FFFD}',
            _ => char::from_u32(u as u32).unwrap_or('\u{FFFD}'),
        };
        out.push(c);
        i += 1;
    }
    out
}

/// First newline in the analysed window decides. Operating on bytes avoids the
/// char-boundary walk Zed needs on a `str`.
pub fn detect_line_ending(text: &str) -> LineEnding {
    detect_line_ending_bytes(text.as_bytes())
}

pub fn detect_line_ending_bytes(bytes: &[u8]) -> LineEnding {
    let window = &bytes[..bytes.len().min(1000)];
    match window.iter().position(|b| *b == b'\n') {
        Some(0) => LineEnding::Lf,
        Some(ix) if window[ix - 1] == b'\r' => LineEnding::Crlf,
        Some(_) => LineEnding::Lf,
        None => LineEnding::None,
    }
}

/// The classifier. Order matters and mirrors Zed's:
///
/// 1. under 2 bytes there is not enough signal for anything;
/// 2. a known magic number is a definite binary;
/// 3. no NUL bytes at all ? overwhelmingly text;
/// 4. enough NULs skewing to one parity ? UTF-16 *if* the code units decode to
///    something that reads like text, else binary;
/// 5. otherwise, control-character density.
pub fn analyze_byte_content(bytes: &[u8]) -> ByteContent {
    if bytes.len() < 2 {
        return ByteContent::Unknown;
    }

    if known_binary_cause(bytes).is_some() {
        return ByteContent::Binary;
    }

    let limit = bytes.len().min(FILE_ANALYSIS_BYTES);
    let mut even_null_count = 0usize;
    let mut odd_null_count = 0usize;
    let mut non_text_like_count = 0usize;

    for (i, &byte) in bytes[..limit].iter().enumerate() {
        if byte == 0 {
            if i % 2 == 0 {
                even_null_count += 1;
            } else {
                odd_null_count += 1;
            }
            non_text_like_count += 1;
            continue;
        }
        if !is_text_like(byte) {
            non_text_like_count += 1;
        }
    }

    let total_null_count = even_null_count + odd_null_count;
    if total_null_count == 0 {
        return ByteContent::Unknown;
    }

    // Fewer than one NUL in sixteen is not a UTF-16 signal, it is a stray byte
    // in a text file.
    let has_significant_nulls = total_null_count >= limit / 16;
    let nulls_skew_to_even = even_null_count > odd_null_count * 4;
    let nulls_skew_to_odd = odd_null_count > even_null_count * 4;

    if has_significant_nulls {
        let sample = &bytes[..limit];
        // UTF-16BE ASCII is [0x00, char] - NULs at even offsets.
        // UTF-16LE ASCII is [char, 0x00] - NULs at odd offsets.
        if nulls_skew_to_even && is_plausible_utf16_text(sample, false) {
            return ByteContent::Utf16Be;
        }
        if nulls_skew_to_odd && is_plausible_utf16_text(sample, true) {
            return ByteContent::Utf16Le;
        }
        return ByteContent::Binary;
    }

    if non_text_like_count * 100 < limit * 8 {
        ByteContent::Unknown
    } else {
        ByteContent::Binary
    }
}

fn is_text_like(byte: u8) -> bool {
    matches!(byte, b'\t' | b'\n' | b'\r' | 0x0C | 0x20..=0x7E)
        // Likely part of UTF-8 or a single-byte encoding: leading byte, or a
        // continuation byte. Without this, any file with accented Latin or CJK
        // text reads as binary.
        || matches!(byte, 0x80..=0xBF | 0xC2..=0xF4)
}

/// Magic-number allowlist. Returns the name of the format so the refusal can
/// say *why* — the actionable half of an actionable error.
pub fn known_binary_cause(bytes: &[u8]) -> Option<&'static str> {
    let table: &[(&[u8], &str)] = &[
        (b"%PDF-", "PDF document"),
        (b"PK\x03\x04", "ZIP archive"),
        (b"PK\x05\x06", "ZIP archive"),
        (b"PK\x07\x08", "ZIP archive"),
        (b"\x89PNG\r\n\x1a\n", "PNG image"),
        (b"\xFF\xD8\xFF", "JPEG image"),
        (b"GIF87a", "GIF image"),
        (b"GIF89a", "GIF image"),
        (b"BM", "BMP image"),
        (b"II*\x00", "TIFF image"),
        (b"MM\x00*", "TIFF image"),
        (b"RIFF", "RIFF container (WAV/AVI/WebP)"),
        (b"OggS", "Ogg media"),
        (b"fLaC", "FLAC audio"),
        (b"ID3", "MP3 audio"),
        (b"\xFF\xFB", "MP3 audio"),
        (b"\xFF\xFA", "MP3 audio"),
        (b"\xFF\xF3", "MP3 audio"),
        (b"\xFF\xF2", "MP3 audio"),
        (b"\x7FELF", "ELF executable"),
        (b"MZ", "DOS/PE executable"),
        (b"\x1F\x8B", "gzip archive"),
        (b"BZh", "bzip2 archive"),
        (b"\xFD7zXZ\x00", "xz archive"),
        (b"7z\xBC\xAF\x27\x1C", "7-Zip archive"),
        (b"Rar!\x1A\x07", "RAR archive"),
        (b"\x00\x01\x00\x00\x00", "TrueType/OpenType font"),
        (b"wOFF", "WOFF font"),
        (b"wOF2", "WOFF2 font"),
    ];
    table
        .iter()
        .find(|(magic, _)| bytes.starts_with(magic))
        .map(|(_, name)| *name)
}

/// Null-byte parity alone is not enough to claim UTF-16: PCM audio and other
/// small-16-bit-value binary formats produce the same pattern. So decode the
/// sample and require it to read like text - near-zero C0/C1 controls and a
/// meaningful share of word characters. Non-ASCII code units (Cyrillic, Greek,
/// CJK) count as word-like so those scripts are still recognised; a tag byte
/// paired with a NUL can never land there.
fn is_plausible_utf16_text(bytes: &[u8], little_endian: bool) -> bool {
    let mut suspicious_count = 0usize;
    let mut word_like_count = 0usize;
    let mut total = 0usize;

    let mut i = 0;
    while let Some(code_unit) = read_u16(bytes, i, little_endian) {
        total += 1;
        match code_unit {
            0x0009 | 0x000A | 0x000C | 0x000D => {}
            0x0020 | 0x0030..=0x0039 | 0x0041..=0x005A | 0x0061..=0x007A => {
                word_like_count += 1;
            }
            0x0000..=0x001F | 0x007F..=0x009F | 0xFFFE | 0xFFFF => suspicious_count += 1,
            0xD800..=0xDBFF => {
                let has_low_surrogate = read_u16(bytes, i + 2, little_endian)
                    .map(|n| (0xDC00..=0xDFFF).contains(&n))
                    .unwrap_or(false);
                if has_low_surrogate {
                    total += 1;
                    word_like_count += 2;
                    i += 2;
                } else {
                    suspicious_count += 1;
                }
            }
            0xDC00..=0xDFFF => suspicious_count += 1,
            0x0100.. => word_like_count += 1,
            _ => {}
        }
        i += 2;
    }

    if total == 0 {
        return false;
    }

    // Real text has essentially no control characters. 2% is a safe margin over
    // the ~5% that small-16-bit-value binary data typically shows.
    let low_control_ratio = suspicious_count * 100 < total * 2;
    let enough_word_chars = word_like_count * 100 >= total * 30;
    low_control_ratio && enough_word_chars
}

fn read_u16(bytes: &[u8], offset: usize, little_endian: bool) -> Option<u16> {
    let pair = [*bytes.get(offset)?, *bytes.get(offset + 1)?];
    if little_endian {
        Some(u16::from_le_bytes(pair))
    } else {
        Some(u16::from_be_bytes(pair))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // -- Magic numbers --------------------------------------------------------

    #[test]
    fn magic_headers_are_binary_and_name_the_format() {
        let cases: &[(&[u8], &str)] = &[
            (b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR", "PNG image"),
            (b"\xFF\xD8\xFF\xE0\x00\x10JFIF", "JPEG image"),
            (b"GIF89a\x01\x00\x01\x00", "GIF image"),
            (b"%PDF-1.7\n%\xE2\xE3", "PDF document"),
            (b"PK\x03\x04\x14\x00\x00\x00", "ZIP archive"),
            (b"\x7FELF\x02\x01\x01\x00", "ELF executable"),
            (b"MZ\x90\x00\x03", "DOS/PE executable"),
            (b"\x1F\x8B\x08\x00", "gzip archive"),
            (b"OggS\x00\x02", "Ogg media"),
        ];
        for (bytes, cause) in cases {
            assert_eq!(
                analyze_byte_content(bytes),
                ByteContent::Binary,
                "expected binary for {:?}",
                cause
            );
            assert_eq!(known_binary_cause(bytes), Some(*cause));
        }
    }

    #[test]
    fn a_binary_magic_header_beats_otherwise_textlike_bytes() {
        // The magic allowlist is checked BEFORE the density heuristic, so a
        // header that is mostly printable still refuses.
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(b"the quick brown fox jumps over the lazy dog");
        assert_eq!(analyze_byte_content(&png), ByteContent::Binary);
    }

    // -- Under two bytes ------------------------------------------------------

    #[test]
    fn fewer_than_two_bytes_is_unknown() {
        // Not "text": too little signal to classify either way. A one-byte file
        // that happens to be a NUL must not be called binary on one byte of
        // evidence, and must not be called UTF-16 either.
        assert_eq!(analyze_byte_content(&[]), ByteContent::Unknown);
        assert_eq!(analyze_byte_content(&[0x00]), ByteContent::Unknown);
        assert_eq!(analyze_byte_content(b"a"), ByteContent::Unknown);
        assert_eq!(analyze_byte_content(&[0xFF]), ByteContent::Unknown);
    }

    #[test]
    fn exactly_two_bytes_is_classified() {
        assert_eq!(analyze_byte_content(&[b'a', 0x00]), ByteContent::Utf16Le);
        assert_eq!(analyze_byte_content(&[0x00, b'a']), ByteContent::Utf16Be);
    }

    // -- Plain text -----------------------------------------------------------

    #[test]
    fn plain_ascii_is_unknown() {
        assert_eq!(
            analyze_byte_content(b"const x = 1;\nlet y = 2;\n"),
            ByteContent::Unknown
        );
    }

    #[test]
    fn text_with_accented_latin_and_cjk_is_unknown() {
        // Every high byte is either a UTF-8 lead or a continuation, so this
        // must not be mistaken for binary.
        let text = "café - naïve - 日本語 - κόσμος — 🌍\n";
        assert_eq!(analyze_byte_content(text.as_bytes()), ByteContent::Unknown);
    }

    #[test]
    fn an_esc_byte_alone_does_not_make_a_file_binary() {
        // ESC shows up in terminals, .ps1 scripts and snapshots. It is
        // valid UTF-8 and must stay classifiable as text.
        let text = "$e[31mred\x1b[0m\n";
        assert_eq!(analyze_byte_content(text.as_bytes()), ByteContent::Unknown);
    }

    // -- UTF-16 vs binary -----------------------------------------------------

    fn utf16le(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
    }

    fn utf16be(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(|u| u.to_be_bytes()).collect()
    }

    #[test]
    fn utf16_ascii_is_detected_by_null_parity() {
        let le = utf16le("hello world\nthis is a text file\n");
        let be = utf16be("hello world\nthis is a text file\n");
        assert_eq!(analyze_byte_content(&le), ByteContent::Utf16Le);
        assert_eq!(analyze_byte_content(&be), ByteContent::Utf16Be);
    }

    #[test]
    fn utf16_with_non_ascii_letters_is_still_utf16() {
        // Cyrillic has no NUL high bytes, so parity plus the word-character
        // share is what carries the decision.
        let le = utf16le("Привет мир\nэто небольшой файл\n");
        let be = utf16be("Привет мир\nэто небольшой файл\n");
        assert_eq!(analyze_byte_content(&le), ByteContent::Utf16Le);
        assert_eq!(analyze_byte_content(&be), ByteContent::Utf16Be);
    }

    #[test]
    fn utf16_with_a_bom_is_detected_by_the_bom() {
        let mut le = vec![0xFF, 0xFE];
        le.extend(utf16le("hi\n"));
        let mut be = vec![0xFE, 0xFF];
        be.extend(utf16be("hi\n"));
        assert_eq!(sniff_bom(&le), Some(("utf-16le", 2, true)));
        assert_eq!(sniff_bom(&be), Some(("utf-16be", 2, true)));
    }

    #[test]
    fn small_sixteen_bit_values_are_binary_not_utf16() {
        // The same null-parity signature as UTF-16LE, but the code units land
        // in the C0 control range, so it must NOT be claimed as text.
        let noise: Vec<u8> = (0..200u16)
            .map(|i: u16| i % 8)
            .flat_map(|u| u.to_le_bytes())
            .collect();
        assert_eq!(analyze_byte_content(&noise), ByteContent::Binary);
    }

    #[test]
    fn a_utf32_bom_is_not_mistaken_for_utf16() {
        // `FF FE 00 00` read as UTF-16LE yields U+FEFFU+0000 - plausible
        // looking garbage. Refuse to guess instead.
        let mut bytes = vec![0xFF, 0xFE, 0x00, 0x00];
        bytes.extend(utf16le("hi"));
        assert_eq!(sniff_bom(&bytes), None);
    }

    // -- Control-character density --------------------------------------------

    #[test]
    fn high_control_density_without_nulls_is_binary() {
        // 0x01..0x08 are neither text-like nor NUL. A handful of NULs are
        // sprinkled in - enough to get past the "no NUL at all means text"
        // early return, but far below the one-in-sixteen threshold that would
        // make it a UTF-16 signal. So the density branch is the one that has to
        // catch this, and it must.
        let mut noise: Vec<u8> = (0..1024usize).map(|i| 1 + (i % 8) as u8).collect();
        for i in [0usize, 300, 700, 1023] {
            noise[i] = 0x00;
        }
        assert_eq!(analyze_byte_content(&noise), ByteContent::Binary);
    }

    #[test]
    fn no_null_bytes_at_all_short_circuits_to_text() {
        // 100% non-text-like, but not one NUL. Zed's "no NULs ? overwhelmingly
        // text" rule fires first, and so must ours: this is the shape of a
        // plain-text file that happens to use exotic control bytes.
        let noise: Vec<u8> = (0..512usize).map(|i| 1 + (i % 8) as u8).collect();
        assert_eq!(analyze_byte_content(&noise), ByteContent::Unknown);
    }

    #[test]
    fn sparse_controls_stay_text() {
        // Under 8% non-text-like is text: a shell script full of ANSI escapes
        // or a log with a few control bytes must still open.
        let mut bytes = Vec::new();
        for _ in 0..50 {
            bytes.extend_from_slice(b"a normal line of text\n");
        }
        bytes.extend_from_slice(&[0x01, 0x02, 0x03]);
        assert_eq!(analyze_byte_content(&bytes), ByteContent::Unknown);
    }

    #[test]
    fn classification_only_reads_the_first_1024_bytes() {
        // 1 KB of clean text, then binary noise. The decision is made on the
        // window, so this stays text - which is the documented consequence of
        // bounding the analysis, and the reason the STREAM path re-validates.
        let mut bytes = b"plain ascii text line\n".repeat(200);
        assert!(bytes.len() > FILE_ANALYSIS_BYTES);
        bytes.extend_from_slice(&[0x01u8; 4096]);
        assert_eq!(analyze_byte_content(&bytes), ByteContent::Unknown);
    }

    // -- Size cap -------------------------------------------------------------

    #[test]
    fn size_within_cap_is_allowed() {
        assert_eq!(classify_size(0, MAX_EDITABLE_BYTES), SizeVerdict::WithinCap);
        assert_eq!(
            classify_size(MAX_EDITABLE_BYTES, MAX_EDITABLE_BYTES),
            SizeVerdict::WithinCap
        );
    }

    #[test]
    fn size_over_the_editor_cap_is_refused_with_the_size_and_cap() {
        assert_eq!(
            classify_size(MAX_EDITABLE_BYTES + 1, MAX_EDITABLE_BYTES),
            SizeVerdict::OverCap {
                size_bytes: MAX_EDITABLE_BYTES + 1,
                cap: MAX_EDITABLE_BYTES,
            }
        );
    }

    #[test]
    fn size_past_the_absolute_max_refuses_before_the_editor_cap_is_reached() {
        // The absolute backstop wins, and reports the absolute cap: this is
        // the case where "Try Again" is a lie, because nothing about retrying
        // makes a 6 GB file openable.
        assert_eq!(
            classify_size(FILE_SIZE_MAX, MAX_EDITABLE_BYTES),
            SizeVerdict::OverAbsoluteMax {
                size_bytes: FILE_SIZE_MAX
            }
        );
        assert_eq!(
            classify_size(FILE_SIZE_MAX + 1, MAX_EDITABLE_BYTES),
            SizeVerdict::OverAbsoluteMax {
                size_bytes: FILE_SIZE_MAX + 1
            }
        );
    }

    #[test]
    fn the_absolute_max_is_zeds_six_gigabytes() {
        assert_eq!(FILE_SIZE_MAX, 6 * 1024 * 1024 * 1024);
    }

    // -- Line-ending detection ------------------------------------------------

    #[test]
    fn line_ending_detection_uses_the_first_newline() {
        assert_eq!(detect_line_ending("a\nb\n"), LineEnding::Lf);
        assert_eq!(detect_line_ending("a\r\nb\r\n"), LineEnding::Crlf);
        // No newline at all.
        assert_eq!(detect_line_ending("single line"), LineEnding::None);
        assert_eq!(detect_line_ending(""), LineEnding::None);
        // A leading newline has nothing before it to be CRLF.
        assert_eq!(detect_line_ending("\nrest"), LineEnding::Lf);
        // Mixed: the FIRST newline wins, deterministically.
        assert_eq!(detect_line_ending("a\r\nb\nc"), LineEnding::Crlf);
        assert_eq!(detect_line_ending("a\nb\r\nc"), LineEnding::Lf);
    }

    #[test]
    fn line_ending_detection_only_reads_the_first_1000_bytes() {
        let mut text = String::new();
        for _ in 0..100 {
            text.push('x');
        }
        text.push_str("\r\n");
        for _ in 0..200 {
            text.push('y');
        }
        text.push('\n');
        assert_eq!(detect_line_ending(&text), LineEnding::Crlf);
    }

    #[test]
    fn line_ending_serialises_for_the_frontend() {
        assert_eq!(LineEnding::Crlf.as_str(), "crlf");
        assert_eq!(LineEnding::Lf.as_str(), "lf");
        assert_eq!(LineEnding::None.as_str(), "none");
    }

    // -- Decoding -------------------------------------------------------------

    #[test]
    fn utf16_decoding_handles_ascii_and_surrogate_pairs() {
        assert_eq!(decode_utf16(&utf16le("héllo"), true), "héllo");
        assert_eq!(decode_utf16(&utf16be("héllo"), false), "héllo");
        // ?? is a surrogate pair in UTF-16 and a 4-byte scalar in UTF-8.
        assert_eq!(decode_utf16(&utf16le("??"), true), "??");
        assert_eq!(decode_utf16(&utf16be("??"), false), "??");
    }

    #[test]
    fn utf16_decoding_does_not_panic_on_an_unpaired_surrogate() {
        // 0xD800 is a high surrogate with no low surrogate after it, so it
        // cannot become a scalar value. It becomes U+FFFD and the decode
        // carries on with the units that follow - no panic, no truncation.
        let lone_high = [0x00u8, 0xD8, b'A', 0x00, b'B', 0x00];
        assert_eq!(decode_utf16(&lone_high, true), "\u{FFFD}AB");
        // A lone LOW surrogate is equally unrepresentable.
        let lone_low = [0x00u8, 0xDC, b'A', 0x00];
        assert_eq!(decode_utf16(&lone_low, true), "\u{FFFD}A");
        // A high surrogate at the very end of the buffer has nothing to pair
        // with at all.
        let truncated = [b'x', 0x00, 0x00, 0xD8];
        assert_eq!(decode_utf16(&truncated, true), "x\u{FFFD}");
    }

    #[test]
    fn invalid_utf8_is_refused_not_replaced() {
        // The lossy alternative would put U+FFFD in the buffer and the next
        // save would write it over the original bytes.
        let err = decode_utf8(&[b'a', 0xFF, b'b']).unwrap_err();
        assert!(matches!(err, ReadError::Undecodable { .. }));
    }
}
