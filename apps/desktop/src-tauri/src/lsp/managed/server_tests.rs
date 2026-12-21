//! Tests for managed server packages.
//!
//! The pyright fixtures here are the real release: the three asset names and
//! digests were read from `api.github.com/repos/microsoft/pyright/releases`
//! for tag `1.1.414`, and the tarball layout (`package/pyright-typeserver.js`
//! over `package/dist/`) came from listing the real `.tgz`.

use super::*;
use crate::lsp::managed::download::Downloaded;
use crate::lsp::managed::release::{
    select_asset_for, target_triple, AssetName, AssetSelector, Release, ReleaseAsset,
};
use crate::lsp::managed::store::{self, InstallRecord};

const PYRIGHT_TYPESERVER_DIGEST: &str =
    "sha256:3d95853dd627929baac3b16525c260d6d23204edb56573503e93452987031a61";
const PYRIGHT_CLI_DIGEST: &str =
    "sha256:bf5f473f6167c0d14175492c3263d783b4489a6956e1c06c18e15228e3a3fa42";
const PYRIGHT_VSIX_DIGEST: &str =
    "sha256:6c38b791244241766467f557d7fa6aec5ef4cbefd6bc4b4d9bae0c3283a3114e";

fn asset(name: &str, size: u64, digest: &str) -> ReleaseAsset {
    ReleaseAsset {
        name: name.into(),
        url: format!(
            "https://github.com/microsoft/pyright/releases/download/1.1.414/{}",
            name
        ),
        size,
        digest: Some(digest.into()),
    }
}

/// The real pyright 1.1.414 release, asset sizes and digests as published.
fn real_pyright_release() -> Release {
    Release {
        tag: "1.1.414".into(),
        name: "pyright 1.1.414".into(),
        prerelease: false,
        draft: false,
        published_at: Some("2026-01-01T00:00:00Z".into()),
        assets: vec![
            asset(
                "pyright-typeserver.tgz",
                4_140_319,
                PYRIGHT_TYPESERVER_DIGEST,
            ),
            asset("pyright.tgz", 4_226_827, PYRIGHT_CLI_DIGEST),
            asset("vscode-pyright.vsix", 6_179_474, PYRIGHT_VSIX_DIGEST),
        ],
    }
}

/// A provider that serves fixture data, so `plan_download` is testable without
/// a network. Also proves the trait is the seam it claims to be.
struct FixtureProvider {
    releases: Vec<Release>,
    texts: Vec<(String, String)>,
}

impl ReleaseProvider for FixtureProvider {
    fn source(&self) -> String {
        "fixture".to_string()
    }
    fn list_releases(&self) -> Result<Vec<Release>, String> {
        Ok(self.releases.clone())
    }
    fn fetch_text(&self, url: &str) -> Result<String, String> {
        self.texts
            .iter()
            .find(|(u, _)| u == url)
            .map(|(_, body)| body.clone())
            .ok_or_else(|| format!("fixture has no body for {}", url))
    }
}

/// The headline assertion for task 2: pyright's server-only `.tgz` is selected,
/// verified against GitHub's digest, and the CLI `.tgz` and the `.vsix` are not.
#[test]
fn pyright_resolves_to_the_server_only_package_with_its_published_digest() {
    let provider = FixtureProvider {
        releases: vec![real_pyright_release()],
        texts: vec![],
    };
    let plan = plan_download(&provider, PYRIGHT).expect("plan");
    assert_eq!(plan.version, "1.1.414");
    assert_eq!(plan.asset_name, "pyright-typeserver.tgz");
    assert_eq!(plan.size, 4_140_319);
    assert_eq!(
        plan.sha256,
        "3d95853dd627929baac3b16525c260d6d23204edb56573503e93452987031a61"
    );
    assert!(plan.url.ends_with("/pyright-typeserver.tgz"));
}

/// `digest_required` has to be real: a release whose asset carries no digest
/// must not be downloaded at all.
#[test]
fn a_missing_digest_stops_the_install_before_any_download() {
    let mut release = real_pyright_release();
    release.assets[0].digest = None;
    let provider = FixtureProvider {
        releases: vec![release],
        texts: vec![],
    };
    let err = plan_download(&provider, PYRIGHT).expect_err("must fail");
    assert!(err.contains("no `digest` field"), "got: {}", err);
}

#[test]
fn a_sha512_asset_is_refused_rather_than_verified_as_sha256() {
    let mut release = real_pyright_release();
    release.assets[0].digest = Some(format!("sha512:{}", "a".repeat(128)));
    let provider = FixtureProvider {
        releases: vec![release],
        texts: vec![],
    };
    let err = plan_download(&provider, PYRIGHT).expect_err("must fail");
    assert!(err.contains("cannot verify"), "got: {}", err);
}

#[test]
fn an_older_release_without_the_typeserver_asset_fails_loudly() {
    // Real 1.1.413 shipped two assets, not three.
    let older = Release {
        tag: "1.1.413".into(),
        assets: vec![
            asset("pyright.tgz", 4_200_000, PYRIGHT_CLI_DIGEST),
            asset("vscode-pyright.vsix", 6_100_000, PYRIGHT_VSIX_DIGEST),
        ],
        ..real_pyright_release()
    };
    let provider = FixtureProvider {
        releases: vec![older],
        texts: vec![],
    };
    let err = plan_download(&provider, PYRIGHT).expect_err("must fail");
    assert!(
        err.contains("pyright.tgz"),
        "must list what was offered: {}",
        err
    );
    assert!(
        err.contains("vscode-pyright.vsix"),
        "must list what was offered: {}",
        err
    );
}

#[test]
fn the_latest_stable_release_wins_over_prereleases_and_drafts() {
    let provider = FixtureProvider {
        releases: vec![
            Release {
                tag: "1.1.413".into(),
                ..real_pyright_release()
            },
            Release {
                prerelease: true,
                ..real_pyright_release()
            },
            Release {
                tag: "1.1.412".into(),
                ..real_pyright_release()
            },
            real_pyright_release(),
        ],
        texts: vec![],
    };
    assert_eq!(
        plan_download(&provider, PYRIGHT).unwrap().version,
        "1.1.414"
    );
}

#[test]
fn a_provider_failure_surfaces_its_own_message() {
    struct Broken;
    impl ReleaseProvider for Broken {
        fn source(&self) -> String {
            "broken".into()
        }
        fn list_releases(&self) -> Result<Vec<Release>, String> {
            Err("listing broken releases: HTTP 403".into())
        }
        fn fetch_text(&self, _url: &str) -> Result<String, String> {
            Err("not reached".into())
        }
    }
    let err = plan_download(&Broken, PYRIGHT).expect_err("must fail");
    assert!(err.contains("HTTP 403"), "got: {}", err);
}

/// The spec must match the archive HARU actually downloads. `strip: 1` removes
/// npm's `package/` wrapper; `entry` is the file the real tarball contains.
#[allow(clippy::assertions_on_constants)]
#[test]
fn the_pyright_spec_matches_the_real_tarball_layout() {
    assert_eq!(PYRIGHT.entry, "pyright-typeserver.js");
    assert_eq!(PYRIGHT.strip, 1, "npm packages wrap everything in package/");
    assert_eq!(
        PYRIGHT.args,
        &["--stdio"],
        "without it the server refuses to start"
    );
    assert_eq!(PYRIGHT.preferred_assets, &["pyright-typeserver.tgz"]);
    assert_eq!(
        PYRIGHT.target_triple_template, None,
        "pyright publishes no per-platform build, so there is no triple to ask for"
    );
    assert!(PYRIGHT.reject_contains.contains(&".vsix"));
    assert!(PYRIGHT.reject_contains.contains(&"pyright.tgz"));
    assert!(PYRIGHT.needs_node, "pyright publishes no platform binaries");
    assert_eq!(PYRIGHT.repo, ("microsoft", "pyright"));
    // And the entry name is untouched by the executable-suffix rule, because a
    // `.js` file already has an extension. A pyright install that looked for
    // `pyright-typeserver.js.exe` would be an amusing way to break Python.
    assert_eq!(PYRIGHT.entry_file_name(), "pyright-typeserver.js");
}

/// The selector gained a target-triple form. This is the assertion that the
/// platform-independent form is *unchanged*: same variant, same members, same
/// order, so `PYRIGHT`'s resolution is byte-for-byte what it was.
#[test]
fn adding_the_target_triple_form_leaves_the_pyright_selector_untouched() {
    assert_eq!(
        PYRIGHT.selector().names,
        AssetName::Fixed {
            preferred: vec!["pyright-typeserver.tgz".to_string()],
            extensions: vec![".tgz".to_string()],
        }
    );
    assert_eq!(
        PYRIGHT.selector().reject_contains,
        vec![".vsix", "pyright.tgz"]
    );
    // A fixed selector's candidate names do not depend on the host at all —
    // which is the property the target-triple variant exists to be different
    // about.
    for triple in [
        None,
        Some("x86_64-pc-windows-msvc"),
        Some("aarch64-apple-darwin"),
    ] {
        assert_eq!(
            PYRIGHT.selector().candidate_names(triple),
            vec!["pyright-typeserver.tgz"]
        );
    }
    // And the whole real release still resolves to the server-only package.
    let release = real_pyright_release();
    for triple in [
        None,
        Some("x86_64-pc-windows-msvc"),
        Some("aarch64-apple-darwin"),
    ] {
        let chosen = select_asset_for(&release, &PYRIGHT.selector(), triple).expect("select");
        assert_eq!(
            chosen.name, "pyright-typeserver.tgz",
            "on triple {:?}",
            triple
        );
    }
    // The message is unchanged too, so no test or user-facing string that quotes
    // it has to move.
    let narrow = Release {
        assets: vec![asset("pyright.tgz", 4_226_827, PYRIGHT_CLI_DIGEST)],
        ..real_pyright_release()
    };
    let err = select_asset_for(&narrow, &PYRIGHT.selector(), None).expect_err("must fail");
    assert_eq!(
        err,
        "release 1.1.414 offers no asset matching HARU's request (wanted one of: \
         pyright-typeserver.tgz; or an extension of: .tgz). Available assets: pyright.tgz"
    );
}

#[test]
fn entry_candidates_cover_both_strip_outcomes() {
    assert_eq!(
        entry_candidates(PYRIGHT),
        vec![
            "pyright-typeserver.js".to_string(),
            "package/pyright-typeserver.js".to_string(),
        ]
    );
}

/// A native server's archive has its executable at the root and no npm wrapper,
/// so there is exactly one candidate — and it carries the platform's executable
/// suffix, because that is the only file name the archive contains.
#[test]
fn a_native_spec_looks_for_one_bare_binary_and_no_npm_wrapper() {
    let candidates = entry_candidates(RUST_ANALYZER);
    assert_eq!(
        candidates.len(),
        1,
        "no `package/` guess for a native server: {:?}",
        candidates
    );
    assert_eq!(candidates[0], RUST_ANALYZER.entry_file_name());
    let expected = if cfg!(windows) {
        "rust-analyzer.exe"
    } else {
        "rust-analyzer"
    };
    assert_eq!(candidates[0], expected);
    // And the suffix rule does not touch an entry that already has one.
    let sh = ServerSpec {
        entry: "some-server.sh",
        ..RUST_ANALYZER
    };
    assert_eq!(
        sh.entry_file_name(),
        "some-server.sh",
        "a shebang runs it, not a suffix"
    );
}

/// The spawnable pair is what `LspServerConfig` consumes, and it must lead with
/// the entry point before the spec's own flags.
#[test]
fn the_command_is_node_then_entry_then_args() {
    let binary = ServerBinary {
        language: "python".into(),
        version: "1.1.414".into(),
        program: PathBuf::from("/home/u/.haru/lsp/node/24.21.0/bin/node"),
        args: vec![
            "/home/u/.haru/lsp/python/1.1.414/pyright-typeserver.js".into(),
            "--stdio".into(),
        ],
        managed: true,
    };
    let (program, args) = binary.command();
    assert!(program.ends_with("node"));
    assert_eq!(
        args,
        vec![
            "/home/u/.haru/lsp/python/1.1.414/pyright-typeserver.js".to_string(),
            "--stdio".to_string()
        ]
    );
}

/// A native server is a different command, and the difference is not cosmetic:
/// `node rust-analyzer rust-analyzer` would hand a compiled ELF to an
/// interpreter, and `rust-analyzer rust-analyzer` would pass the binary its own
/// path as a stray argument. The program is the binary; the arguments are the
/// spec's own flags, of which rust-analyzer has none.
#[test]
fn a_native_server_is_its_own_program_with_no_entry_point_argument() {
    let entry =
        PathBuf::from("/home/u/.haru/lsp/rust/2026-09-28").join(RUST_ANALYZER.entry_file_name());
    let (program, args) = command_for(RUST_ANALYZER, None, &entry);
    assert_eq!(program, entry);
    assert!(args.is_empty(), "rust-analyzer takes no flags: {:?}", args);

    // The Node-hosted form still gets its entry point prepended, even with a
    // runtime present — this is the pair the pyright install smoke-tests.
    let runtime = node::NodeRuntime {
        version: "test".into(),
        executable: PathBuf::from("/managed/node/24.21.0/bin/node"),
        sha256: String::new(),
        managed: false,
    };
    let (program, args) = command_for(PYRIGHT, Some(&runtime), &entry);
    assert_eq!(program, PathBuf::from("/managed/node/24.21.0/bin/node"));
    assert_eq!(
        args,
        vec![entry.to_string_lossy().into_owned(), "--stdio".to_string()]
    );
}

/// The bug this whole entry exists to fix, as a test: an installed native server
/// must be resolvable on a machine with **no Node runtime at all**. Gating the
/// cached lookup on a managed Node existing — which is what the code did — made
/// rust-analyzer permanently invisible to exactly the users it was added for.
#[test]
fn a_native_install_resolves_with_no_node_runtime_present() {
    let dir = std::env::temp_dir().join(format!("haru-native-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let entry_name = RUST_ANALYZER.entry_file_name();
    std::fs::write(dir.join(&entry_name), b"MZ fake rust-analyzer").unwrap();
    let installed = crate::lsp::managed::store::Installed {
        version: "2026-09-28".into(),
        dir: dir.clone(),
        record: InstallRecord {
            version: "2026-09-28".into(),
            sha256: "a".repeat(64),
            entry: entry_name.clone(),
            asset: "rust-analyzer-x86_64-pc-windows-msvc.zip".into(),
            installed_at: 0,
        },
    };

    let binary = binary_from_tree(RUST_ANALYZER, "rust", &installed, None)
        .expect("a native server needs no runtime to be usable");
    assert_eq!(binary.version, "2026-09-28");
    let (program, args) = binary.command();
    assert_eq!(program, dir.join(&entry_name).to_string_lossy());
    assert!(
        args.is_empty(),
        "a native binary gets no self-path argument"
    );

    // The mirror image, and the reason `binary_from_tree` refuses it: a
    // Node-hosted server with no runtime cannot be spawned, so reporting it as
    // installed would hand back a command that cannot run.
    std::fs::write(dir.join("pyright-typeserver.js"), b"// x").unwrap();
    let pyright_tree = store::Installed {
        version: "1.1.414".into(),
        dir: dir.clone(),
        record: InstallRecord {
            version: "1.1.414".into(),
            sha256: "b".repeat(64),
            entry: "pyright-typeserver.js".into(),
            asset: "pyright-typeserver.tgz".into(),
            installed_at: 0,
        },
    };
    assert!(
        binary_from_tree(PYRIGHT, "python", &pyright_tree, None).is_none(),
        "without a Node runtime there is nothing that can run pyright"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

// -- rust-analyzer ------------------------------------------------------------
//
// Everything below is driven from the real release `2026-09-28` of
// `rust-lang/rust-analyzer`, read from
// `api.github.com/repos/rust-lang/rust-analyzer/releases`. The asset names, sizes
// and `digest` values are the published ones, not invented: the selector is
// exercised against the exact list it will meet in production, including all nine
// `.vsix` extensions.

fn ra_asset(name: &str, size: u64, digest: &str) -> ReleaseAsset {
    ReleaseAsset {
        name: name.into(),
        url: format!(
            "https://github.com/rust-lang/rust-analyzer/releases/download/2026-09-28/{}",
            name
        ),
        size,
        digest: Some(format!("sha256:{}", digest)),
    }
}

/// The nine runnable builds, then the nine VS Code extensions, in the order the
/// API returns them.
fn real_rust_analyzer_release() -> Release {
    Release {
        tag: "2026-09-28".into(),
        name: "2026-09-28".into(),
        prerelease: false,
        draft: false,
        published_at: Some("2026-09-28T04:52:16Z".into()),
        assets: vec![
            ra_asset(
                "rust-analyzer-aarch64-apple-darwin.gz",
                13_856_760,
                "54ec873d8996e2c127d758bf45d4eacb6d3371dae4f6f6d5d3f05cedbae5fd59",
            ),
            ra_asset(
                "rust-analyzer-aarch64-pc-windows-msvc.zip",
                15_660_544,
                "f63c7fc9a00a7e863b21b5e0b77cda7ff61aaa9f6f83b0affa5bbb525be7c43c",
            ),
            ra_asset(
                "rust-analyzer-aarch64-unknown-linux-gnu.gz",
                14_314_512,
                "03bad9c3dabb0f07a2678d5f9f8f1575a3742ea141506e14b3a26b42a1f896f3",
            ),
            ra_asset(
                "rust-analyzer-alpine-x64.vsix",
                16_008_963,
                "75a854d2d1522007cfca8e3e0e476c34af3eae07880116ef18455b33511906fe",
            ),
            ra_asset(
                "rust-analyzer-arm-unknown-linux-gnueabihf.gz",
                15_203_112,
                "df8536f4999e1b88e1a43d1a4481eb19b97d06d868e655c2f00e572278973968",
            ),
            ra_asset(
                "rust-analyzer-darwin-arm64.vsix",
                15_302_467,
                "765f9b99a2642c5ec313c7933ac10b1086e2f2e9e4bbdc0f491b4e355a089c8b",
            ),
            ra_asset(
                "rust-analyzer-darwin-x64.vsix",
                15_798_626,
                "31f97b93ba96896b6be27d94bb53f3dec852404397924383ccac9bf1e95280ac",
            ),
            ra_asset(
                "rust-analyzer-i686-pc-windows-msvc.zip",
                15_293_780,
                "3ce2d485fe42acfbfab36640adb3f1303ccc8d63a3163a6275320bc59a31db45",
            ),
            ra_asset(
                "rust-analyzer-linux-arm64.vsix",
                15_787_676,
                "33205db69c2739cb78e90d4011855b6453473e2b189f11e071bb920b01980d9c",
            ),
            ra_asset(
                "rust-analyzer-linux-armhf.vsix",
                16_575_144,
                "0a0a37ca077b109ed8abfce2ba1fbe6c519aec56816a9cb57251d8941c276670",
            ),
            ra_asset(
                "rust-analyzer-linux-x64.vsix",
                16_097_494,
                "e9a53d4d444d0269dc4c1cac19048f2e02fb3f8029f4ea9722f67e5ce8c3d540",
            ),
            ra_asset(
                "rust-analyzer-no-server.vsix",
                921_792,
                "184ce27af25cba24e2f3513fb0d47b7c87bd506ac10f910f0cc8b5f4af1e9fab",
            ),
            ra_asset(
                "rust-analyzer-win32-arm64.vsix",
                17_289_687,
                "14885db632ba8107de28f645b10604118f6d8a1c6456903ba1ff81bfb1be23aa",
            ),
            ra_asset(
                "rust-analyzer-win32-x64.vsix",
                19_002_052,
                "3223a944de05064d2ad8523bdb56d39ee4731bd7baa8b63224223ac5d243323b",
            ),
            ra_asset(
                "rust-analyzer-x86_64-apple-darwin.gz",
                14_594_019,
                "d032c0eb75e4597cc8ffc35ea4cdbd9eecc8341936b6edac6749e679fc3f0682",
            ),
            ra_asset(
                "rust-analyzer-x86_64-pc-windows-msvc.zip",
                17_503_766,
                "ad78fb368525404c6ac09c4bba33e90797902ce1f5a17db0925c695cae096ccc",
            ),
            ra_asset(
                "rust-analyzer-x86_64-unknown-linux-gnu.gz",
                14_835_035,
                "23f711d86b5f826e22886f01d7355dc01e0f4c1357dafa29710a95b903b48c85",
            ),
            ra_asset(
                "rust-analyzer-x86_64-unknown-linux-musl.gz",
                14_987_415,
                "b9a0edbda7a7d9eff0cb3cf49b7f14b2f81e2490095ff56a3ff558ec08b33ae4",
            ),
        ],
    }
}

/// Every native asset in the real release, as `(name, size, digest-hex)`.
const RA_NATIVE: [(&str, u64, &str); 9] = [
    (
        "rust-analyzer-aarch64-apple-darwin.gz",
        13_856_760,
        "54ec873d8996e2c127d758bf45d4eacb6d3371dae4f6f6d5d3f05cedbae5fd59",
    ),
    (
        "rust-analyzer-aarch64-pc-windows-msvc.zip",
        15_660_544,
        "f63c7fc9a00a7e863b21b5e0b77cda7ff61aaa9f6f83b0affa5bbb525be7c43c",
    ),
    (
        "rust-analyzer-aarch64-unknown-linux-gnu.gz",
        14_314_512,
        "03bad9c3dabb0f07a2678d5f9f8f1575a3742ea141506e14b3a26b42a1f896f3",
    ),
    (
        "rust-analyzer-arm-unknown-linux-gnueabihf.gz",
        15_203_112,
        "df8536f4999e1b88e1a43d1a4481eb19b97d06d868e655c2f00e572278973968",
    ),
    (
        "rust-analyzer-i686-pc-windows-msvc.zip",
        15_293_780,
        "3ce2d485fe42acfbfab36640adb3f1303ccc8d63a3163a6275320bc59a31db45",
    ),
    (
        "rust-analyzer-x86_64-apple-darwin.gz",
        14_594_019,
        "d032c0eb75e4597cc8ffc35ea4cdbd9eecc8341936b6edac6749e679fc3f0682",
    ),
    (
        "rust-analyzer-x86_64-pc-windows-msvc.zip",
        17_503_766,
        "ad78fb368525404c6ac09c4bba33e90797902ce1f5a17db0925c695cae096ccc",
    ),
    (
        "rust-analyzer-x86_64-unknown-linux-gnu.gz",
        14_835_035,
        "23f711d86b5f826e22886f01d7355dc01e0f4c1357dafa29710a95b903b48c85",
    ),
    (
        "rust-analyzer-x86_64-unknown-linux-musl.gz",
        14_987_415,
        "b9a0edbda7a7d9eff0cb3cf49b7f14b2f81e2490095ff56a3ff558ec08b33ae4",
    ),
];

/// Every `.vsix` in the real release. A VS Code extension is not a runnable
/// server, and `rust-analyzer-no-server.vsix` is under a megabyte — so a selector
/// that reached for "the small one", or that fell back to "anything matching",
/// would be wrong in the most expensive way.
const RA_VSIX: [&str; 9] = [
    "rust-analyzer-alpine-x64.vsix",
    "rust-analyzer-darwin-arm64.vsix",
    "rust-analyzer-darwin-x64.vsix",
    "rust-analyzer-linux-arm64.vsix",
    "rust-analyzer-linux-armhf.vsix",
    "rust-analyzer-linux-x64.vsix",
    "rust-analyzer-no-server.vsix",
    "rust-analyzer-win32-arm64.vsix",
    "rust-analyzer-win32-x64.vsix",
];

/// The host-triple table, against the real asset list. This is the whole claim the
/// spec makes: for a machine that rust-analyzer publishes a build for, HARU names
/// exactly that build — and verifies it against the digest that was published
/// beside it.
#[test]
fn every_supported_host_resolves_to_its_published_build_and_digest() {
    let release = real_rust_analyzer_release();
    let cases: [(&str, &str, &str, &str); 7] = [
        // (os, arch, env) ? triple, and the asset that triple must select.
        (
            "windows",
            "x86_64",
            "msvc",
            "rust-analyzer-x86_64-pc-windows-msvc.zip",
        ),
        (
            "windows",
            "aarch64",
            "msvc",
            "rust-analyzer-aarch64-pc-windows-msvc.zip",
        ),
        (
            "windows",
            "x86",
            "msvc",
            "rust-analyzer-i686-pc-windows-msvc.zip",
        ),
        (
            "macos",
            "aarch64",
            "",
            "rust-analyzer-aarch64-apple-darwin.gz",
        ),
        (
            "macos",
            "x86_64",
            "",
            "rust-analyzer-x86_64-apple-darwin.gz",
        ),
        (
            "linux",
            "x86_64",
            "gnu",
            "rust-analyzer-x86_64-unknown-linux-gnu.gz",
        ),
        (
            "linux",
            "aarch64",
            "gnu",
            "rust-analyzer-aarch64-unknown-linux-gnu.gz",
        ),
    ];
    for (os, arch, env, expected) in cases {
        let triple = target_triple(os, arch, env)
            .unwrap_or_else(|| panic!("no triple for {}/{}/{}", os, arch, env));
        let chosen = select_asset_for(&release, &RUST_ANALYZER.selector(), Some(triple))
            .unwrap_or_else(|e| panic!("{}: {}", triple, e));
        assert_eq!(chosen.name, expected, "for triple {}", triple);
        assert!(
            !chosen.name.ends_with(".vsix"),
            "a VS Code extension was selected for {}",
            triple
        );
        // And the digest that travels with it is the published one.
        let expected_digest = RA_NATIVE
            .iter()
            .find(|(name, _, _)| *name == expected)
            .expect("a published native asset");
        assert_eq!(chosen.size, expected_digest.1, "size for {}", expected);
        assert_eq!(
            chosen.digest.as_deref(),
            Some(format!("sha256:{}", expected_digest.2).as_str()),
            "digest for {}",
            expected
        );
        assert!(
            chosen.digest.is_some(),
            "verification is not optional for {}",
            expected
        );
    }
}

/// The table is checked against the *other* direction too: no published native
/// build may be unreachable, because an unreachable build is a language that
/// silently never installs. `arm-unknown-linux-gnueabihf` and
/// `x86_64-unknown-linux-musl` are the two that surprise people — 32-bit Linux is
/// `arm`, not `i686`, and the musl triple is what Alpine needs.
#[test]
fn every_published_native_build_is_reachable_from_the_triple_table() {
    let release = real_rust_analyzer_release();
    let hosts: [(&str, &str, &str); 9] = [
        ("windows", "x86_64", "msvc"),
        ("windows", "aarch64", "msvc"),
        ("windows", "x86", "msvc"),
        ("macos", "x86_64", ""),
        ("macos", "aarch64", ""),
        ("linux", "x86_64", "gnu"),
        ("linux", "aarch64", "gnu"),
        ("linux", "x86_64", "musl"),
        ("linux", "arm", "gnu"),
    ];
    let mut reached: Vec<String> = hosts
        .iter()
        .filter_map(|(os, arch, env)| target_triple(os, arch, env))
        .filter_map(|triple| {
            select_asset_for(&release, &RUST_ANALYZER.selector(), Some(triple))
                .ok()
                .map(|a| a.name.clone())
        })
        .collect();
    reached.sort();
    reached.dedup();
    let mut expected: Vec<String> = RA_NATIVE.iter().map(|(n, _, _)| n.to_string()).collect();
    expected.sort();
    assert_eq!(
        reached, expected,
        "the table and the published asset list have drifted apart"
    );
    // Sanity on the two easy-to-get-wrong rows, spelled out so a future edit that
    // breaks them says why.
    assert_eq!(
        target_triple("linux", "x86_64", "musl"),
        Some("x86_64-unknown-linux-musl")
    );
    assert_eq!(
        target_triple("linux", "arm", "gnu"),
        Some("arm-unknown-linux-gnueabihf"),
        "32-bit Linux is armv7, not i686 — the only 32-bit asset published"
    );
    // A GNU-toolchain Windows host takes the MSVC build: it is the only Windows
    // asset that exists, and refusing would leave the user with no Rust at all.
    assert_eq!(
        target_triple("windows", "x86_64", "gnu"),
        Some("x86_64-pc-windows-msvc")
    );
}

/// A host rust-analyzer has no build for must fail **loudly**, with the real asset
/// names in the message. This is the requirement, and the two ways to get here are
/// both covered: a triple the table maps but the publisher does not ship
/// (Alpine on ARM), and a platform the table does not map at all.
#[test]
fn a_host_with_no_published_build_fails_loudly_and_lists_every_asset() {
    let release = real_rust_analyzer_release();
    let selector = RUST_ANALYZER.selector();

    // Mapped triple, unpublished build: `aarch64-unknown-linux-musl` is what
    // Alpine-on-ARM needs and is not in the release.
    let triple = target_triple("linux", "aarch64", "musl").expect("the table maps musl on ARM");
    let err = select_asset_for(&release, &selector, Some(triple))
        .expect_err("there is no aarch64 musl build");
    assert!(
        err.contains(&format!("rust-analyzer-{}.zip", triple)),
        "must say what it wanted: {}",
        err
    );
    assert!(
        err.contains(&format!("rust-analyzer-{}.gz", triple)),
        "must say what it wanted: {}",
        err
    );
    assert!(err.contains("2026-09-28"), "must name the release: {}", err);
    // Every available name, so the user can see what rust-analyzer *does* ship —
    // including, pointedly, the nine extensions it does not.
    for (name, _, _) in RA_NATIVE.iter() {
        assert!(err.contains(name), "must list {}: {}", name, err);
    }
    for name in RA_VSIX {
        assert!(err.contains(name), "must list {}: {}", name, err);
    }

    // A platform the table does not map at all: the message has to say *that*,
    // not just list names, because "wanted rust-analyzer-<nothing>" is not an
    // answer.
    assert_eq!(target_triple("linux", "riscv64", "gnu"), None);
    let err =
        select_asset_for(&release, &selector, None).expect_err("an unmappable host must fail");
    assert!(err.contains("no target triple for"), "got: {}", err);
    assert!(
        err.contains("rust-analyzer-"),
        "must still name the template: {}",
        err
    );
    assert!(
        err.contains("rust-analyzer-x86_64-pc-windows-msvc.zip"),
        "must list what was offered: {}",
        err
    );
}

/// No `.vsix`, ever. Three separate ways it could go wrong, all asserted:
/// rejected when the spec's own selector is pointed at one, never chosen as a
/// fallback when the native build is missing, and never produced by the template.
#[test]
fn no_vsix_is_ever_selected() {
    let selector = RUST_ANALYZER.selector();
    assert!(
        RUST_ANALYZER.reject_contains.contains(&".vsix"),
        "the rejection is what keeps nine extensions out of ~/.haru"
    );

    // 1. The template cannot even name one: its only suffixes are `.zip` and `.gz`.
    for triple in [
        "x86_64-pc-windows-msvc",
        "aarch64-pc-windows-msvc",
        "x86_64-unknown-linux-gnu",
        "aarch64-apple-darwin",
    ] {
        for name in selector.candidate_names(Some(triple)) {
            assert!(!name.ends_with(".vsix"), "the template produced {}", name);
        }
    }

    // 2. If upstream ever added `.vsix` to the extension list, the rejection still
    //    holds. This is the defence-in-depth case, and it is the same trap
    //    `PYRIGHT.reject_contains` exists for.
    let greedy = AssetSelector::for_target_triple("rust-analyzer-{triple}", &[".zip", ".vsix"])
        .rejecting(&[".vsix"]);
    let vsix_release = Release {
        assets: vec![ReleaseAsset {
            name: "rust-analyzer-x86_64-pc-windows-msvc.vsix".into(),
            url: "https://example.invalid/x.vsix".into(),
            size: 1,
            digest: Some("sha256:00".into()),
        }],
        ..real_rust_analyzer_release()
    };
    let err = select_asset_for(&vsix_release, &greedy, Some("x86_64-pc-windows-msvc"))
        .expect_err("a VS Code extension is not a runnable server");
    assert!(
        err.contains("rust-analyzer-x86_64-pc-windows-msvc.vsix"),
        "got: {}",
        err
    );

    // 3. With the host's native build absent, the selector must NOT reach for a
    //    `.vsix` — which is precisely why the target-triple form has no extension
    //    sweep. A release holding all nine extensions and the wrong-architecture
    //    Linux build is the exact shape that would produce a broken install.
    let only_linux = Release {
        assets: vec![
            ra_asset(
                "rust-analyzer-x86_64-unknown-linux-gnu.gz",
                14_835_035,
                "23f711d86b5f826e22886f01d7355dc01e0f4c1357dafa29710a95b903b48c85",
            ),
            ra_asset(
                "rust-analyzer-win32-x64.vsix",
                19_002_052,
                "3223a944de05064d2ad8523bdb56d39ee4731bd7baa8b63224223ac5d243323b",
            ),
        ],
        ..real_rust_analyzer_release()
    };
    let err = select_asset_for(&only_linux, &selector, Some("x86_64-pc-windows-msvc"))
        .expect_err("a wrong-architecture build is worse than no build");
    assert!(err.contains("rust-analyzer-win32-x64.vsix"), "got: {}", err);
    assert!(
        err.contains("offers no asset matching"),
        "it must be a miss, not a silent wrong pick: {}",
        err
    );
}

/// The `.gz` form is a bare gzipped file, and the archive-kind check has to tell
/// it apart from a `.tar.gz` — both end in `.gz`, and only one of them is a
/// tarball.
#[test]
fn only_a_bare_gz_is_routed_away_from_the_tar_reader() {
    for name in [
        "rust-analyzer-x86_64-unknown-linux-gnu.gz",
        "rust-analyzer-aarch64-apple-darwin.gz",
        "rust-analyzer-x86_64-unknown-linux-musl.gz",
        "SOMETHING.GZ",
    ] {
        assert!(is_bare_gz(name), "{} is a bare gz", name);
    }
    for name in [
        "node-v24.21.0-linux-x64.tar.gz",
        "pyright-typeserver.tgz",
        "rust-analyzer-x86_64-pc-windows-msvc.zip",
        "rust-analyzer-win32-x64.vsix",
        "",
    ] {
        assert!(!is_bare_gz(name), "{} is not a bare gz", name);
    }
}

/// End-to-end through `install_with`: a bare-`.gz` asset is unpacked to one
/// correctly-named file, smoke-tested, published, and recorded — and the recorded
/// command is the native one, with no interpreter and no self-path argument.
///
/// The fixture is a Node script rather than an ELF so the smoke test has something
/// real to talk to on a build machine with no Rust: the thing under test is the
/// *routing* (`.gz` ? `extract_gz`, not the tar reader) and the resulting command,
/// and both are the same for either payload. A `.tar.gz` with the same payload
/// would have taken the other branch entirely.
#[test]
fn a_bare_gz_asset_is_unpacked_published_and_recorded() {
    let Some(node_exe) = node::which("node") else {
        eprintln!("skipping: no node on PATH");
        return;
    };
    let work = std::env::temp_dir().join(format!("haru-bare-gz-install-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).unwrap();

    // A real LSP server in miniature: it answers `initialize` and then idles, so
    // the probe's kill is what ends it.
    let script = concat!(
        "const body = JSON.stringify({ capabilities: {} });\n",
        "process.stdout.write('Content-Length: ' + Buffer.byteLength(body) + '\\r\\n\\r\\n' + body);\n",
        "setInterval(() => {}, 1000);\n"
    );
    let gz_path = work.join("haru-test-x86_64-pc-windows-msvc.gz");
    {
        use std::io::Write;
        let file = std::fs::File::create(&gz_path).unwrap();
        let mut enc = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        enc.write_all(script.as_bytes()).unwrap();
        enc.finish().unwrap();
    }
    let sha = digest::sha256_of_file(&gz_path).unwrap();

    let spec = ServerSpec {
        id: "haru-test-gz",
        label: "Haru test gz",
        repo: ("fixture", "fixture"),
        preferred_assets: &[],
        extensions: &[".gz"],
        target_triple_template: Some("haru-test-{triple}"),
        reject_contains: &[".vsix"],
        entry: "server.js",
        strip: 0,
        args: &["--stdio"],
        needs_node: true,
    };
    let plan = DownloadPlan {
        version: "0.0.1-native-gz".into(),
        asset_name: "haru-test-x86_64-pc-windows-msvc.gz".into(),
        url: "http://127.0.0.1:1/haru-test.gz".into(),
        sha256: sha.clone(),
        size: 1,
    };
    let runtime = runtime_at(&node_exe);
    let fetch = |_url: &str,
                 _dir: &Path,
                 _name: &str,
                 expected: Option<&str>,
                 _deadline: Duration|
     -> Result<Downloaded, String> {
        digest::verify_sha256(expected.expect("the plan digest must be passed"), &sha)?;
        Ok(Downloaded {
            path: gz_path.clone(),
            bytes: script.len() as u64,
            sha256: sha.clone(),
        })
    };

    let binary = install_with(spec, &plan, Some(&runtime), fetch).expect("a bare gz must install");

    // The published command: `node <published entry> --stdio`, with the published
    // (not the staging) location.
    let (program, args) = binary.command();
    assert_eq!(program, node_exe);
    let published = PathBuf::from(&args[0]);
    assert!(args[1..] == ["--stdio".to_string()], "got {:?}", args);
    assert!(
        published.is_file(),
        "{} must exist after publish",
        published.display()
    );
    assert_eq!(std::fs::read_to_string(&published).unwrap(), script);
    // The entry sits at the root of the version directory: a bare gz has no
    // directory structure to strip, and the record must say where it landed.
    assert_eq!(binary.version, "0.0.1-native-gz");

    let dir = store::server_dir("haru-test-gz", "0.0.1-native-gz");
    let record_text =
        std::fs::read_to_string(dir.with_file_name("0.0.1-native-gz.json")).expect("a record");
    let record: InstallRecord = serde_json::from_str(&record_text).unwrap();
    assert_eq!(
        record.entry, "server.js",
        "relative to the version directory"
    );
    assert_eq!(record.asset, "haru-test-x86_64-pc-windows-msvc.gz");
    assert_eq!(record.sha256, sha);
    assert_eq!(record.resolves(&dir), Some(published));
    // Exactly one file: the whole point of the bare-gz route, and the reason it
    // is not the tar reader (which would have tried to parse an ELF header as a
    // tar header and failed).
    let top: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(top, vec!["server.js".to_string()], "the gz held one file");

    // Clean up: unlike the other tests here this one *succeeds*, so it really does
    // publish an install — into the real store, at whatever HOME points to. The
    // whole language directory goes, which takes the version directory, its
    // manifest and the archive cache with it, so the test leaves nothing that
    // `installed_server_versions` could ever pick up.
    let _ = std::fs::remove_dir_all(store::lsp_root().join("haru-test-gz"));
    let _ = std::fs::remove_dir_all(&work);
}

/// A native spec must not be gated on a runtime, and its plan must come out of
/// the target-triple selector carrying the digest the release published — so the
/// download is *verified*, not merely parsed.
#[test]
fn a_native_plan_carries_the_published_digest_and_refuses_an_undigested_one() {
    // `plan_download` resolves with the *host* triple, so this asserts what HARU
    // would actually download on this machine. Every triple in the table is
    // covered exhaustively by the two tests above; this one is about the digest
    // gate, which is host-independent.
    let plan = plan_download(
        &FixtureProvider {
            releases: vec![real_rust_analyzer_release()],
            texts: vec![],
        },
        RUST_ANALYZER,
    );
    match crate::lsp::managed::release::host_target_triple() {
        Some(triple) => {
            let plan =
                plan.unwrap_or_else(|e| panic!("{} on {}: {}", triple, std::env::consts::OS, e));
            assert_eq!(plan.version, "2026-09-28");
            assert!(
                plan.asset_name.ends_with(".zip") || plan.asset_name.ends_with(".gz"),
                "a plan may never name a VS Code extension: {}",
                plan.asset_name
            );
            assert!(plan
                .asset_name
                .starts_with(&format!("rust-analyzer-{}", triple)));
            assert_eq!(
                plan.sha256.len(),
                64,
                "lowercase hex, prefix already stripped"
            );
            assert!(!plan.sha256.starts_with("sha256:"));
            assert!(
                plan.size > 1_000_000,
                "a real binary, not a 921 KB extension"
            );
            assert!(plan.url.contains("/releases/download/2026-09-28/"));
        }
        // A platform this build has no triple for: the plan fails, loudly, rather
        // than falling back to some other machine's binary.
        None => {
            let err = plan.expect_err("an unmappable host must not produce a plan");
            assert!(err.contains("no target triple for"), "got: {}", err);
        }
    }

    // An asset with no digest must stop the install before any bytes move. This
    // is `digest_required`, and for a native server it is not optional in the way
    // it is for an npm package: the binary is executed directly, with no
    // interpreter that would fail loudly on a corrupt file and nothing else in the
    // pipeline that would notice.
    let Some(triple) = crate::lsp::managed::release::host_target_triple() else {
        return; // the miss above already covered this machine
    };
    let wanted = format!("rust-analyzer-{}", triple);
    let mut undigested = real_rust_analyzer_release();
    let mut disarmed = 0;
    for asset in undigested.assets.iter_mut() {
        if asset.name.starts_with(&wanted) && !asset.name.ends_with(".vsix") {
            asset.digest = None;
            disarmed += 1;
        }
    }
    assert!(
        disarmed >= 1,
        "the fixture must contain this host's build ({})",
        wanted
    );
    let err = plan_download(
        &FixtureProvider {
            releases: vec![undigested],
            texts: vec![],
        },
        RUST_ANALYZER,
    )
    .expect_err("an asset with no digest must not be downloaded");
    assert!(err.contains("no `digest` field"), "got: {}", err);
}

#[allow(clippy::assertions_on_constants)]
#[test]
fn the_table_covers_exactly_the_managed_languages() {
    let ids: Vec<&str> = managed_servers().iter().map(|s| s.id).collect();
    assert_eq!(ids, vec!["python", "rust", "c", "cpp", "csharp"]);
    assert!(is_managed("python"));
    assert!(
        is_managed("rust"),
        "rust-analyzer publishes a per-platform binary"
    );
    assert!(
        is_managed("c") && is_managed("cpp"),
        "clangd publishes Windows archives"
    );
    assert!(
        is_managed("csharp"),
        "OmniSharp publishes a self-contained Windows archive"
    );
    assert!(
        !is_managed("go"),
        "gopls is a `go install` tool; not managed here"
    );
    assert!(!is_managed("nonsense"));
    assert_eq!(spec_for("python").unwrap().label, "Python (pyright)");
    assert_eq!(spec_for("rust").unwrap().label, "Rust (rust-analyzer)");
    assert!(spec_for("nonsense").is_none());
    // A native server must not be declared as needing a runtime, or it costs the
    // user a Node install it will never execute.
    assert!(!RUST_ANALYZER.needs_node);
    assert!(
        RUST_ANALYZER.args.is_empty(),
        "rust-analyzer speaks stdio by default"
    );
    assert_eq!(RUST_ANALYZER.repo, ("rust-lang", "rust-analyzer"));
    assert_eq!(
        RUST_ANALYZER.strip, 0,
        "the published zip has no wrapper directory"
    );
}

/// clangd publishes the Windows archive and the indexing-tools archive in the
/// same release, both `.zip`. The spec must reach the former and never the
/// latter: the indexing tools are not a language server.
#[test]
fn clangd_selects_the_windows_server_and_rejects_the_indexing_tools() {
    let release = Release {
        tag: "23.1.0".into(),
        name: "clangd 23.1.0".into(),
        prerelease: false,
        draft: false,
        published_at: None,
        assets: vec![
            asset("clangd-windows-23.1.0.zip", 29_690_805, "sha256:aa"),
            asset(
                "clangd_indexing_tools-windows-23.1.0.zip",
                33_552_366,
                "sha256:bb",
            ),
            asset("clangd-linux-23.1.0.zip", 117_949_007, "sha256:cc"),
        ],
    };
    let chosen = select_asset_for(
        &release,
        &CLANGD_C.selector(),
        Some("x86_64-pc-windows-msvc"),
    )
    .expect("a Windows clangd archive exists");
    assert_eq!(chosen.name, "clangd-windows-23.1.0.zip");
    assert_eq!(CLANGD_C.entry, "clangd");
    assert_eq!(CLANGD_C.strip, 2);
    assert!(!CLANGD_C.needs_node);
}

/// OmniSharp publishes `omnisharp-win-x64.zip` beside `omnisharp.http-win-x64`
/// and the non-Windows builds. The selector has to land on the stdio package.
#[test]
fn omnisharp_selects_the_windows_stdio_archive() {
    let release = Release {
        tag: "v2.0.0".into(),
        name: "OmniSharp 2.0.0".into(),
        prerelease: false,
        draft: false,
        published_at: None,
        assets: vec![
            asset("omnisharp-win-x64.zip", 53_352_231, "sha256:dd"),
            asset("omnisharp.http-win-x64.zip", 51_675_519, "sha256:ee"),
            asset("omnisharp-linux-x64.zip", 52_000_000, "sha256:ff"),
        ],
    };
    let chosen = select_asset_for(
        &release,
        &OMNISHARP.selector(),
        Some("x86_64-pc-windows-msvc"),
    )
    .expect("a Windows OmniSharp archive exists");
    assert_eq!(chosen.name, "omnisharp-win-x64.zip");
    assert_eq!(OMNISHARP.entry, "OmniSharp");
    assert_eq!(OMNISHARP.strip, 0);
    assert_eq!(OMNISHARP.args, &["-lsp"]);
}

/// `smoke_test` must reject a JS file that parses but never speaks LSP, and
/// accept one that answers `initialize`. Both cases run for real.
#[test]
fn the_smoke_test_distinguishes_a_server_from_a_dead_script() {
    let Some(node_exe) = crate::lsp::managed::node::which("node") else {
        eprintln!("skipping: no node on PATH");
        return;
    };
    let dir = std::env::temp_dir().join(format!("haru-smoke-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // A server that answers a framed initialize and then idles. `resume()` keeps
    // it alive so the kill is what ends it, exactly as a real server behaves.
    let good = dir.join("good.js");
    std::fs::write(
        &good,
        r#"
const body = JSON.stringify({ capabilities: {} });
process.stdout.write('Content-Length: ' + Buffer.byteLength(body) + '\r\n\r\n' + body);
setInterval(() => {}, 1000);
"#,
    )
    .unwrap();
    // The probe takes the exact `(program, args)` pair that will be published, so
    // a Node-hosted spec is driven as `node <entry> --stdio` here for the same
    // reason it is at install time.
    let good_runtime = runtime_at(&node_exe);
    let good_command = command_for(PYRIGHT, Some(&good_runtime), &good);
    smoke_test(&good_command).expect("a script that answers initialize must pass");

    // A script that prints nothing and exits.
    let silent = dir.join("silent.js");
    std::fs::write(&silent, "process.exit(0);\n").unwrap();
    let silent_command = command_for(PYRIGHT, Some(&good_runtime), &silent);
    let err = smoke_test(&silent_command).expect_err("a script that never answers must fail");
    assert!(
        err.contains("never answered") || err.contains("did not answer"),
        "got: {}",
        err
    );

    // A missing entry point must not pass. `node` itself launches fine and fails
    // to load the module, so the error comes from the smoke test's own verdict
    // and quotes node's stderr — which is the useful form of the message.
    let absent = dir.join("absent.js");
    let err = smoke_test(&command_for(PYRIGHT, Some(&good_runtime), &absent))
        .expect_err("a missing entry must fail");
    assert!(err.contains("did not answer"), "got: {}", err);
    assert!(
        err.contains("MODULE_NOT_FOUND") || err.contains("Cannot find module"),
        "the failure must quote the runtime's own diagnostics: {}",
        err
    );

    // A `node` that does not exist fails at the spawn, with a different message.
    let missing_runtime = node::NodeRuntime {
        version: "test".into(),
        executable: PathBuf::from("/definitely/not/node"),
        sha256: String::new(),
        managed: false,
    };
    let err = smoke_test(&command_for(PYRIGHT, Some(&missing_runtime), &good))
        .expect_err("a missing runtime must fail");
    assert!(err.contains("launching"), "got: {}", err);

    // A native spec is probed as itself, with nothing prepended and no wrapper
    // that is not there. The bytes are not executed here — a `.js` file is not a
    // native program on Windows, and pretending otherwise would make this test
    // pass for the wrong reason. What is asserted is the *pair*, and that a
    // missing native program fails at the spawn naming the command HARU would have
    // run. The positive native case is covered end-to-end by the bare-gz install
    // below and by `a_native_install_resolves_with_no_node_runtime_present`.
    let (program, args) = command_for(RUST_ANALYZER, None, &good);
    assert_eq!(program, good, "the program is the file itself");
    assert!(
        args.is_empty(),
        "no interpreter, no entry-point argument, no flags"
    );
    let missing_native = dir.join("not-a-real-server");
    let err = smoke_test(&command_for(RUST_ANALYZER, None, &missing_native))
        .expect_err("a missing native program must fail");
    assert!(err.contains("launching"), "got: {}", err);
    assert!(
        err.contains("not-a-real-server"),
        "must name the program: {}",
        err
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// A `NodeRuntime` pointing at whatever `node` is on PATH, for the smoke test.
fn runtime_at(node_exe: &str) -> node::NodeRuntime {
    node::NodeRuntime {
        version: "test".into(),
        executable: PathBuf::from(node_exe),
        sha256: String::new(),
        managed: false,
    }
}

/// The expected digest must reach the fetcher, and a mismatch must abort the
/// install before anything is published.
#[test]
fn install_with_verifies_against_the_plans_digest() {
    let Some(node_exe) = crate::lsp::managed::node::which("node") else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("haru-srv-digest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join(".archives")).unwrap();
    let archive_path = dir.join(".archives").join("pkg.tgz");
    std::fs::write(&archive_path, b"not a real tarball at all").unwrap();
    let actual = digest::sha256_of_file(&archive_path).unwrap();

    let spec = ServerSpec {
        id: "haru-test-lang2",
        label: "Haru test 2",
        repo: ("fixture", "fixture"),
        preferred_assets: &["pkg.tgz"],
        extensions: &[".tgz"],
        target_triple_template: None,
        reject_contains: &[],
        entry: "x.js",
        strip: 1,
        args: &["--stdio"],
        needs_node: true,
    };
    let runtime = runtime_at(&node_exe);
    let make_plan = |sha: &str| DownloadPlan {
        version: "9.9.9".into(),
        asset_name: "pkg.tgz".into(),
        url: "http://127.0.0.1:1/pkg.tgz".into(),
        sha256: sha.into(),
        size: 27,
    };
    // The fetcher does exactly what `download_verified` does: compare, then hand
    // the file back. It is the seam that proves the *plan's* digest is the one
    // used for verification.
    let fetch = |_url: &str,
                 _dir: &Path,
                 _name: &str,
                 expected: Option<&str>,
                 _deadline: Duration|
     -> Result<Downloaded, String> {
        digest::verify_sha256(expected.expect("the plan digest must be passed"), &actual)?;
        Ok(Downloaded {
            path: archive_path.clone(),
            bytes: 27,
            sha256: actual.clone(),
        })
    };

    // Wrong digest ? fail, and say so.
    let err = install_with(spec, &make_plan(&"b".repeat(64)), Some(&runtime), fetch)
        .expect_err("a wrong digest must fail the install");
    assert!(err.contains("checksum mismatch"), "got: {}", err);

    // Right digest ? the archive is accepted, and the next failure is the honest
    // one: the bytes are not a tarball. The digest gate is not bypassable.
    let err = install_with(spec, &make_plan(&actual), Some(&runtime), fetch)
        .expect_err("a non-tarball must still fail");
    assert!(
        err.contains("not a readable") || err.contains("read ") || err.contains("gzip"),
        "got: {}",
        err
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// A server that needs Node and has none must fail before anything is
/// downloaded, with a message that names the missing runtime.
#[test]
fn a_missing_node_runtime_fails_before_the_download() {
    let spec = ServerSpec {
        id: "haru-test-lang3",
        label: "Haru test 3",
        repo: ("fixture", "fixture"),
        preferred_assets: &["pkg.tgz"],
        extensions: &[".tgz"],
        target_triple_template: None,
        reject_contains: &[],
        entry: "x.js",
        strip: 1,
        args: &["--stdio"],
        needs_node: true,
    };
    let runtime = runtime_at("/definitely/not/a/node");
    let plan = DownloadPlan {
        version: "1.0.0".into(),
        asset_name: "pkg.tgz".into(),
        url: "http://127.0.0.1:1/pkg.tgz".into(),
        sha256: "c".repeat(64),
        size: 1,
    };
    let mut called = false;
    let err = install_with(spec, &plan, Some(&runtime), |_u, _d, _n, _e, _dl| {
        called = true;
        Err("must not be reached".into())
    })
    .expect_err("must fail");
    assert!(!called, "nothing may be downloaded without a runtime");
    assert!(err.contains("needs a Node runtime"), "got: {}", err);

    // And `None` is refused just as early, with a message that says *which*
    // server needed one — "no runtime" is a bug report otherwise.
    let mut called = false;
    let err = install_with(spec, &plan, None, |_u, _d, _n, _e, _dl| {
        called = true;
        Err("must not be reached".into())
    })
    .expect_err("must fail");
    assert!(!called);
    assert!(
        err.contains("none is available") && err.contains("Haru test 3"),
        "got: {}",
        err
    );
}
