//! Webhook signature security: a dependency-free SHA-256 / HMAC-SHA256.
//!
//! `haru-server` gains no new crates for this slice, so the digest is
//! implemented here and pinned to the FIPS 180-4 / RFC 4231 vectors in tests.
//!
//! Signing protocol (documented contract for senders):
//! - The trigger is created with a `secret`. The server stores only
//!   `secret_hash = hex(SHA256(secret))` ([`hash_secret`]); the plaintext is
//!   never persisted and never returned after creation (a server-generated
//!   secret is returned exactly once, in the create response).
//! - The HMAC signing key is the 32 raw bytes of `SHA256(secret)` (i.e. the
//!   bytes decoded from `secret_hash`). Senders that negotiated the raw
//!   secret may instead present it in `X-Haru-Webhook-Secret`; the server
//!   then checks `SHA256(presented) == secret_hash` in constant time and
//!   also accepts a signature made directly with the raw secret as key.
//! - Signed message: `"{timestamp_header}." ++ body` where the timestamp
//!   header is the exact `X-Haru-Timestamp` value sent.
//! - `X-Haru-Signature`: `sha256=<hex>` (bare hex is also accepted).
//! - Replay protection: timestamps must be within
//!   [`WEBHOOK_TOLERANCE_MS`] of server time, and every accepted
//!   `(delivery_id, signature fingerprint)` pair is recorded durably in the
//!   trigger store; a second delivery with either value is a replay.

/// Maximum clock skew accepted on a webhook timestamp (5 minutes).
pub const WEBHOOK_TOLERANCE_MS: i64 = 300_000;

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// SHA-256 digest of `data` (FIPS 180-4).
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex_encode(&sha256(data))
}

/// The persisted form of a webhook secret. Only this digest is stored.
pub fn hash_secret(secret: &str) -> String {
    sha256_hex(secret.as_bytes())
}

/// HMAC-SHA256 (RFC 2104) with a 64-byte block size.
pub fn hmac_sha256(key: &[u8], message: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        let digest = sha256(key);
        block[..32].copy_from_slice(&digest);
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + message.len());
    inner.extend(block.iter().map(|b| b ^ 0x36));
    inner.extend_from_slice(message);
    let inner_hash = sha256(&inner);
    let mut outer = Vec::with_capacity(64 + 32);
    outer.extend(block.iter().map(|b| b ^ 0x5c));
    outer.extend_from_slice(&inner_hash);
    sha256(&outer)
}

pub fn hmac_sha256_hex(key: &[u8], message: &[u8]) -> String {
    hex_encode(&hmac_sha256(key, message))
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

pub fn hex_decode(text: &str) -> Option<Vec<u8>> {
    let text = text.trim();
    if text.len() % 2 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(text.len() / 2);
    let bytes = text.as_bytes();
    let val = |b: u8| -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    };
    for pair in bytes.chunks_exact(2) {
        out.push((val(pair[0])? << 4) | val(pair[1])?);
    }
    Some(out)
}

/// Constant-time equality (length differences still short-circuit on length,
/// which is not secret here: digests are fixed-size).
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Parse an `X-Haru-Timestamp` value: unix milliseconds, or unix seconds
/// (values below 10^11) which are scaled up.
pub fn parse_webhook_timestamp(raw: &str) -> Option<i64> {
    let value: i64 = raw.trim().parse().ok()?;
    if value < 100_000_000_000 {
        Some(value.saturating_mul(1_000))
    } else {
        Some(value)
    }
}

pub fn timestamp_fresh(timestamp_header: &str, now_ms: i64) -> bool {
    match parse_webhook_timestamp(timestamp_header) {
        Some(ts) => (now_ms - ts).abs() <= WEBHOOK_TOLERANCE_MS,
        None => false,
    }
}

/// Extract the raw signature bytes from `sha256=<hex>` or bare hex.
pub fn parse_signature_header(raw: &str) -> Option<Vec<u8>> {
    let hex = raw
        .trim()
        .strip_prefix("sha256=")
        .or_else(|| raw.trim().strip_prefix("SHA256="))
        .unwrap_or_else(|| raw.trim());
    let bytes = hex_decode(hex)?;
    if bytes.len() != 32 {
        return None;
    }
    Some(bytes)
}

/// Verify a webhook signature. On success returns a stable fingerprint of
/// `(timestamp, signature)` for the durable replay log.
///
/// Accepted keys, in order:
/// 1. the 32 bytes decoded from `secret_hash` (the documented protocol —
///    senders sign with `SHA256(secret)`), and
/// 2. when `presented_secret` is supplied and its hash matches
///    `secret_hash`, the raw presented secret bytes.
pub fn verify_webhook_signature(
    secret_hash: &str,
    presented_secret: Option<&str>,
    signature_header: Option<&str>,
    timestamp_header: Option<&str>,
    body: &[u8],
    now_ms: i64,
) -> Result<String, String> {
    let timestamp_header = timestamp_header
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "missing X-Haru-Timestamp header".to_string())?;
    if !timestamp_fresh(timestamp_header, now_ms) {
        return Err("webhook timestamp is stale or invalid".to_string());
    }
    let signature = signature_header
        .and_then(parse_signature_header)
        .ok_or_else(|| "missing or malformed X-Haru-Signature header".to_string())?;
    let stored_key = hex_decode(secret_hash)
        .filter(|bytes| bytes.len() == 32)
        .ok_or_else(|| "trigger has no usable webhook secret".to_string())?;

    let mut message = Vec::with_capacity(timestamp_header.len() + 1 + body.len());
    message.extend_from_slice(timestamp_header.as_bytes());
    message.push(b'.');
    message.extend_from_slice(body);

    let mut candidate_keys: Vec<Vec<u8>> = vec![stored_key];
    if let Some(presented) = presented_secret.map(str::trim).filter(|v| !v.is_empty()) {
        let presented_hash = hash_secret(presented);
        if !constant_time_eq(presented_hash.as_bytes(), secret_hash.trim().as_bytes()) {
            return Err("presented webhook secret does not match".to_string());
        }
        candidate_keys.push(presented.as_bytes().to_vec());
    }
    let matched = candidate_keys
        .iter()
        .any(|key| constant_time_eq(&hmac_sha256(key, &message), &signature));
    if !matched {
        return Err("webhook signature mismatch".to_string());
    }
    let fingerprint_source = format!("{timestamp_header}.{}", hex_encode(&signature));
    Ok(sha256_hex(fingerprint_source.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_fips_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn hmac_matches_rfc4231_vectors() {
        // Test case 1: key = 20 x 0x0b.
        assert_eq!(
            hmac_sha256_hex(&[0x0b; 20], b"Hi There"),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        // Test case 2: key = "Jefe".
        assert_eq!(
            hmac_sha256_hex(b"Jefe", b"what do ya want for nothing?"),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        // Test case 6: key longer than the block size is hashed first.
        assert_eq!(
            hmac_sha256_hex(
                &[0xaa; 131],
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            ),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    fn sign_with(secret_hash_hex: &str, timestamp: &str, body: &[u8]) -> String {
        let key = hex_decode(secret_hash_hex).unwrap();
        let mut msg = timestamp.as_bytes().to_vec();
        msg.push(b'.');
        msg.extend_from_slice(body);
        format!("sha256={}", hmac_sha256_hex(&key, &msg))
    }

    #[test]
    fn verify_accepts_documented_key_and_rejects_tampering() {
        let secret = "correct horse battery staple";
        let hash = hash_secret(secret);
        let now = 1_700_000_000_000i64;
        let ts = now.to_string();
        let body = br#"{"action":"opened"}"#;
        let sig = sign_with(&hash, &ts, body);
        assert!(verify_webhook_signature(&hash, None, Some(&sig), Some(&ts), body, now).is_ok());
        // Tampered body.
        assert!(verify_webhook_signature(&hash, None, Some(&sig), Some(&ts), b"{}", now).is_err());
        // Wrong key.
        let wrong = sign_with(&hash_secret("other secret"), &ts, body);
        assert!(verify_webhook_signature(&hash, None, Some(&wrong), Some(&ts), body, now).is_err());
        // Stale timestamp (valid signature, old time).
        let old_ts = (now - WEBHOOK_TOLERANCE_MS - 1_000).to_string();
        let old_sig = sign_with(&hash, &old_ts, body);
        assert!(
            verify_webhook_signature(&hash, None, Some(&old_sig), Some(&old_ts), body, now)
                .is_err()
        );
        // Missing signature / timestamp.
        assert!(verify_webhook_signature(&hash, None, None, Some(&ts), body, now).is_err());
        assert!(verify_webhook_signature(&hash, None, Some(&sig), None, body, now).is_err());
    }

    #[test]
    fn verify_accepts_presented_raw_secret_only_when_it_matches() {
        let secret = "correct horse battery staple";
        let hash = hash_secret(secret);
        let now = 1_700_000_000_000i64;
        let ts = now.to_string();
        let body = br#"{"a":1}"#;
        let mut msg = ts.as_bytes().to_vec();
        msg.push(b'.');
        msg.extend_from_slice(body);
        let raw_sig = format!("sha256={}", hmac_sha256_hex(secret.as_bytes(), &msg));
        // Raw-secret signing works when the secret is presented and matches.
        assert!(verify_webhook_signature(
            &hash,
            Some(secret),
            Some(&raw_sig),
            Some(&ts),
            body,
            now
        )
        .is_ok());
        // Without presentation the raw-secret signature is not accepted.
        assert!(
            verify_webhook_signature(&hash, None, Some(&raw_sig), Some(&ts), body, now).is_err()
        );
        // A wrong presented secret is rejected even with a valid derived-key sig.
        let derived = sign_with(&hash, &ts, body);
        assert!(verify_webhook_signature(
            &hash,
            Some("wrong secret value"),
            Some(&derived),
            Some(&ts),
            body,
            now
        )
        .is_err());
    }

    #[test]
    fn timestamps_accept_seconds_or_milliseconds() {
        assert_eq!(
            parse_webhook_timestamp("1700000000"),
            Some(1_700_000_000_000)
        );
        assert_eq!(
            parse_webhook_timestamp("1700000000123"),
            Some(1_700_000_000_123)
        );
        assert_eq!(parse_webhook_timestamp("junk"), None);
        assert!(timestamp_fresh("1700000000", 1_700_000_000_000));
        assert!(!timestamp_fresh(
            &(1_700_000_000_000 - WEBHOOK_TOLERANCE_MS - 1).to_string(),
            1_700_000_000_000
        ));
    }
}
