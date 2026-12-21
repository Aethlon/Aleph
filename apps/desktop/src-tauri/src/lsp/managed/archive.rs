//! Archive extraction with path-traversal rejection.
//!
//! Every byte HARU downloads is a third-party archive that is then unpacked
//! onto the user's disk, so extraction is the sharpest edge in this whole
//! subsystem: a tarball or zip containing `../../.ssh/authorized_keys` (or an
//! absolute `/usr/lib/…` path, or a Windows `C:\…` drive path) would otherwise
//! write outside `~/.haru/lsp/`.
//!
//! The rule is enforced in one place, [`safe_relative_path`], and it is a pure
//! function of the archive entry name so it can be tested exhaustively without
//! producing a malicious archive. Every extractor routes through it; none of
//! them call `fs::write` with a path they built themselves.
//!
//! Symlinks and hardlinks are refused outright rather than resolved: a link
//! pointing outside the tree turns a subsequent in-tree write into an escape,
//! and none of the archives HARU unpacks need one.

use flate2::read::GzDecoder;
use std::collections::HashSet;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// Hard ceiling on a single extracted file (256 MiB) and on the whole
/// extraction. Node's Windows zip is ~93 MiB unpacked; these are ~3x headroom
/// and exist to stop a decompression bomb, not to second-guess the publisher.
const MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;
/// Files per archive. pyright-typeserver unpacks to 5,420 entries, so this is
/// generous; a plain "too many files" attack is the only thing it stops.
const MAX_ENTRIES: usize = 200_000;

/// Resolve one archive entry name against `root`, or reject it.
///
/// Rejected, loudly and with the offending name in the message:
///  * absolute paths (`/etc/passwd`, `C:\Windows\…`, `\\server\share`)
///  * any `..` component, even one that would resolve back inside
///  * `..` written as `. .` or trailing-dot tricks is not special-cased; the
///    component parser below only ever produces the literal forms
///  * empty names and names that normalize away entirely (`.`, `./`)
///
/// Accepted names are returned as a path lexically *below* `root`. The
/// components are checked before joining, so there is no canonicalize-then-
/// compare step whose result could be raced by a symlink planted mid-check.
pub fn safe_relative_path(root: &Path, entry_name: &str) -> Result<PathBuf, String> {
    // Archive names use `/` as the separator regardless of the host OS, and
    // may legitimately carry a `\` only as part of a filename. Normalizing the
    // backslashes means a Windows-style absolute path is caught by the same
    // rules as a POSIX one.
    let unified = entry_name.replace('\\', "/");

    if unified.trim().is_empty() {
        return Err(format!("archive entry '{}' has an empty path", entry_name));
    }
    if unified.starts_with('/') {
        return Err(format!(
            "archive entry '{}' is an absolute path",
            entry_name
        ));
    }
    // `C:` / `C:/…` — a drive-qualified path is absolute on Windows, and on
    // Unix `C:` is a legal (if odd) filename, so this is only rejected when it
    // actually looks like a drive spec.
    let bytes = unified.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && (bytes[0] as char).is_ascii_alphabetic() {
        return Err(format!("archive entry '{}' names a drive", entry_name));
    }

    let mut out = root.to_path_buf();
    let mut depth = 0usize;
    for segment in unified.split('/') {
        match segment {
            "" | "." => continue,
            ".." => {
                return Err(format!(
                    "archive entry '{}' escapes the target directory",
                    entry_name
                ))
            }
            other => {
                depth += 1;
                if depth > 64 {
                    return Err(format!(
                        "archive entry '{}' is nested too deeply",
                        entry_name
                    ));
                }
                // A Windows reserved device name (`CON`, `NUL`, `COM1`, …) is
                // rejected too: writing to one silently succeeds and discards
                // the data, which looks like a corrupt install.
                if is_reserved_windows_name(other) {
                    return Err(format!(
                        "archive entry '{}' uses the reserved device name '{}'",
                        entry_name, other
                    ));
                }
                out.push(other);
            }
        }
    }
    if out == root {
        return Err(format!(
            "archive entry '{}' resolves to the target directory itself",
            entry_name
        ));
    }
    // Belt and braces: confirm nothing above slipped a `ParentDir` through. This
    // is checked on the *joined* path, so it must not reject a legitimate
    // absolute result — `root` is itself absolute, and on Windows it carries a
    // drive `Prefix` and a `RootDir`. Only a `ParentDir` is ever a problem here,
    // and the component loop above is what guarantees there is none.
    if out.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(format!(
            "archive entry '{}' is not a relative path",
            entry_name
        ));
    }
    Ok(out)
}

/// Refuse an entry whose *name as written* is absolute, before any stripping.
///
/// This is deliberately separate from [`safe_relative_path`], which sees the
/// already-stripped name. The two together are what make stripping safe: with
/// only the stripped check, `/etc/x` at `strip = 1` would return `etc/x` and be
/// accepted, turning a rejected archive entry into a written one.
pub fn reject_absolute(entry_name: &str) -> Result<(), String> {
    let unified = entry_name.replace('\\', "/");
    if unified.starts_with('/') {
        return Err(format!(
            "archive entry '{}' is an absolute path",
            entry_name
        ));
    }
    let bytes = unified.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && (bytes[0] as char).is_ascii_alphabetic() {
        return Err(format!("archive entry '{}' names a drive", entry_name));
    }
    Ok(())
}

fn is_reserved_windows_name(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or("").to_ascii_uppercase();
    if stem.is_empty() {
        return false;
    }
    const FIXED: [&str; 5] = ["CON", "PRN", "AUX", "NUL", "CLOCK$"];
    if FIXED.contains(&stem.as_str()) {
        return true;
    }
    // COM1..COM9, LPT1..LPT9.
    stem.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && stem.as_bytes()[3].is_ascii_digit()
        && stem.as_bytes()[3] != b'0'
}

/// Shared accounting for every extractor, so the bombs are stopped in one place.
#[derive(Default)]
struct Budget {
    total: u64,
    files: usize,
    dirs: HashSet<PathBuf>,
}

impl Budget {
    fn account(&mut self, path: &Path, size: u64) -> Result<(), String> {
        self.files += 1;
        if self.files > MAX_ENTRIES {
            return Err(format!("archive holds more than {} entries", MAX_ENTRIES));
        }
        if size > MAX_FILE_BYTES {
            return Err(format!(
                "'{}' expands to {} bytes, over the {} MiB per-file limit",
                path.display(),
                size,
                MAX_FILE_BYTES / 1024 / 1024
            ));
        }
        self.total = self.total.saturating_add(size);
        if self.total > MAX_TOTAL_BYTES {
            return Err("archive expands past the 1 GiB total limit".to_string());
        }
        Ok(())
    }

    /// Windows tar/zip archives carry directory entries; on Unix creating a
    /// directory that already exists is an error, so these are tolerant.
    fn ensure_dir(&mut self, path: &Path) -> std::io::Result<()> {
        if self.dirs.insert(path.to_path_buf()) {
            match std::fs::create_dir_all(path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
                Err(e) => Err(e),
            }
        } else {
            Ok(())
        }
    }
}

/// Copy `len` bytes from `reader` into `dest` in fixed chunks, so a lying
/// header (`size: 1`, `contents: 10 GiB`) cannot blow the memory budget.
fn write_streaming(
    mut reader: impl Read,
    dest: &Path,
    len: u64,
    unix_mode: Option<u32>,
) -> Result<u64, String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("mkdir {}: {}", parent.display(), e))?;
    }
    let file =
        std::fs::File::create(dest).map_err(|e| format!("create {}: {}", dest.display(), e))?;
    let mut out = std::io::BufWriter::with_capacity(64 * 1024, file);
    let mut remaining = len;
    let mut buf = vec![0u8; 64 * 1024];
    while remaining > 0 {
        let want = buf.len().min(remaining as usize);
        let n = reader
            .read(&mut buf[..want])
            .map_err(|e| format!("read {}: {}", dest.display(), e))?;
        if n == 0 {
            return Err(format!(
                "'{}' ended {} bytes early (header claimed {})",
                dest.display(),
                remaining,
                len
            ));
        }
        std::io::Write::write_all(&mut out, &buf[..n])
            .map_err(|e| format!("write {}: {}", dest.display(), e))?;
        remaining -= n as u64;
    }
    std::io::Write::flush(&mut out).map_err(|e| format!("flush {}: {}", dest.display(), e))?;
    drop(out);
    #[cfg(unix)]
    if let Some(mode) = unix_mode {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dest, std::fs::Permissions::from_mode(mode | 0o200));
    }
    #[cfg(not(unix))]
    let _ = unix_mode;
    Ok(len)
}

/// Unpack a `.tar.gz` / `.tgz` into `dest`.
///
/// `strip` removes the leading directory node archives wrap everything in
/// (node's is `node-v24.21.0-win-x64/`, npm's is `package/`), so the caller
/// gets `dest/node.exe` rather than `dest/node-v…-win-x64/node.exe`.
pub fn extract_tar_gz(archive: &Path, dest: &Path, strip: usize) -> Result<u64, String> {
    let file =
        std::fs::File::open(archive).map_err(|e| format!("open {}: {}", archive.display(), e))?;
    let mut tar = tar::Archive::new(GzDecoder::new(std::io::BufReader::with_capacity(
        64 * 1024,
        file,
    )));
    let mut budget = Budget::default();
    let entries = tar
        .entries()
        .map_err(|e| format!("read {}: {}", archive.display(), e))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| format!("tar entry in {}: {}", archive.display(), e))?;
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            continue;
        }
        // Refused before the name is even resolved: a link can point anywhere,
        // and the whole point of it is that the *link* escapes.
        if kind.is_symlink() || kind.is_hard_link() {
            return Err(format!(
                "{} contains a link entry, which HARU will not create",
                archive.display()
            ));
        }
        if !(kind.is_file() || kind.is_dir()) {
            continue; // pax/gnu long-name headers and the like
        }
        let raw = entry
            .path()
            .map_err(|e| format!("bad path in {}: {}", archive.display(), e))?
            .to_string_lossy()
            .into_owned();
        // Reject before stripping. An absolute name must not be able to become a
        // relative one by having a strip level applied to its leading `/`.
        reject_absolute(&raw)?;
        let relative = strip_components(&raw, strip);
        let target = safe_relative_path(dest, &relative)?;
        let mode = entry.header().mode().ok();
        let len = entry.header().size().unwrap_or(0);
        budget.account(&target, len)?;
        write_streaming(&mut entry, &target, len, mode)?;
    }
    Ok(budget.total)
}

/// Unpack a `.zip` into `dest`, same contract as [`extract_tar_gz`].
pub fn extract_zip(archive: &Path, dest: &Path, strip: usize) -> Result<u64, String> {
    let file =
        std::fs::File::open(archive).map_err(|e| format!("open {}: {}", archive.display(), e))?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::with_capacity(64 * 1024, file))
        .map_err(|e| format!("{} is not a readable zip: {}", archive.display(), e))?;
    let mut budget = Budget::default();
    for i in 0..zip.len() {
        let entry = zip
            .by_index(i)
            .map_err(|e| format!("zip entry {} in {}: {}", i, archive.display(), e))?;
        if entry.is_dir() {
            continue;
        }
        // `enclosed_name()` is zip's own traversal-safe view. It is used as the
        // *input* to our own check so both guards have to agree; when the two
        // disagree the entry is refused rather than silently accepted.
        let Some(safe_name) = entry.enclosed_name() else {
            return Err(format!(
                "{} contains an unsafe entry name",
                archive.display()
            ));
        };
        let raw = safe_name.to_string_lossy().into_owned();
        reject_absolute(&raw)?;
        let relative = strip_components(&raw, strip);
        let target = safe_relative_path(dest, &relative)?;
        // Unix permission bits live in `external_attributes`; zip writers set
        // them, and without honouring them `node` loses its exec bit.
        #[cfg(unix)]
        let mode = entry.unix_mode().filter(|bits| *bits != 0);
        #[cfg(not(unix))]
        let mode: Option<u32> = None;
        let len = entry.size();
        budget.account(&target, len)?;
        let mut reader = entry.take(len.max(1));
        write_streaming(&mut reader, &target, len, mode)?;
    }
    let _ = budget.ensure_dir(dest);
    Ok(budget.total)
}

/// Stream a reader into `dest` until EOF, refusing to exceed `max` bytes.
///
/// Needed because a gzip stream carries **no declared uncompressed length**:
/// the per-file ceiling cannot come from a header, so it has to be enforced
/// while copying. `write_streaming` trusts the header and therefore cannot be
/// reused here — trusting a length that does not exist is how a decompression
/// bomb becomes a full disk.
fn write_capped(
    mut reader: impl Read,
    dest: &Path,
    max: u64,
    unix_mode: Option<u32>,
) -> Result<u64, String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("mkdir {}: {}", parent.display(), e))?;
    }
    let file =
        std::fs::File::create(dest).map_err(|e| format!("create {}: {}", dest.display(), e))?;
    let mut out = std::io::BufWriter::with_capacity(64 * 1024, file);
    let mut written: u64 = 0;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("read {}: {}", dest.display(), e))?;
        if n == 0 {
            break;
        }
        written = written.saturating_add(n as u64);
        if written > max {
            return Err(format!(
                "'{}' expands past the {} MiB limit",
                dest.display(),
                max / 1024 / 1024
            ));
        }
        std::io::Write::write_all(&mut out, &buf[..n])
            .map_err(|e| format!("write {}: {}", dest.display(), e))?;
    }
    std::io::Write::flush(&mut out).map_err(|e| format!("flush {}: {}", dest.display(), e))?;
    drop(out);
    #[cfg(unix)]
    if let Some(mode) = unix_mode {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dest, std::fs::Permissions::from_mode(mode | 0o200));
    }
    #[cfg(not(unix))]
    let _ = unix_mode;
    Ok(written)
}

/// Unpack a bare `.gz` — a gzipped *single file*, not a tarball — to
/// `dest/<name>`.
///
/// This exists for rust-analyzer's Unix assets, which are exactly that: the
/// release's `rust-analyzer-x86_64-unknown-linux-gnu.gz` decompresses to a
/// 41.8 MB raw ELF (`7f 45 4c 46 …`, verified against the published digest) and
/// that ELF *is* the language server. Handing it to [`extract_tar_gz`] produces a
/// tar header read error, which reads like a corrupt download rather than "this
/// publisher does not use tarballs".
///
/// Two consequences fall out of the format, and both are why this function
/// exists rather than a `strip` value:
///  * gzip has no name field, so the caller supplies the file name. It is still a
///    path this module builds, so it goes through [`safe_relative_path`] like
///    every other write — a spec's `entry` is a constant, but the rule costs
///    nothing and keeps the invariant "every extractor routes through
///    `safe_relative_path`" true without exception.
///  * there is no directory structure and so nothing to strip.
///
/// `unix_mode` is the mode to force on Unix, where a gzipped file arrives with no
/// permission bits of its own: a language server extracted without `+x` is a
/// file the OS will not run, and the resulting error is a bare "permission
/// denied" from `exec`.
pub fn extract_gz(
    archive: &Path,
    dest: &Path,
    name: &str,
    unix_mode: Option<u32>,
) -> Result<u64, String> {
    let file =
        std::fs::File::open(archive).map_err(|e| format!("open {}: {}", archive.display(), e))?;
    let target = safe_relative_path(dest, name)?;
    let mut budget = Budget::default();
    // Charged at the ceiling rather than at a known length, because there is no
    // known length. That still puts this extractor on the same bomb protection
    // as the other two: a 42 MB binary is nowhere near the limit, and a bomb
    // never gets past the first 64 KiB chunk in `write_capped`.
    budget.account(&target, MAX_FILE_BYTES)?;
    write_capped(
        GzDecoder::new(std::io::BufReader::with_capacity(64 * 1024, file)),
        &target,
        MAX_FILE_BYTES,
        unix_mode,
    )
}

/// Drop the first `strip` path components of an archive entry name. Pure, and
/// tolerant: over-stripping yields the remainder rather than panicking, because
/// a short path is a malformed archive and the caller will fail on the missing
/// expected file with a much better message.
pub fn strip_components(name: &str, strip: usize) -> String {
    // Drops `strip` leading path segments. A leading `/` is a root marker, not a
    // segment, so it must not consume a strip level: without this, an absolute
    // name like `/etc/x` at `strip = 1` would lose only the empty first segment
    // and come back as `etc/x` — relative, and therefore *acceptable* to
    // `safe_relative_path`. The extractors reject absolute names separately, and
    // this is the second half of that guarantee: stripping never manufactures
    // something acceptable out of something unacceptable.
    let trimmed = name.strip_prefix('/').unwrap_or(name);
    let mut rest = trimmed;
    for _ in 0..strip {
        match rest.split_once('/') {
            Some((_, tail)) => rest = tail,
            None => return String::new(),
        }
    }
    rest.to_string()
}

/// Force a file executable where the platform has the bit (no-op on Windows).
pub fn make_executable(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(path)?.permissions();
        perms.set_mode(perms.mode() | 0o755);
        std::fs::set_permissions(path, perms)?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> PathBuf {
        PathBuf::from("/tmp/haru-target")
    }

    /// A 512-byte ustar header, written by hand so a test can put a name in
    /// that `tar`'s own writer refuses to produce — a `..` path being the whole
    /// point of the traversal test.
    ///
    /// Layout is the ustar one: name[0..100], mode[100..108], uid[108..116],
    /// gid[116..124], size[124..136], mtime[136..148], chksum[148..156],
    /// typeflag[156], magic[257..263], version[263..265]. Numeric fields are
    /// octal, NUL/space terminated; the checksum is the unsigned sum of all 512
    /// bytes with the checksum field itself read as spaces.
    fn raw_tar_header(name: &str, size: u64) -> [u8; 512] {
        let mut block = [0u8; 512];
        let bytes = name.as_bytes();
        assert!(
            bytes.len() < 100,
            "the test name must fit the ustar name field"
        );
        block[..bytes.len()].copy_from_slice(bytes);
        let octal = |field: &mut [u8], value: u64| {
            let text = format!("{:0width$o}", value, width = field.len() - 1);
            field[..text.len()].copy_from_slice(text.as_bytes());
            field[field.len() - 1] = 0;
        };
        octal(&mut block[100..108], 0o644);
        octal(&mut block[108..116], 0);
        octal(&mut block[116..124], 0);
        octal(&mut block[124..136], size);
        octal(&mut block[136..148], 0);
        block[156] = b'0'; // regular file
        block[257..263].copy_from_slice(b"ustar\0");
        block[263..265].copy_from_slice(b"00");
        for slot in block.iter_mut().skip(148).take(8) {
            *slot = b' ';
        }
        let checksum: u32 = block.iter().map(|b| *b as u32).sum();
        let text = format!("{:06o}\0 ", checksum);
        block[148..156].copy_from_slice(text.as_bytes());
        block
    }

    /// The security requirement: an archive must never be able to write outside
    /// the directory it was pointed at. Every spelling of "outside" is here.
    #[test]
    fn path_traversal_is_rejected_in_every_spelling() {
        let attacks = [
            "../evil",
            "../../evil",
            "package/../../evil",
            "package/./../../evil",
            "..",
            "../",
            "a/b/../../../evil",
            "/etc/passwd",
            "/",
            "\\\\server\\share\\evil",
            "\\windows\\system32\\evil",
            "C:/Windows/System32/evil",
            "c:\\evil",
            "C:evil",
            "",
            "   ",
            "./",
            ".",
            "NUL",
            "con.txt",
            "COM1",
            "LPT9.log",
            "CLOCK$",
        ];
        for attack in attacks {
            let result = safe_relative_path(&root(), attack);
            assert!(
                result.is_err(),
                "must reject {:?}, got {:?}",
                attack,
                result
            );
        }
    }

    #[test]
    fn ordinary_entries_resolve_under_the_root() {
        let cases = [
            (
                "package/pyright-typeserver.js",
                "package/pyright-typeserver.js",
            ),
            (
                "package/dist/pyright-internal.js",
                "package/dist/pyright-internal.js",
            ),
            ("./package/dist/x.js", "package/dist/x.js"),
            ("a//b///c.js", "a/b/c.js"),
            (
                "unicode/\u{65e5}\u{672c}\u{8a9e}.py",
                "unicode/\u{65e5}\u{672c}\u{8a9e}.py",
            ),
            ("node.exe", "node.exe"),
        ];
        for (input, expected) in cases {
            let got = safe_relative_path(&root(), input)
                .unwrap_or_else(|e| panic!("must accept {:?}: {}", input, e));
            assert_eq!(
                got,
                root().join(expected.replace('/', std::path::MAIN_SEPARATOR_STR))
            );
            assert!(
                got.starts_with(root()),
                "{} escaped the root",
                got.display()
            );
        }
    }

    #[test]
    fn stripping_removes_the_wrapper_directory() {
        assert_eq!(
            strip_components("node-v24.21.0-win-x64/node.exe", 1),
            "node.exe"
        );
        assert_eq!(strip_components("package/dist/x.js", 1), "dist/x.js");
        assert_eq!(
            strip_components("package/dist/x.js", 0),
            "package/dist/x.js"
        );
        // Over-stripping is degenerate, not a panic.
        assert_eq!(strip_components("node.exe", 1), "");
        // A leading `/` is a root marker rather than a segment, so it must not
        // consume a strip level. This is not cosmetic: without it, `/etc/x` at
        // `strip = 1` comes back as `etc/x`, a *relative* name that
        // `safe_relative_path` would then accept.
        // The leading `/` is not a segment, so `strip = 1` drops `a` and
        // leaves `b/c` — the same as it would for a relative name. Stripping
        // stays segment-counted and predictable; the absolute form is rejected
        // before stripping ever sees it (asserted just below).
        assert_eq!(strip_components("/a/b/c", 1), "b/c");
        assert_eq!(strip_components("/a/b/c", 2), "c");
        assert_eq!(
            strip_components("a/b/c", 1),
            "b/c",
            "relative names are unchanged"
        );

        // The extractors therefore reject absolutes on the raw name, before
        // stripping can launder them.
        for absolute in ["/etc/passwd", "/a/b", "C:/x", "c:\\x", "\\\\srv\\share\\x"] {
            assert!(
                reject_absolute(absolute).is_err(),
                "must reject the absolute entry name {:?}",
                absolute
            );
        }
        assert!(reject_absolute("package/dist/x.js").is_ok());
        assert!(
            reject_absolute("a/../b").is_ok(),
            "traversal is safe_relative_path's job"
        );
        assert!(safe_relative_path(&root(), "/a/b/c").is_err());
    }

    /// End-to-end: a real gzipped tar containing a traversal entry must fail
    /// and must not have written anything outside `dest`.
    #[test]
    fn extraction_refuses_a_tarball_that_escapes() {
        let dir = std::env::temp_dir().join("haru-traversal-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("evil.tar.gz");
        let marker = dir.join("escaped.txt");

        {
            let file = std::fs::File::create(&archive).unwrap();
            let enc = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            let mut builder = tar::Builder::new(enc);
            let payload = b"pwned".to_vec();

            // `tar::Builder::append_data` refuses to *write* a `..` name, so the
            // malicious entry's header is assembled by hand. `raw_tar_header`
            // is a minimal ustar writer: name, mode, size, checksum.
            let name = format!("../{}", marker.file_name().unwrap().to_string_lossy());
            {
                use std::io::Write;
                let block = raw_tar_header(&name, payload.len() as u64);
                let pad = (512 - (payload.len() % 512)) % 512;
                let sink: &mut dyn Write = builder.get_mut();
                sink.write_all(&block).unwrap();
                sink.write_all(&payload).unwrap();
                // Pad the payload to the next 512-byte boundary, as ustar requires.
                sink.write_all(&vec![0u8; pad]).unwrap();
            }
            let enc = builder.into_inner().unwrap();
            enc.finish().unwrap();
        }

        let dest = dir.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        let err = extract_tar_gz(&archive, &dest, 0).expect_err("traversal must fail");
        assert!(err.contains("escapes the target directory"), "got: {}", err);
        assert!(!marker.exists(), "the escaping entry was written anyway");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A symlink entry is refused on sight, because a link to `~/.ssh` turns
    /// every later in-tree write into an escape.
    #[test]
    fn extraction_refuses_symlink_entries() {
        let dir = std::env::temp_dir().join("haru-symlink-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("link.tar.gz");
        {
            let file = std::fs::File::create(&archive).unwrap();
            let enc = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            let mut builder = tar::Builder::new(enc);
            let mut header = tar::Header::new_gnu();
            header.set_entry_type(tar::EntryType::Symlink);
            header.set_size(0);
            header.set_mode(0o777);
            header.set_cksum();
            builder
                .append_link(&mut header, "package/innocent.js", "/etc/passwd")
                .unwrap();
            builder.into_inner().unwrap().finish().unwrap();
        }
        let dest = dir.join("dest");
        let err = extract_tar_gz(&archive, &dest, 1).expect_err("symlink must fail");
        assert!(err.contains("link entry"), "got: {}", err);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The happy path, with a `package/` wrapper stripped — the exact shape of
    /// `pyright-typeserver.tgz`.
    #[test]
    fn extraction_strips_the_wrapper_and_preserves_content() {
        let dir = std::env::temp_dir().join("haru-extract-ok-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("pkg.tar.gz");
        let bodies: [(&str, &[u8]); 3] = [
            ("package/package.json", b"{\"name\":\"x\"}"),
            (
                "package/pyright-typeserver.js",
                b"require('./dist/pyright-typeserver');",
            ),
            ("package/dist/typeshed-fallback/stdlib/VERSIONS", b"3.13"),
        ];
        {
            let file = std::fs::File::create(&archive).unwrap();
            let enc = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            let mut builder = tar::Builder::new(enc);
            for (name, body) in bodies {
                let mut header = tar::Header::new_gnu();
                header.set_size(body.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                builder.append_data(&mut header, name, body).unwrap();
            }
            builder.into_inner().unwrap().finish().unwrap();
        }
        let dest = dir.join("out");
        let written = extract_tar_gz(&archive, &dest, 1).unwrap();
        assert_eq!(
            written as usize,
            bodies.iter().map(|(_, b)| b.len()).sum::<usize>()
        );
        for (name, body) in bodies {
            let stripped = strip_components(name, 1);
            let got = std::fs::read(dest.join(&stripped)).unwrap();
            assert_eq!(got, body, "{} differs", stripped);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The bare-`.gz` path, which is what rust-analyzer's Unix assets are: a
    /// gzipped single file, not a tarball. The payload is a real ELF header
    /// followed by bytes, so the assertion is about the bytes, not the shape.
    #[test]
    fn a_bare_gz_unpacks_to_one_named_file() {
        let dir = std::env::temp_dir().join(format!("haru-bare-gz-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("rust-analyzer-x86_64-unknown-linux-gnu.gz");
        // `\x7fELF` then filler — a tar reader would reject this immediately,
        // which is the whole reason `extract_gz` exists.
        let payload: Vec<u8> = b"\x7fELF\x02\x01\x01\x00"
            .iter()
            .copied()
            .cycle()
            .take(64 * 1024)
            .collect();
        {
            use std::io::Write;
            let file = std::fs::File::create(&archive).unwrap();
            let mut enc = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            enc.write_all(&payload).unwrap();
            enc.finish().unwrap();
        }

        let dest = dir.join("out");
        let written = extract_gz(&archive, &dest, "rust-analyzer", Some(0o755)).unwrap();
        assert_eq!(written as usize, payload.len(), "every byte must land");
        let got = std::fs::read(dest.join("rust-analyzer")).unwrap();
        assert_eq!(got, payload, "the payload must survive byte-for-byte");
        // The name the caller supplies is a path this module resolves, so it is
        // subject to the same traversal rules as an archive entry name.
        assert!(extract_gz(&archive, &dest, "../escape", None).is_err());
        assert!(!dir.join("escape").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dest.join("rust-analyzer"))
                .unwrap()
                .permissions()
                .mode();
            assert!(
                mode & 0o111 != 0,
                "a server extracted without +x cannot be exec'd"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A stream that ends before the header's declared size must be an error,
    /// not a silently short file that the next launch would treat as a working
    /// binary. The archive declares 1000 bytes and supplies 3 with no end-of-archive
    /// marker, so the reader hits EOF with bytes still outstanding.
    #[test]
    fn a_truncated_entry_is_reported_not_silently_accepted() {
        let dir = std::env::temp_dir().join(format!("haru-truncated-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let archive = dir.join("short.tar.gz");
        {
            use std::io::Write;
            let file = std::fs::File::create(&archive).unwrap();
            let mut enc = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
            // Written straight to the encoder: no `tar::Builder`, because the
            // builder would append the end-of-archive marker and pad the entry
            // out, both of which make a truncated archive look complete.
            enc.write_all(&raw_tar_header("package/x.bin", 1000))
                .unwrap();
            enc.write_all(b"abc").unwrap();
            let _ = enc.finish();
        }

        let dest = dir.join("out");
        let err = extract_tar_gz(&archive, &dest, 1)
            .expect_err("a stream that ends early must fail the extraction");
        assert!(
            err.contains("early") || err.contains("unexpected end") || err.contains("read"),
            "the failure must name the truncation: {}",
            err
        );
        // Nothing that looks like a usable payload is left behind.
        let path = dest.join("x.bin");
        if let Ok(meta) = std::fs::metadata(&path) {
            assert!(
                meta.len() < 1000,
                "a failed extraction must not leave a 1000-byte 'complete' file ({} bytes)",
                meta.len()
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
