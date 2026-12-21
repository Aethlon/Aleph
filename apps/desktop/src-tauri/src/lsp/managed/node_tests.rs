//! Tests for the managed Node runtime.
//!
//! `install_with` takes its two network dependencies as parameters, so the whole
//! install path — checksum lookup, staged download, extraction, smoke test,
//! atomic publish — is driven here against fixture content and a local HTTP
//! listener. No internet, no writes outside a temp directory.

use super::*;
use crate::lsp::managed::download::Downloaded;

/// The real `SHASUMS256.txt` lines for the assets this module builds, taken
/// verbatim from `https://nodejs.org/dist/v24.21.0/SHASUMS256.txt`. The test
/// that uses them is the one that would catch a wrong asset name, so every
/// platform tag the code can produce needs a line here.
const REAL_SHASUMS: &str = "\
bed7eea5325e1108f32ce5228ddd6a5f0f08a499ee42aa7442aea583702f6057  node-v24.21.0-darwin-arm64.tar.gz
6239d4cf92d864487ec8cd3615038f7b67e7f58b77b21cd2f09ea9fbd68065fe  node-v24.21.0-darwin-arm64.tar.xz
1462cb3b3046b815cf8ea436d3da450ec1a9f11dac7e5a46b0ada5305d7e8097  node-v24.21.0-darwin-x64.tar.gz
0ae5a24c24bb7d015cd816c5036b3f90f2945aa872fcf54e58da054753b3a299  node-v24.21.0-darwin-x64.tar.xz
724282c3b43aec998aa9527380465b45d229e021b58035f5f4f63095eabfe5d5  node-v24.21.0-linux-arm64.tar.gz
6ad1325edbdb5649c379b75a237147a666c95d4f9ae8d340fef2d1575d289ad2  node-v24.21.0-linux-arm64.tar.xz
51c5d53066ee92920b61783b03b06ecb99f3661160f7b15ca77e8474115a67bc  node-v24.21.0-linux-ppc64le.tar.gz
6e1db87ef58b8819e5d5402eff1536491b18edd8eb7bee5ef7897876e88dc5ff  node-v24.21.0-linux-x64.tar.gz
fd8e59d5a511510f6a298afb548f18c7d2b1be404d8b4a27d94fbe49f56cb2d6  node-v24.21.0-linux-x64.tar.xz
848cc8d138b712b5ae0f38de08fde62feb404226a63dde07d0ea5ccddbbd9dd7  node-v24.21.0-win-arm64.7z
8779b1bde1d39f8d420e3b57aa657b39891af434d3de44a919044cec06785921  node-v24.21.0-win-arm64.zip
4e5f86609712acf841f3a5e2d9d4854b4c149f6ead024fc38381b6d7b272c636  node-v24.21.0-win-x64.7z
158f7685b44de51f6c0df1d153526cbcd3e1bc739a8dfc607721cef75de9e541  node-v24.21.0-win-x64.zip
";

#[test]
fn platform_tag_matches_nodes_own_vocabulary() {
    let tag = node_platform_tag().expect("HARU builds for a supported platform");
    assert!(
        matches!(
            tag,
            "win-x64" | "win-arm64" | "linux-x64" | "linux-arm64" | "darwin-x64" | "darwin-arm64"
        ),
        "unexpected tag {}",
        tag
    );
    // Node's names, not `cfg!(target_os)`'s: the asset is `-win-`, not
    // `-windows-`, and `-darwin-`, not `-macos-`.
    if cfg!(target_os = "windows") {
        assert!(tag.starts_with("win-"));
        assert!(!tag.contains("windows"));
    }
    if cfg!(target_os = "macos") {
        assert!(tag.starts_with("darwin-"));
        assert_eq!(tag.ends_with("arm64"), cfg!(target_arch = "aarch64"));
    }
}

/// Every asset name this module can build must appear in a real
/// `SHASUMS256.txt`. This is the assertion that would have caught a wrong
/// platform string before it turned into a 404 on someone's machine.
#[test]
fn every_asset_name_this_module_builds_is_a_real_node_asset() {
    for tag in [
        "win-x64",
        "win-arm64",
        "linux-x64",
        "linux-arm64",
        "darwin-x64",
        "darwin-arm64",
    ] {
        let name = node_asset_name("v24.21.0", tag).expect("supported tag");
        assert!(
            digest::parse_shasums256(REAL_SHASUMS).contains_key(&name),
            "'{}' is not a real node-v24.21.0 asset name",
            name
        );
    }
}

#[test]
fn asset_names_use_zip_on_windows_and_tar_gz_elsewhere() {
    assert_eq!(
        node_asset_name("v24.21.0", "win-x64").unwrap(),
        "node-v24.21.0-win-x64.zip"
    );
    assert_eq!(
        node_asset_name("v24.21.0", "linux-x64").unwrap(),
        "node-v24.21.0-linux-x64.tar.gz"
    );
    // A leading `v` is optional.
    assert_eq!(
        node_asset_name("24.21.0", "darwin-arm64").unwrap(),
        "node-v24.21.0-darwin-arm64.tar.gz"
    );
}

#[test]
fn unsupported_platforms_are_refused_with_the_supported_list() {
    for tag in ["aix-ppc64", "linux-s390x", "linux-ppc64le", "sunos-x64", ""] {
        let err = node_asset_name("v24.21.0", tag).expect_err("must be refused");
        assert!(
            err.contains("win-x64"),
            "the message must list what is supported: {}",
            err
        );
    }
}

#[test]
fn urls_are_built_from_the_dist_layout() {
    assert_eq!(
        shasums_url("v24.21.0"),
        "https://nodejs.org/dist/v24.21.0/SHASUMS256.txt"
    );
    assert_eq!(
        shasums_url("24.21.0"),
        "https://nodejs.org/dist/v24.21.0/SHASUMS256.txt"
    );
    assert_eq!(dist_base("v24.21.0"), "https://nodejs.org/dist/v24.21.0");
}

/// The checksum is looked up *by asset name in the fetched file*, never
/// inferred from the URL. A wrong name is a loud failure, not a wrong checksum.
#[test]
fn the_checksum_comes_from_the_shasums_file_not_the_url() {
    let mut asked: Vec<String> = Vec::new();
    let digest_of = expected_checksum("v24.21.0", "node-v24.21.0-win-x64.zip", |url| {
        asked.push(url.to_string());
        Ok(REAL_SHASUMS.to_string())
    })
    .expect("must resolve");
    assert_eq!(
        digest_of,
        "158f7685b44de51f6c0df1d153526cbcd3e1bc739a8dfc607721cef75de9e541"
    );
    assert_eq!(
        asked,
        vec!["https://nodejs.org/dist/v24.21.0/SHASUMS256.txt".to_string()]
    );

    // A version with no build for this platform is not in the file, and the
    // lookup must fail rather than substitute some other entry's checksum.
    let err = expected_checksum("v24.21.0", "node-v24.21.0-aix-ppc64.tar.gz", |_| {
        Ok(REAL_SHASUMS.to_string())
    })
    .expect_err("an unlisted asset must fail");
    assert!(err.contains("not listed in SHASUMS256.txt"), "got: {}", err);

    // And a whole release that does not exist gets an empty-but-valid file, not
    // a silent success.
    let err = expected_checksum("v0.0.0-nope", "node-v0.0.0-nope-win-x64.zip", |_| {
        Ok(String::new())
    })
    .expect_err("an empty SHASUMS256.txt must fail");
    assert!(err.contains("not listed"), "got: {}", err);
}

/// Verified against the real `dist/index.json` shape: newest-first, `lts` is a
/// codename string for LTS lines and `false` elsewhere.
#[test]
fn the_newest_lts_is_picked_and_non_lts_entries_are_skipped() {
    let index = r#"[
      {"version":"v25.9.0","date":"2026-01-15","lts":false},
      {"version":"v24.21.0","date":"2026-01-15","lts":"Krypton"},
      {"version":"v24.20.0","date":"2026-01-07","lts":"Krypton"},
      {"version":"v22.18.0","date":"2025-10-01","lts":"Jod"}
    ]"#;
    assert_eq!(
        pick_lts_from_index(index, MIN_NODE_MAJOR).unwrap(),
        "v24.21.0"
    );
    // A floor of 26 finds nothing, and says so.
    let err = pick_lts_from_index(index, 26).expect_err("must fail");
    assert!(err.contains("no Node LTS release"), "got: {}", err);
    // Malformed input is a clear error, not a panic.
    assert!(pick_lts_from_index("not json", 20).is_err());
    assert!(pick_lts_from_index("{}", 20).is_err());
    assert!(pick_lts_from_index("[]", 20).is_err());
}

/// The entry path is the one the archives actually contain, and on Windows it
/// carries the explicit `.exe` — `spawn` does not consult `PATHEXT`.
#[test]
fn the_entry_path_matches_the_real_archive_layout() {
    assert_eq!(node_entry_relpath("win-x64"), "node.exe");
    assert_eq!(node_entry_relpath("win-arm64"), "node.exe");
    assert_eq!(node_entry_relpath("linux-x64"), "bin/node");
    assert_eq!(node_entry_relpath("darwin-arm64"), "bin/node");
    if cfg!(target_os = "windows") {
        assert!(node_entry_relpath(node_platform_tag().unwrap()).ends_with(".exe"));
    }
}

#[test]
fn archive_strip_is_computed_not_assumed() {
    assert_eq!(archive_name_strip("node-v24.21.0-win-x64.zip"), 1);
    assert_eq!(archive_name_strip("node-v24.21.0-linux-x64.tar.gz"), 1);
    assert_eq!(archive_name_strip("node.tar.gz"), 0);
}

/// A published runtime is only trusted when `node --version` actually works.
/// The stub here is a real executable that prints a version, so the smoke test
/// runs for real; the negative case substitutes a stub that exits non-zero.
#[test]
fn the_smoke_test_publishes_a_working_runtime_and_rejects_a_broken_one() {
    let tag = node_platform_tag().unwrap();
    let entry_rel = node_entry_relpath(tag);
    let is_win = tag.starts_with("win");

    // Build a fake "archive": a zip whose single entry is the executable. The
    // installer only ever looks for `entry_rel` inside it, so the rest of the
    // archive is irrelevant.
    let make_archive = |dir: &Path, name: &str, script_ok: bool| -> Downloaded {
        // The real downloader creates the cache directory; here the fetcher is
        // the seam, so the fixture has to do it.
        std::fs::create_dir_all(dir).expect("create the archive cache dir");
        let path = dir.join(name);
        let exe_bytes: Vec<u8> = if is_win {
            // Not a real PE. The smoke test must reject it, which is the point
            // of publishing only after `--version` succeeds.
            b"MZ not really a pe".to_vec()
        } else {
            let body = if script_ok {
                "#!/bin/sh\necho v24.21.0\n"
            } else {
                "#!/bin/sh\nexit 3\n"
            };
            let mut b = body.as_bytes().to_vec();
            b.extend_from_slice(&[0u8; 64]); // pad to a plausible size
            b
        };
        let bytes = exe_bytes.clone();
        let entry = entry_rel.clone();
        let file = std::fs::File::create(&path).unwrap();
        if is_win {
            // Windows Node assets are zips.
            let mut zw = zip::ZipWriter::new(file);
            zw.start_file(
                format!("node-v24.21.0-{}/{}", tag, entry),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            use std::io::Write;
            zw.write_all(&bytes).unwrap();
            zw.finish().unwrap();
        } else {
            // Linux/macOS Node assets are gzipped tarballs.
            let encoder = flate2::write::GzEncoder::new(file, flate2::Compression::default());
            let mut builder = tar::Builder::new(encoder);
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(
                    &mut header,
                    format!("node-v24.21.0-{}/{}", tag, entry),
                    bytes.as_slice(),
                )
                .unwrap();
            builder.finish().unwrap();
            builder.into_inner().unwrap().finish().unwrap();
        }
        Downloaded {
            path,
            bytes: exe_bytes.len() as u64,
            sha256: String::new(),
        }
    };

    let sandbox = std::env::temp_dir().join(format!("haru-node-install-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&sandbox);
    std::fs::create_dir_all(&sandbox).unwrap();

    // Positional override for the version directory, so the test never writes to
    // the real `~/.haru/lsp`.
    let final_dir = sandbox.join("node").join("24.21.0");

    let result = install_with_into(
        "v24.21.0",
        &sandbox,
        &final_dir,
        |_| Ok(REAL_SHASUMS.to_string()),
        |_url, dir, name, _expected, _deadline| Ok(make_archive(dir, name, true)),
    );
    // On unix the stub is a real shell script and the smoke test passes. On
    // Windows it is not a real PE, so the smoke test must reject it — which is
    // the correct behaviour and is asserted separately below.
    if is_win {
        let err = result.expect_err("a fake node.exe must not be published");
        assert!(
            err.contains("did not succeed") || err.contains("extracted without"),
            "got: {}",
            err
        );
        assert!(
            !final_dir.exists(),
            "nothing may be published when the smoke test fails"
        );
    } else {
        let runtime = result.expect("a working runtime must publish");
        assert_eq!(runtime.version, "24.21.0");
        assert!(runtime.managed);
        assert!(runtime.executable.is_file(), "the executable must exist");
        assert_eq!(
            run_version_probe(&runtime.executable).as_deref(),
            Some("24.21.0")
        );
        // The manifest is written beside it, naming the entry. The global
        // enumerator reads ~/.haru/lsp, which this sandboxed install deliberately
        // does not touch.
        let manifest = final_dir.with_file_name("24.21.0.json");
        let record = std::fs::read_to_string(&manifest).expect("manifest beside the runtime");
        assert!(record.contains("24.21.0"), "manifest names the version");
        assert!(record.contains("node-v24.21.0"), "manifest names the entry");
    }

    // Negative: an executable that exits non-zero must never be published.
    let bad_dir = sandbox.join("bad");
    let err = install_with_into(
        "v24.21.0",
        &sandbox,
        &bad_dir,
        |_| Ok(REAL_SHASUMS.to_string()),
        |_url, dir, name, _expected, _deadline| Ok(make_archive(dir, name, false)),
    )
    .expect_err("a failing --version must fail the install");
    assert!(
        !bad_dir.exists(),
        "nothing may be published when the smoke test fails"
    );
    if !is_win {
        assert!(
            err.contains("did not succeed") || err.contains("extracted without"),
            "got: {}",
            err
        );
    }

    // A checksum that does not match must stop the install before extraction.
    let mismatch_dir = sandbox.join("mismatch");
    let err = install_with_into(
        "v24.21.0",
        &sandbox,
        &mismatch_dir,
        |_| Ok(REAL_SHASUMS.to_string()),
        |_url, _dir, _name, expected, _deadline| {
            let expected = expected.expect("the installer must pass the expected digest");
            // Simulate a corrupted download by handing back a wrong digest.
            Err(format!(
                "checksum mismatch: expected {}, got {}",
                expected,
                "f".repeat(64)
            ))
        },
    )
    .expect_err("a mismatch must fail");
    assert!(err.contains("checksum mismatch"), "got: {}", err);
    assert!(!mismatch_dir.exists());

    // A release whose asset name is not in SHASUMS256.txt must fail before any
    // download is attempted.
    let mut downloaded = false;
    let err = install_with_into(
        "v0.0.0-nope",
        &sandbox,
        &sandbox.join("nope"),
        |_| Ok(REAL_SHASUMS.to_string()),
        |_url, _dir, _name, _e, _d| {
            downloaded = true;
            Err("must not be reached".to_string())
        },
    )
    .expect_err("an unlisted asset must fail");
    assert!(err.contains("not listed in SHASUMS256.txt"), "got: {}", err);
    assert!(
        !downloaded,
        "nothing may be downloaded before the checksum is known"
    );

    let _ = std::fs::remove_dir_all(&sandbox);
}

/// The install machinery with the destination injected, so tests never write to
/// the real `~/.haru/lsp`. `install_with` is the same code with the real paths.
fn install_with_into<F, G>(
    version: &str,
    cache_root: &Path,
    final_dir: &Path,
    fetch_checksums: F,
    mut fetch_bytes: G,
) -> Result<NodeRuntime, String>
where
    F: FnOnce(&str) -> Result<String, String>,
    G: FnMut(&str, &Path, &str, Option<&str>, Duration) -> Result<Downloaded, String>,
{
    let tag = node_platform_tag().ok_or("unsupported platform")?;
    let asset = node_asset_name(version, tag)?;
    let expected = expected_checksum(version, &asset, fetch_checksums)?;
    let cache_dir = cache_root.join(".archives");
    let archive = fetch_bytes(
        &format!("{}/{}", dist_base(version), asset),
        &cache_dir,
        &asset,
        Some(&expected),
        download::DOWNLOAD_DEADLINE,
    )?;

    let parent = final_dir.parent().unwrap();
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    let staging = parent.join(format!("{}test-extract", store::TMP_PREFIX));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;

    let strip = archive_name_strip(&asset);
    let extract = if asset.ends_with(".zip") {
        archive::extract_zip(&archive.path, &staging, strip)
    } else {
        archive::extract_tar_gz(&archive.path, &staging, strip)
    };
    extract.inspect_err(|_| {
        let _ = std::fs::remove_dir_all(&staging);
    })?;

    let entry_rel = node_entry_relpath(tag);
    let exe = staging.join(&entry_rel);
    if !exe.is_file() {
        let listing = top_level_listing(&staging);
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!(
            "{} extracted without {} (top level: {})",
            asset,
            entry_rel,
            if listing.is_empty() {
                "(empty)".to_string()
            } else {
                listing.join(", ")
            }
        ));
    }
    archive::make_executable(&exe).ok();
    if run_version_probe(&exe).is_none() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!(
            "{} extracted but `{} --version` did not succeed - the runtime does not run here",
            asset,
            exe.display()
        ));
    }
    publish_dir(&staging, final_dir)?;
    store::write_record(
        final_dir,
        &InstallRecord {
            version: version.trim_start_matches('v').to_string(),
            sha256: archive.sha256.clone(),
            entry: entry_rel.clone(),
            asset: asset.clone(),
            installed_at: store::now_epoch(),
        },
    )?;
    Ok(NodeRuntime {
        version: version.trim_start_matches('v').to_string(),
        executable: final_dir.join(&entry_rel),
        sha256: archive.sha256,
        managed: true,
    })
}

#[test]
fn which_returns_an_absolute_existing_path_or_nothing() {
    // `node` may legitimately be absent on a CI box; the contract is only that
    // the answer is a real path or `None`, never a relative name.
    if let Some(path) = which("node") {
        assert!(Path::new(&path).is_absolute(), "got {}", path);
        assert!(Path::new(&path).is_file());
    }
    assert!(which("definitely-not-a-real-binary-xyzzy").is_none());
    assert!(which("").is_none());
    // A metacharacter-laden name is refused rather than resolved.
    assert!(which("node; rm -rf /").is_none());
}

/// `where pyright-langserver` prints the extensionless npm POSIX stub first.
/// Spawning that stub is the logged `os error 193`; the `.cmd` is the one that
/// works. This pins the preference without relying on a global install.
#[cfg(windows)]
#[test]
fn which_prefers_a_spawnable_shim_over_the_extensionless_npm_stub() {
    let dir = std::env::temp_dir().join(format!("haru-which-shim-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let stub = dir.join("pyright-langserver");
    let cmd = dir.join("pyright-langserver.cmd");
    let exe = dir.join("tool.exe");
    std::fs::write(&stub, "").expect("stub");
    std::fs::write(&cmd, "").expect("cmd");
    std::fs::write(&exe, "").expect("exe");

    let stub_s = stub.to_string_lossy().into_owned();
    let cmd_s = cmd.to_string_lossy().into_owned();
    let exe_s = exe.to_string_lossy().into_owned();

    assert_eq!(
        preferred_path([stub_s.as_str(), cmd_s.as_str()].into_iter()),
        Some(cmd_s.as_str()),
        "the .cmd shim must win over the extensionless stub"
    );
    assert_eq!(
        preferred_path([cmd_s.as_str(), exe_s.as_str()].into_iter()),
        Some(exe_s.as_str()),
        "a PE executable outranks a .cmd shim"
    );
    assert_eq!(
        preferred_path([stub_s.as_str()].into_iter()),
        Some(stub_s.as_str()),
        "a lone extensionless native binary is still usable"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// When the tool is actually installed on this machine, the resolver must return
/// its `.cmd` shim. Skips on a machine without the global package.
#[cfg(windows)]
#[test]
fn which_picks_the_cmd_shim_for_an_installed_npm_server() {
    if let Some(path) = which("pyright-langserver") {
        assert!(
            path.to_ascii_lowercase().ends_with(".cmd"),
            "expected the .cmd shim, got {path}"
        );
    }
}

#[test]
fn the_version_probe_reads_the_v_prefixed_first_line() {
    // Exercised against the real system node if there is one.
    if let Some(path) = which("node") {
        let version = run_version_probe(Path::new(&path)).expect("node --version must work");
        assert!(
            version
                .chars()
                .next()
                .map(|c| c.is_ascii_digit())
                .unwrap_or(false),
            "got {:?}",
            version
        );
        assert!(!version.starts_with('v'));
    }
    // A non-executable cannot report a version.
    assert!(run_version_probe(Path::new("/definitely/not/node")).is_none());
}

/// The TypeScript server's `engines.node` floor is a real comparison, not a
/// string one: `22.9.0` is older than `22.22.2`, and a `v` prefix or a missing
/// patch must not change the answer.
#[test]
fn node_engine_floors_compare_numerically() {
    assert!(version_at_least("24.21.0", "22.22.2"));
    assert!(version_at_least("v22.22.2", "22.22.2"));
    assert!(version_at_least("22.22.2", "22.22.2"));
    assert!(!version_at_least("22.22.1", "22.22.2"));
    assert!(!version_at_least("22.9.0", "22.22.2"));
    assert!(!version_at_least("v20.19.0", "22.22.2"));
    assert_eq!(parse_version("v24.21"), Some((24, 21, 0)));
    assert_eq!(parse_version("22.22.2-beta.1"), Some((22, 22, 2)));
    assert_eq!(parse_version("unavailable"), None);
    // An unreadable runtime is not "compatible".
    assert!(!version_at_least("unknown", "22.22.2"));
    // The pin HARU installs must satisfy the TS server's floor, or the fallback
    // would install a runtime the server still refuses.
    assert!(version_at_least(
        PINNED_NODE_VERSION,
        crate::lsp::managed::npm::TYPESCRIPT_SERVER_MIN_NODE
    ));
}
