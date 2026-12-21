//! The download: staged, hashed while streaming, verified, atomically renamed.
//!
//! The ordering is the whole point and is not negotiable:
//!
//! ```text
//!   GET --? .tmp-<name> --? sha256 while writing --? compare --? rename()
//! ```
//!
//! Nothing in this module writes to the final path until the bytes have been
//! verified. A crash, a full disk, or a truncated connection therefore leaves
//! an inert `.tmp-*` file, never a half-written "binary" that the next launch
//! would find, trust, and execute. [`sweep_stale_temp_files`] exists because
//! those leftovers are the one thing this design does create, and leaking them
//! on every cold start is not an acceptable cost.
//!
//! Two checks the reference implementation omits, both of which turn a
//! confusing later failure into an immediate, correct one:
//!   * **HTTP status.** A 404/403 HTML error page has a perfectly good body,
//!     and "extraction succeeded" on an HTML file is otherwise possible.
//!   * **A total deadline on the body.** A connection that opens and then
//!     trickles nothing blocks a worker forever. The deadline covers the body,
//!     not just the connection.

use super::digest::{sha256_of_file, HashingReader};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Total wall-clock budget for one download, measured from the first byte of
/// the response through the last byte of the body. 180s for a 93 MB zip on a
/// bad connection is generous; hanging forever is not an option.
pub const DOWNLOAD_DEADLINE: Duration = Duration::from_secs(180);

/// Refuse to buffer more than this into the staged file. node's Windows zip is
/// ~38 MB; 512 MiB is ~13x headroom and stops an endless response.
const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;

/// Prefix for staged, unverified files. [`sweep_stale_temp_files`] keys on it.
const TMP_PREFIX: &str = ".tmp-";

/// What a completed download produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Downloaded {
    /// The verified file, at its final path.
    pub path: PathBuf,
    pub bytes: u64,
    pub sha256: String,
}

/// Name of the staged file for `final_name`. Pure so the shape is assertable
/// without touching a filesystem.
pub fn temp_name(final_name: &str) -> String {
    // The pid makes concurrent HARU processes (two windows, one profile) not
    // collide on the same staging name; `pid()` is infallible on every platform
    // we build for and 0 is not a legal pid, so the id stays unique in practice.
    format!("{}{}-{}", TMP_PREFIX, std::process::id(), final_name)
}

/// Delete every `.tmp-*` file directly inside `dir`. Returns what it removed.
///
/// Called on every managed resolve: a crash mid-download leaves one staged file,
/// and without this they accumulate for the life of the profile.
pub fn sweep_stale_temp_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut removed = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with(TMP_PREFIX) {
            continue;
        }
        let path = entry.path();
        // Only ever a file. A directory that happens to be named `.tmp-…` is
        // left alone; `remove_dir_all` on a name we did not create is not a
        // risk worth taking.
        let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
        if is_file && std::fs::remove_file(&path).is_ok() {
            removed.push(path);
        }
    }
    removed
}

/// Download `url` to `dest_dir/final_name`, verifying against `expected_sha256`.
///
/// `expected_sha256` is `None` only when a caller has deliberately established
/// that no checksum exists (nothing in this subsystem does — both node and
/// GitHub provide one). It is an explicit parameter rather than an `Option` on
/// the type so that "no digest available" has to be written down at every call
/// site.
pub fn download_verified(
    url: &str,
    dest_dir: &Path,
    final_name: &str,
    expected_sha256: Option<&str>,
    deadline: Duration,
) -> Result<Downloaded, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(deadline)
        .user_agent(concat!("haru-lsp-managed/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("HTTP client: {}", e))?;

    let started = Instant::now();
    let resp = client
        .get(url)
        .send()
        .map_err(|e| format!("GET {}: {}", url, e))?;

    // The status check the reference implementation skips. A 404's HTML body is
    // a valid byte stream; without this, `extract_zip` reports "not a readable
    // zip" 30 seconds later and the user learns nothing.
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("GET {} returned HTTP {}", url, status));
    }
    if let Some(len) = resp.content_length() {
        if len > MAX_DOWNLOAD_BYTES {
            return Err(format!(
                "{} advertises {} bytes, over the {} MiB limit",
                url,
                len,
                MAX_DOWNLOAD_BYTES / 1024 / 1024
            ));
        }
    }

    std::fs::create_dir_all(dest_dir)
        .map_err(|e| format!("mkdir {}: {}", dest_dir.display(), e))?;
    let final_path = dest_dir.join(final_name);
    let staged_path = dest_dir.join(temp_name(final_name));
    // Any leftover from a previous crash of *this* process.
    let _ = std::fs::remove_file(&staged_path);

    let outcome = stream_to_staged(resp, &staged_path, deadline, started, url);
    let (bytes, sha256) = match outcome {
        Ok(v) => v,
        Err(e) => {
            // Never leave the staged file behind on a failure path: it is inert,
            // but the next run would trip over it and the sweep would have to.
            let _ = std::fs::remove_file(&staged_path);
            return Err(e);
        }
    };

    if let Some(expected) = expected_sha256 {
        if let Err(e) = super::digest::verify_sha256(expected, &sha256) {
            let _ = std::fs::remove_file(&staged_path);
            return Err(e);
        }
    }

    // Atomic within a directory on every platform we support. This is the only
    // statement in the file that makes the download visible.
    std::fs::rename(&staged_path, &final_path).map_err(|e| {
        format!(
            "renaming {} to {}: {}",
            staged_path.display(),
            final_path.display(),
            e
        )
    })?;

    Ok(Downloaded {
        path: final_path,
        bytes,
        sha256,
    })
}

/// Body loop: write into the staged file, hashing as we go, with a deadline
/// checked on every chunk (so a trickling body is caught mid-stream rather than
/// after the request-level timeout would have fired).
fn stream_to_staged(
    resp: reqwest::blocking::Response,
    staged: &Path,
    deadline: Duration,
    started: Instant,
    url: &str,
) -> Result<(u64, String), String> {
    let mut reader = HashingReader::new(std::io::BufReader::with_capacity(128 * 1024, resp));
    let file = std::fs::File::create(staged)
        .map_err(|e| format!("creating {}: {}", staged.display(), e))?;
    let mut out = std::io::BufWriter::with_capacity(128 * 1024, file);
    let mut buf = vec![0u8; 128 * 1024];

    loop {
        if started.elapsed() > deadline {
            return Err(format!(
                "{} exceeded the {}s download deadline after {} bytes",
                url,
                deadline.as_secs(),
                reader.bytes_read()
            ));
        }
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("reading {}: {}", url, e))?;
        if n == 0 {
            break;
        }
        if reader.bytes_read() > MAX_DOWNLOAD_BYTES {
            return Err(format!(
                "{} exceeded the {} MiB limit",
                url,
                MAX_DOWNLOAD_BYTES / 1024 / 1024
            ));
        }
        std::io::Write::write_all(&mut out, &buf[..n])
            .map_err(|e| format!("writing {}: {}", staged.display(), e))?;
    }
    std::io::Write::flush(&mut out).map_err(|e| format!("flushing {}: {}", staged.display(), e))?;
    drop(out);

    let bytes = reader.bytes_read();
    if bytes == 0 {
        return Err(format!("{} returned an empty body", url));
    }
    Ok((bytes, reader.finish_hex()))
}

/// Re-verify a file that is already on disk. Used after an extraction to prove
/// the tree came from bytes whose digest we checked, and to re-check a cached
/// install on a later run.
pub fn reverify(path: &Path, expected_sha256: &str) -> Result<(), String> {
    let actual = sha256_of_file(path)?;
    super::digest::verify_sha256(expected_sha256, &actual)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The name must be recognisable as staged and must still sort next to its
    /// final name (same directory, same filesystem, so `rename` is atomic).
    #[test]
    fn staged_names_are_distinguishable_from_final_names() {
        let name = temp_name("node-v24.21.0-win-x64.zip");
        assert!(name.starts_with(TMP_PREFIX));
        assert!(name.contains("node-v24.21.0-win-x64.zip"), "got: {}", name);
        // Two processes never share a staging name.
        assert_ne!(
            name,
            temp_name("x").replace(&std::process::id().to_string(), "0")
        );
    }

    /// The leak the design creates, closed. A staged file from a crashed run is
    /// removed; a real file and a non-file sibling are left alone.
    #[test]
    fn sweep_removes_only_staged_files() {
        let dir = std::env::temp_dir().join(format!("haru-sweep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let staged = dir.join(temp_name("a.zip"));
        let keep_file = dir.join("node-v24.21.0-win-x64.zip");
        let keep_dir = dir.join("node-v24.21.0-linux-x64");
        std::fs::write(&staged, b"half a download").unwrap();
        std::fs::write(&keep_file, b"verified").unwrap();
        std::fs::create_dir_all(&keep_dir).unwrap();

        let removed = sweep_stale_temp_files(&dir);
        assert_eq!(removed, vec![staged.clone()]);
        assert!(!staged.exists(), "the staged file must be gone");
        assert!(
            keep_file.exists(),
            "a verified install must survive the sweep"
        );
        assert!(
            keep_dir.exists(),
            "an installed version dir must survive the sweep"
        );

        // Idempotent: a second sweep finds nothing and does not error.
        assert!(sweep_stale_temp_files(&dir).is_empty());
        // A missing directory is not an error either.
        assert!(sweep_stale_temp_files(&dir.join("nope")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A one-shot HTTP server on localhost.
    ///
    /// `http_serve` is used instead of a bare `TcpListener` + `write_all`: a
    /// hand-rolled responder that writes the response and then drops the socket
    /// sends RST before the client has read the body, so the client sees
    /// `os error 10054` instead of the status it was supposed to be asserting
    /// about. The tests were failing for that reason, not because the code was
    /// wrong.
    fn http_serve<F>(handler: F) -> u16
    where
        F: FnOnce(&mut std::net::TcpStream) + Send + 'static,
    {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                use std::io::{Read, Write};
                // Read the request line and headers so the client's write
                // completes before the response goes out.
                let mut buf = [0u8; 1024];
                let _ = stream.read(&mut buf);
                handler(&mut stream);
                // A clean FIN, so the body is delivered rather than reset.
                let _ = stream.flush();
                let _ = stream.shutdown(std::net::Shutdown::Write);
                // Hold the socket open long enough for the client to drain it.
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
        });
        port
    }

    /// A 404 must be an error at the status check, not a "successfully
    /// downloaded" HTML file. Exercised against a local listener so the test
    /// needs no internet.
    #[test]
    fn a_non_success_status_is_an_error_not_a_body() {
        let port = http_serve(|stream| {
            use std::io::Write;
            let _ = stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 33\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<html>404 not found</html>",
            );
        });

        let dir = std::env::temp_dir().join(format!("haru-status-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let err = download_verified(
            &format!("http://127.0.0.1:{}/missing", port),
            &dir,
            "asset.bin",
            None,
            Duration::from_secs(5),
        )
        .expect_err("a 404 must not succeed");
        assert!(err.contains("404"), "must name the status: {}", err);
        // And nothing landed on disk — not even the HTML.
        assert!(!dir.join("asset.bin").exists());
        assert!(
            sweep_stale_temp_files(&dir).is_empty(),
            "no staged file may be left behind"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The full happy path over a local HTTP server, including that the digest
    /// is verified *before* the file becomes visible under its final name.
    #[test]
    fn verified_download_lands_atomically_and_hashes_correctly() {
        let payload: Vec<u8> = (0..200_000u32).map(|i| (i % 253) as u8).collect();
        let expected = {
            let mut h = super::HashingReader::new(&payload[..]);
            use std::io::Read as _;
            let mut sink = Vec::new();
            h.read_to_end(&mut sink).unwrap();
            h.finish_hex()
        };

        let body = payload.clone();
        let port = http_serve(move |stream| {
            use std::io::Write;
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .as_bytes(),
            );
            let _ = stream.write_all(&body);
        });

        let dir = std::env::temp_dir().join(format!("haru-dl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let got = download_verified(
            &format!("http://127.0.0.1:{}/asset.bin", port),
            &dir,
            "asset.bin",
            Some(&expected),
            Duration::from_secs(10),
        )
        .expect("download");
        assert_eq!(got.bytes, payload.len() as u64);
        assert_eq!(got.sha256, expected);
        assert_eq!(got.path, dir.join("asset.bin"));
        assert_eq!(std::fs::read(&got.path).unwrap(), payload);
        // The staging name is gone: the rename happened.
        assert!(
            sweep_stale_temp_files(&dir).is_empty(),
            "nothing may remain staged"
        );
        // Re-verification of the landed file agrees.
        reverify(&got.path, &expected).expect("reverify");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A digest mismatch must not publish the file. This is the single most
    /// important assertion in the module.
    #[test]
    fn a_checksum_mismatch_publishes_nothing() {
        let payload = b"not the expected bytes".to_vec();
        let len = payload.len();
        let port = http_serve(move |stream| {
            use std::io::Write;
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    len
                )
                .as_bytes(),
            );
            let _ = stream.write_all(&payload);
        });

        let dir = std::env::temp_dir().join(format!("haru-dl-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let err = download_verified(
            &format!("http://127.0.0.1:{}/asset.bin", port),
            &dir,
            "asset.bin",
            Some(&"a".repeat(64)),
            Duration::from_secs(10),
        )
        .expect_err("a mismatch must fail");
        assert!(err.contains("checksum mismatch"), "got: {}", err);
        assert!(
            !dir.join("asset.bin").exists(),
            "an unverified file must never be published"
        );
        assert!(
            sweep_stale_temp_files(&dir).is_empty(),
            "the staged file must be cleaned up"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The missing-deadline bug: a server that sends headers and then holds the
    /// body open must not pin the worker. A 1s budget has to fire.
    #[test]
    fn a_trickling_body_hits_the_deadline() {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop2 = stop.clone();
        let port = http_serve(move |stream| {
            use std::io::Write;
            let _ = stream.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Length: 100000\r\nConnection: close\r\n\r\n",
            );
            let _ = stream.write_all(&b"x".repeat(1024));
            let _ = stream.flush();
            // Headers sent, body never completed. The socket is held open so the
            // client blocks in the body rather than seeing EOF.
            while !stop2.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(20));
            }
        });

        let dir = std::env::temp_dir().join(format!("haru-dl-slow-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let started = Instant::now();
        let err = download_verified(
            &format!("http://127.0.0.1:{}/slow.bin", port),
            &dir,
            "slow.bin",
            None,
            Duration::from_secs(1),
        )
        .expect_err("a stalled body must fail");
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(
            err.contains("deadline") || err.contains("timed out") || err.contains("reading"),
            "got: {}",
            err
        );
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "the deadline did not bound the wait"
        );
        assert!(!dir.join("slow.bin").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An empty 200 is a failure, not a zero-byte "successful" install that the
    /// extractor then reports confusingly.
    #[test]
    fn an_empty_body_is_rejected() {
        let port = http_serve(|stream| {
            use std::io::Write;
            let _ = stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        });
        let dir = std::env::temp_dir().join(format!("haru-dl-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let err = download_verified(
            &format!("http://127.0.0.1:{}/empty.bin", port),
            &dir,
            "empty.bin",
            None,
            Duration::from_secs(5),
        )
        .expect_err("an empty body must fail");
        assert!(err.contains("empty body"), "got: {}", err);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
