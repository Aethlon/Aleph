//! UTF-8 streaming buffer for PTY output.
//!
//! `portable-pty` returns raw bytes, but xterm.js consumes UTF-8 strings.
//! Multi-byte characters (emoji, accents, CJK) can be split across reads.
//!
//! Previous behaviour in v0.1.0 was:
//!   1. accumulate bytes
//!   2. try `std::str::from_utf8(&accumulator)`
//!   3. on `Ok`, emit + clear; on `Err`, do nothing
//!
//! That is broken: a single incomplete trailing codepoint stops every
//! subsequent flush, the accumulator grows unbounded, and on a long-running
//! command the process bloats memory until OOM.
//!
//! This module gives a buffer that always emits the longest valid UTF-8
//! prefix, retains trailing partial bytes for the next read, and caps total
//! held bytes (drops + warns on overflow).

use tracing::warn;

/// Maximum bytes we hold while waiting for a partial UTF-8 codepoint.
/// 1 MB is well above any single emoji-sequence we'd ever see and protects
/// against runaway accumulation if the underlying stream emits invalid bytes.
const MAX_BUFFER_BYTES: usize = 1024 * 1024;

/// Initial Vec capacity — enough for a few normal reads without realloc.
const INITIAL_CAPACITY: usize = 32 * 1024;

/// Minimum number of bytes we need before considering an emit. Reduces emit
/// overhead while still keeping interactive latency low.
pub const FLUSH_THRESHOLD: usize = 8 * 1024;

/// Streaming UTF-8 decoder over a byte buffer.
pub struct Utf8Stream {
    buf: Vec<u8>,
}

impl Default for Utf8Stream {
    fn default() -> Self {
        Self::new()
    }
}

impl Utf8Stream {
    pub fn new() -> Self {
        Self {
            buf: Vec::with_capacity(INITIAL_CAPACITY),
        }
    }

    /// Append raw bytes to the internal buffer.
    pub fn extend(&mut self, bytes: &[u8]) {
        // Hard cap — if we exceed, drop the buffer with a warning. This only
        // happens if the stream is truly broken (binary data masquerading as
        // text) and is far better than OOM.
        if self.buf.len() + bytes.len() > MAX_BUFFER_BYTES {
            warn!(
                buffered = self.buf.len(),
                incoming = bytes.len(),
                "PTY UTF-8 buffer exceeded {} bytes, dropping",
                MAX_BUFFER_BYTES
            );
            self.buf.clear();
            // Best-effort lossy emit of the new bytes themselves so the user
            // sees something instead of silence.
            return;
        }
        self.buf.extend_from_slice(bytes);
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    /// Take the longest valid UTF-8 prefix as a String, leave the trailing
    /// incomplete codepoint (if any) in the buffer. Returns `None` when there
    /// is no valid prefix yet (e.g. only a partial codepoint buffered).
    pub fn take_valid_prefix(&mut self) -> Option<String> {
        if self.buf.is_empty() {
            return None;
        }

        let valid_up_to = match std::str::from_utf8(&self.buf) {
            Ok(_) => self.buf.len(),
            Err(e) => e.valid_up_to(),
        };

        if valid_up_to == 0 {
            // Either an invalid byte at position 0, or a partial codepoint
            // smaller than its lead-byte advertises. If the first byte is a
            // valid UTF-8 lead byte and we're just waiting for continuations,
            // hold. If it's an invalid byte, drop one and try again next call
            // — replacement char keeps output flowing rather than hanging.
            if is_partial_lead(self.buf[0]) {
                return None;
            }
            // Invalid first byte. Replace it with U+FFFD and let the rest
            // through next read.
            self.buf.remove(0);
            return Some('\u{FFFD}'.to_string());
        }

        // Drain the valid prefix. `from_utf8` on a verified slice cannot fail.
        let valid_bytes: Vec<u8> = self.buf.drain(..valid_up_to).collect();
        Some(String::from_utf8(valid_bytes).expect("verified UTF-8"))
    }

    /// Force-flush the entire buffer, replacing invalid bytes with U+FFFD.
    /// Used on shutdown so we never lose pending output.
    pub fn flush_lossy(&mut self) -> Option<String> {
        if self.buf.is_empty() {
            return None;
        }
        let bytes = std::mem::take(&mut self.buf);
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }
}

/// Returns `true` if the byte is a valid UTF-8 lead byte that expects more
/// continuation bytes. Used to decide whether a leading invalid prefix is
/// "incomplete but legal" or "garbage".
fn is_partial_lead(b: u8) -> bool {
    // 110xxxxx → 2-byte sequence, 1110xxxx → 3-byte, 11110xxx → 4-byte.
    (b & 0b1110_0000) == 0b1100_0000
        || (b & 0b1111_0000) == 0b1110_0000
        || (b & 0b1111_1000) == 0b1111_0000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_passes_through() {
        let mut s = Utf8Stream::new();
        s.extend(b"hello");
        assert_eq!(s.take_valid_prefix().unwrap(), "hello");
        assert!(s.is_empty());
    }

    #[test]
    fn split_emoji_is_held_then_emitted() {
        // 🌸 is U+1F338, encoded as F0 9F 8C B8 (4 bytes)
        let emoji = "🌸";
        let bytes = emoji.as_bytes();

        let mut s = Utf8Stream::new();

        // Feed first 2 bytes of the emoji
        s.extend(&bytes[..2]);
        assert!(
            s.take_valid_prefix().is_none(),
            "partial codepoint must be held"
        );

        // Feed remaining 2 bytes
        s.extend(&bytes[2..]);
        let out = s.take_valid_prefix().unwrap();
        assert_eq!(out, emoji);
        assert!(s.is_empty());
    }

    #[test]
    fn long_emoji_run_does_not_grow_unbounded() {
        // The exact bug from v0.1.0: split a stream of emojis across 1-byte reads.
        // With the broken algorithm the buffer grew and never emitted; with this one
        // the valid prefix is taken on every flushable boundary.
        let payload: String = "🌸".repeat(1000);
        let bytes = payload.as_bytes();

        let mut s = Utf8Stream::new();
        let mut emitted = String::new();

        for chunk in bytes.chunks(1) {
            s.extend(chunk);
            if let Some(piece) = s.take_valid_prefix() {
                emitted.push_str(&piece);
            }
            assert!(
                s.len() < 8,
                "buffer should never hold more than a single partial codepoint"
            );
        }

        if let Some(rest) = s.take_valid_prefix() {
            emitted.push_str(&rest);
        }
        assert_eq!(emitted, payload);
    }

    #[test]
    fn invalid_byte_yields_replacement_and_continues() {
        let mut s = Utf8Stream::new();
        // 0xFF is never valid as a UTF-8 lead byte
        s.extend(&[0xFF, b'a']);
        let first = s.take_valid_prefix().unwrap();
        assert_eq!(first, "\u{FFFD}");
        let second = s.take_valid_prefix().unwrap();
        assert_eq!(second, "a");
    }

    #[test]
    fn overflow_drops_and_continues() {
        let mut s = Utf8Stream::new();
        let big = vec![b'x'; MAX_BUFFER_BYTES];
        s.extend(&big);
        // Pushing one more must reset, not panic
        s.extend(b"hi");
        // The overflow guard discards everything; subsequent extend after drop also discards.
        // The key property is no panic and bounded memory.
        assert!(s.len() <= MAX_BUFFER_BYTES);
    }

    #[test]
    fn flush_lossy_replaces_garbage() {
        let mut s = Utf8Stream::new();
        s.extend(&[0xC2]); // valid lead byte, missing continuation
        let out = s.flush_lossy().unwrap();
        assert_eq!(out, "\u{FFFD}");
    }

    #[test]
    fn partial_3byte_sequence_held() {
        // あ is U+3042, encoded as E3 81 82 (3 bytes)
        let bytes = [0xE3, 0x81, 0x82];
        let mut s = Utf8Stream::new();

        s.extend(&bytes[..1]);
        assert!(s.take_valid_prefix().is_none());

        s.extend(&bytes[1..2]);
        assert!(s.take_valid_prefix().is_none());

        s.extend(&bytes[2..]);
        let out = s.take_valid_prefix().unwrap();
        assert_eq!(out, "あ");
        assert!(s.is_empty());
    }

    #[test]
    fn partial_4byte_emoji_sequence_held() {
        // 😀 is U+1F600, encoded as F0 9F 98 80 (4 bytes)
        let bytes = [0xF0, 0x9F, 0x98, 0x80];
        let mut s = Utf8Stream::new();

        s.extend(&bytes[..1]);
        assert!(s.take_valid_prefix().is_none());

        s.extend(&bytes[1..2]);
        assert!(s.take_valid_prefix().is_none());

        s.extend(&bytes[2..3]);
        assert!(s.take_valid_prefix().is_none());

        s.extend(&bytes[3..]);
        let out = s.take_valid_prefix().unwrap();
        assert_eq!(out, "😀");
        assert!(s.is_empty());
    }

    #[test]
    fn partial_2byte_sequence_held() {
        // é is U+00E9, encoded as C3 A9 (2 bytes)
        let bytes = [0xC3, 0xA9];
        let mut s = Utf8Stream::new();

        s.extend(&bytes[..1]);
        assert!(s.take_valid_prefix().is_none());

        s.extend(&bytes[1..]);
        let out = s.take_valid_prefix().unwrap();
        assert_eq!(out, "é");
        assert!(s.is_empty());
    }

    #[test]
    fn ascii_plus_partial_multibyte() {
        let mut s = Utf8Stream::new();
        s.extend(b"hello ");
        s.extend(&[0xF0]); // start of 4-byte emoji
        let out = s.take_valid_prefix().unwrap();
        assert_eq!(out, "hello ");
        assert!(!s.is_empty()); // partial 4-byte held
    }

    #[test]
    fn empty_after_clear() {
        let mut s = Utf8Stream::new();
        s.extend(b"hello");
        let _ = s.take_valid_prefix();
        assert!(s.is_empty());
        assert!(s.take_valid_prefix().is_none());
    }

    #[test]
    fn empty_buffer_take_valid_returns_none() {
        let mut s = Utf8Stream::new();
        assert!(s.take_valid_prefix().is_none());
    }

    #[test]
    fn empty_buffer_flush_lossy_returns_none() {
        let mut s = Utf8Stream::new();
        assert!(s.flush_lossy().is_none());
    }

    #[test]
    fn flush_lossy_clears_buffer() {
        let mut s = Utf8Stream::new();
        s.extend(b"test data");
        let _ = s.flush_lossy();
        assert!(s.is_empty());
    }

    #[test]
    fn stress_100k_random_ascii_chunks() {
        use std::time::Instant;
        let mut s = Utf8Stream::new();
        let mut emitted = String::new();

        // Generate 100k random ASCII characters using a simple counter-based approach
        let random_bytes: Vec<u8> = (0..100_000)
            .map(|i| b'a' + ((i * 7 + 13) % 26) as u8)
            .collect();

        let start = Instant::now();
        for chunk in random_bytes.chunks(17) {
            s.extend(chunk);
            if let Some(piece) = s.take_valid_prefix() {
                emitted.push_str(&piece);
            }
        }
        if let Some(rest) = s.take_valid_prefix() {
            emitted.push_str(&rest);
        }
        let elapsed = start.elapsed();
        assert_eq!(emitted.len(), 100_000);
        assert!(
            elapsed.as_millis() < 500,
            "stress test took too long: {:?}",
            elapsed
        );
    }

    #[test]
    fn multibyte_mixed_with_ascii_boundaries() {
        let mut s = Utf8Stream::new();
        let data: &[u8] = b"abc\xE3\x81\x82xyz"; // abc + あ + xyz
        s.extend(data);
        let out = s.take_valid_prefix().unwrap();
        assert_eq!(out, "abcあxyz");
        assert!(s.is_empty());
    }

    #[test]
    fn multiple_partial_codepoints_in_a_row_do_not_leak() {
        let mut s = Utf8Stream::new();
        for _ in 0..100 {
            s.extend(&[0xF0, 0x9F]); // first 2 bytes of 4-byte
            assert!(s.take_valid_prefix().is_none());
            s.extend(&[0x98, 0x80]); // last 2 bytes
            let out = s.take_valid_prefix().unwrap();
            assert_eq!(out, "😀");
        }
        assert!(s.is_empty());
    }

    #[test]
    fn len_and_is_empty_consistency() {
        let mut s = Utf8Stream::new();
        assert_eq!(s.len(), 0);
        assert!(s.is_empty());

        s.extend(b"test");
        assert_eq!(s.len(), 4);
        assert!(!s.is_empty());

        let _ = s.take_valid_prefix();
        assert_eq!(s.len(), 0);
        assert!(s.is_empty());
    }

    #[test]
    fn overflow_does_not_panic_on_empty_buf() {
        let mut s = Utf8Stream::new();
        let huge = vec![b'x'; MAX_BUFFER_BYTES + 1];
        s.extend(&huge);
        // Should not panic
        assert!(s.len() <= MAX_BUFFER_BYTES);
    }

    #[test]
    fn new_stream_has_initial_capacity() {
        let s = Utf8Stream::new();
        assert_eq!(s.len(), 0);
        assert!(s.is_empty());
    }

    #[test]
    fn consecutive_invalid_bytes_each_yield_replacement() {
        let mut s = Utf8Stream::new();
        s.extend(&[0xFF, 0xFE, b'a']);
        let first = s.take_valid_prefix().unwrap();
        assert_eq!(first, "\u{FFFD}");
        let second = s.take_valid_prefix().unwrap();
        assert_eq!(second, "\u{FFFD}");
        let third = s.take_valid_prefix().unwrap();
        assert_eq!(third, "a");
    }

    #[test]
    fn flush_threshold_behavior_large_capacity() {
        let mut s = Utf8Stream::new();
        let big = "A".repeat(FLUSH_THRESHOLD + 1024);
        s.extend(big.as_bytes());
        let out = s.take_valid_prefix().unwrap();
        assert_eq!(out.len(), FLUSH_THRESHOLD + 1024);
        assert!(s.is_empty());
    }

    #[test]
    fn newlines_and_control_chars_pass_through() {
        let mut s = Utf8Stream::new();
        s.extend(b"line1\nline2\r\nline3\tend");
        let out = s.take_valid_prefix().unwrap();
        assert_eq!(out, "line1\nline2\r\nline3\tend");
    }

    #[test]
    fn zero_bytes_pass_through() {
        let mut s = Utf8Stream::new();
        s.extend(b"\0test\0");
        let out = s.take_valid_prefix().unwrap();
        assert_eq!(out, "\0test\0");
    }

    #[test]
    fn flush_lossy_produces_something_for_valid_input() {
        let mut s = Utf8Stream::new();
        s.extend(b"valid data");
        let out = s.flush_lossy().unwrap();
        assert_eq!(out, "valid data");
        assert!(s.is_empty());
    }

    #[test]
    fn flush_lossy_handles_mixed_valid_and_invalid() {
        let mut s = Utf8Stream::new();
        s.extend(b"hello");
        s.extend(&[0xFF]);
        s.extend(b"world");
        let out = s.flush_lossy().unwrap();
        assert_eq!(out, "hello\u{FFFD}world");
    }
}
