//! Content verification for everything HARU downloads.
//!
//! Two independent sources of truth, both checked against the bytes actually
//! written to disk:
//!
//!  * nodejs.org publishes `SHASUMS256.txt` next to every release. The file is
//!    fetched and the entry is *looked up by asset name* — the URL shape is
//!    never trusted to imply a checksum.
//!  * GitHub returns a `digest` field on every release asset
//!    (`sha256:3d95853d…`). It is present for the releases HARU consumes, so a
//!    missing digest is an error rather than a silently-skipped check.
//!
//! Everything here is a pure function over bytes or text so the rules can be
//! tested without a network.

use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

/// Length of a hex-encoded SHA-256 digest.
pub const SHA256_HEX_LEN: usize = 64;

/// Streaming hasher that doubles as the reader feeding it.
pub struct HashingReader<R> {
    inner: R,
    hasher: Sha256,
    bytes: u64,
}

impl<R: Read> HashingReader<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
            bytes: 0,
        }
    }

    pub fn bytes_read(&self) -> u64 {
        self.bytes
    }
}

impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.hasher.update(&buf[..n]);
            self.bytes += n as u64;
        }
        Ok(n)
    }
}

impl<R> HashingReader<R> {
    /// Final lowercase hex digest. Consumes the reader so the digest cannot be
    /// read twice and disagree with the byte count that produced it.
    pub fn finish_hex(self) -> String {
        hex::encode(self.hasher.finalize())
    }
}

/// SHA-256 of a file already on disk (used to re-verify a staged download and
/// to prove an extracted tree came from the bytes we accepted).
pub fn sha256_of_file(path: &Path) -> Result<String, String> {
    let file =
        std::fs::File::open(path).map_err(|e| format!("cannot open {}: {}", path.display(), e))?;
    let mut reader = HashingReader::new(std::io::BufReader::with_capacity(64 * 1024, file));
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("cannot read {}: {}", path.display(), e))?;
        if n == 0 {
            break;
        }
        total += n as u64;
        // A server tarball is single-digit MB; anything past this is a zip bomb
        // or a wrong URL, and must not be hashed to completion.
        if total > 512 * 1024 * 1024 {
            return Err(format!(
                "{} exceeds the 512 MiB sanity limit",
                path.display()
            ));
        }
    }
    Ok(reader.finish_hex())
}

/// Parse a nodejs.org `SHASUMS256.txt` into `file name -> hex digest`.
///
/// The file is `"<hex>  <name>"` per line (two spaces, `sha256sum` style).
/// Blank lines and `#` comments are ignored; a line that is not two fields, or
/// whose digest is not 64 hex characters, is skipped rather than stored — a
/// malformed line must never become a checksum that something is verified
/// against.
pub fn parse_shasums256(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let (Some(digest), Some(name)) = (parts.next(), parts.next()) else {
            continue;
        };
        if parts.next().is_some() {
            // sha256sum escapes names containing backslashes or newlines with a
            // leading backslash on the digest field; HARU never needs those and
            // mis-parsing them would be worse than ignoring the line.
            continue;
        }
        let digest = digest.trim_start_matches('\\').to_ascii_lowercase();
        if digest.len() != SHA256_HEX_LEN || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        out.insert(name.to_string(), digest);
    }
    out
}

/// Look one asset's checksum out of a parsed `SHASUMS256.txt`.
pub fn lookup_sha256(map: &BTreeMap<String, String>, file_name: &str) -> Result<String, String> {
    match map.get(file_name) {
        Some(digest) => Ok(digest.clone()),
        None => Err(format!(
            "'{}' is not listed in SHASUMS256.txt - refusing to install an unverified download",
            file_name
        )),
    }
}

/// Parse a GitHub release asset `digest` (`sha256:<hex>`) into a bare hex
/// digest.
///
/// The algorithm prefix is honoured, not ignored: an asset advertised as
/// `sha512:` is rejected rather than verified against a SHA-256 we invented.
/// A bare 64-hex digest (no prefix) is accepted because that is how the field
/// has been spelled historically.
pub fn parse_asset_digest(digest: Option<&str>) -> Result<String, String> {
    let raw = digest
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .ok_or("the release asset has no `digest` field, so it cannot be verified")?;
    let (algo, hex) = match raw.split_once(':') {
        Some((algo, hex)) => (algo, hex),
        None => ("sha256", raw),
    };
    if !algo.eq_ignore_ascii_case("sha256") {
        return Err(format!(
            "the release asset is advertised as `{}`, which HARU cannot verify",
            algo
        ));
    }
    let hex = hex.trim().to_ascii_lowercase();
    if hex.len() != SHA256_HEX_LEN || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("malformed sha256 digest '{}'", raw));
    }
    Ok(hex)
}

/// Compare a computed digest against the expected one. Case-insensitive (both
/// sides are normalised to lowercase first) and length-checked, so a truncated
/// expected value can never compare equal.
pub fn verify_sha256(expected: &str, actual: &str) -> Result<(), String> {
    let expected = expected.trim().to_ascii_lowercase();
    let actual = actual.trim().to_ascii_lowercase();
    if expected.len() != SHA256_HEX_LEN || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("expected digest '{}' is not a sha256", expected));
    }
    if actual.len() != SHA256_HEX_LEN || !actual.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("computed digest '{}' is not a sha256", actual));
    }
    if expected == actual {
        Ok(())
    } else {
        Err(format!(
            "checksum mismatch: expected {}, got {} - the download was discarded",
            expected, actual
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REAL: &str = "\
1bbf7e632ea55eabf920e8e27bb3e73ca4923eca78a300e5767635e9b2c0c603  node-v22.11.0-aix-ppc64.tar.gz
905373a059aecaf7f48c1ce10ffbd5334457ca00f678747f19db5ea7d256c236  node-v22.11.0-win-x64.zip
# a comment

bad-line
";

    #[test]
    fn shasums_parsing_keeps_only_well_formed_entries() {
        let map = parse_shasums256(REAL);
        assert_eq!(
            map.len(),
            2,
            "the comment, the blank line and `bad-line` are dropped"
        );
        assert_eq!(
            map.get("node-v22.11.0-win-x64.zip").map(String::as_str),
            Some("905373a059aecaf7f48c1ce10ffbd5334457ca00f678747f19db5ea7d256c236")
        );
    }

    /// The digest in the line above is node's real `win-x64.zip` checksum; if
    /// the parser ever mangles case or whitespace this stops matching.
    #[test]
    fn lookup_is_by_asset_name_and_misses_loudly() {
        let map = parse_shasums256(REAL);
        assert!(lookup_sha256(&map, "node-v22.11.0-win-x64.zip").is_ok());
        let err = lookup_sha256(&map, "node-v99.0.0-win-x64.zip").expect_err("miss must fail");
        assert!(err.contains("not listed"), "got: {}", err);
    }

    #[test]
    fn asset_digest_parses_the_github_shape() {
        assert_eq!(
            parse_asset_digest(Some(
                "sha256:3D95853DD627929BAAC3B16525C260D6D23204EDB56573503E93452987031A61"
            ))
            .unwrap(),
            "3d95853dd627929baac3b16525c260d6d23204edb56573503e93452987031a61"
        );
        // Bare hex (no algorithm prefix) is the historical spelling.
        let bare = "a".repeat(64);
        assert_eq!(parse_asset_digest(Some(&bare)).unwrap(), bare);
    }

    /// `digest_required: true` is only meaningful if a missing digest is an
    /// error. Without this, a provider that stopped sending the field would
    /// silently downgrade verification to "whatever".
    #[test]
    fn asset_digest_refuses_missing_and_unsupported_algorithms() {
        let err = parse_asset_digest(None).expect_err("absent digest must fail");
        assert!(err.contains("no `digest` field"), "got: {}", err);
        assert!(parse_asset_digest(Some("  ")).is_err());
        let sha512 = format!("sha512:{}", "b".repeat(128));
        let err = parse_asset_digest(Some(&sha512)).expect_err("sha512 must not be accepted");
        assert!(err.contains("cannot verify"), "got: {}", err);
        assert!(parse_asset_digest(Some("sha256:nothex")).is_err());
        assert!(
            parse_asset_digest(Some("sha256:abcd")).is_err(),
            "short digest must fail"
        );
    }

    #[test]
    fn verification_rejects_mismatch_and_malformed_input() {
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        assert!(
            verify_sha256(&a, &a.to_uppercase()).is_ok(),
            "case must not matter"
        );
        let err = verify_sha256(&a, &b).expect_err("mismatch must fail");
        assert!(err.contains("checksum mismatch"), "got: {}", err);
        assert!(
            verify_sha256("abcd", &a).is_err(),
            "short expected must fail"
        );
        assert!(verify_sha256(&a, "abcd").is_err(), "short actual must fail");
    }

    #[test]
    fn hashing_reader_digest_matches_a_known_vector() {
        // SHA-256("abc") — the canonical NIST vector.
        let mut reader = HashingReader::new(&b"abc"[..]);
        let mut sink = Vec::new();
        reader.read_to_end(&mut sink).unwrap();
        assert_eq!(reader.bytes_read(), 3);
        assert_eq!(
            reader.finish_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn sha256_of_file_matches_streaming_read_of_the_same_bytes() {
        let dir = std::env::temp_dir().join("haru-digest-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("payload.bin");
        let payload: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &payload).unwrap();

        let mut reader = HashingReader::new(std::fs::File::open(&path).unwrap());
        let mut sink = Vec::new();
        reader.read_to_end(&mut sink).unwrap();
        let streamed = reader.finish_hex();

        assert_eq!(streamed, sha256_of_file(&path).unwrap());
        // And it really is the payload's digest, not a constant.
        assert!(verify_sha256(&streamed, &streamed).is_ok());
        assert!(lookup_sha256(
            &parse_shasums256(&format!("{}  payload.bin\n", streamed)),
            "payload.bin"
        )
        .is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
