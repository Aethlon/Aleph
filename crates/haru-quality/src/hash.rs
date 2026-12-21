//! Small deterministic hashes shared by the baseline, cache and boundary scan.
//!
//! FNV-1a is not cryptographic and does not need to be: it keys an in-memory
//! cache and shortens an over-long cycle rule. A collision only costs a cache
//! miss (the entry is also keyed by path and policy revision) or a shortened
//! cycle id that still carries the file list prefix.

/// Offset basis of 64-bit FNV-1a.
const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
/// 64-bit FNV prime.
const PRIME: u64 = 0x0000_0100_0000_01b3;

/// Incremental FNV-1a hasher.
#[derive(Debug, Clone)]
pub struct Fnv(u64);

impl Default for Fnv {
    fn default() -> Self {
        Self::new()
    }
}

impl Fnv {
    pub fn new() -> Self {
        Self(OFFSET)
    }

    pub fn write(&mut self, bytes: &[u8]) -> &mut Self {
        for byte in bytes {
            self.0 ^= *byte as u64;
            self.0 = self.0.wrapping_mul(PRIME);
        }
        self
    }

    /// Feed a length-prefixed string, so `("ab", "c")` and `("a", "bc")` differ.
    pub fn write_str(&mut self, text: &str) -> &mut Self {
        self.write(&(text.len() as u64).to_le_bytes());
        self.write(text.as_bytes())
    }

    pub fn write_u64(&mut self, value: u64) -> &mut Self {
        self.write(&value.to_le_bytes())
    }

    pub fn write_bool(&mut self, value: bool) -> &mut Self {
        self.write(&[value as u8])
    }

    pub fn finish(&self) -> u64 {
        self.0
    }
}

/// One-shot FNV-1a.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hasher = Fnv::new();
    hasher.write(bytes);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn length_prefixing_keeps_splits_distinct() {
        let mut a = Fnv::new();
        a.write_str("ab").write_str("c");
        let mut b = Fnv::new();
        b.write_str("a").write_str("bc");
        assert_ne!(a.finish(), b.finish());
    }

    #[test]
    fn hashing_is_deterministic() {
        assert_eq!(fnv1a(b"quality"), fnv1a(b"quality"));
        assert_ne!(fnv1a(b"quality"), fnv1a(b"Quality"));
    }
}
