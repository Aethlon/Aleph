//! Tests for the install store: path-component safety and eviction arithmetic.
//!
//! Split out from `store.rs` so the store itself stays about the store. These
//! are pure functions — nothing here touches the network or a real `~/.haru`.

use super::*;
use crate::lsp::managed::release::compare_versions;

fn v(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// A name that arrives from a release tag or a language id becomes a path
/// component, so it must not be able to carry a separator.
#[test]
fn path_components_cannot_traverse() {
    assert_eq!(sanitize_version("1.1.414"), "1.1.414");
    assert_eq!(sanitize_version("v24.21.0"), "24.21.0");
    assert_eq!(sanitize_version(".."), "unknown");
    assert_eq!(sanitize_version("../../etc"), "etc");
    assert_eq!(sanitize_component("python"), "python");
    assert_eq!(sanitize_component("..\\..\\Windows"), "Windows");
    assert_eq!(sanitize_component(""), "unknown");
    assert_eq!(sanitize_component("..."), "unknown");
    assert_eq!(sanitize_component("con"), "con"); // legal as a name; archive.rs rejects the write
    assert_eq!(sanitize_component(&"a".repeat(200)).len(), 64);
    // Nothing sanitized can produce a path that leaves the root.
    for hostile in ["../x", "..\\x", "/x", "a/../../b", "C:/x"] {
        let dir = server_dir(hostile, hostile);
        assert!(
            dir.starts_with(lsp_root()),
            "{} escaped the root to {}",
            hostile,
            dir.display()
        );
    }
}

#[test]
fn layouts_are_rooted_under_the_haru_lsp_directory() {
    let root = lsp_root();
    assert!(
        root.ends_with(Path::new(".haru").join("lsp")),
        "got {}",
        root.display()
    );
    assert!(node_dir("v24.21.0").starts_with(root.join("node")));
    assert!(server_dir("python", "1.1.414").ends_with(Path::new("python").join("1.1.414")));
}

/// The headline property of the store.
#[test]
fn eviction_never_removes_the_in_use_version() {
    let installed = v(&["1.1.410", "1.1.412", "1.1.413", "1.1.414"]);
    for in_use in ["1.1.410", "1.1.414", "1.1.99", "0.0.1"] {
        let plan = eviction_plan(&installed, Some(in_use), KEEP_VERSIONS);
        assert!(
            !plan.iter().any(|x| x == in_use),
            "evicted the in-use version {}: {:?}",
            in_use,
            plan
        );
    }
}

#[test]
fn eviction_keeps_the_newest_and_drops_the_rest_oldest_first() {
    let plan = eviction_plan(
        &v(&["1.1.410", "1.1.412", "1.1.413", "1.1.414"]),
        None,
        KEEP_VERSIONS,
    );
    assert_eq!(plan, v(&["1.1.410", "1.1.412"]), "oldest goes first");
}

/// With an old version running and the cap at two, three survive: the newest two
/// plus the one in use. That is the correct outcome — the alternative is
/// deleting a running server's files out from under it.
#[test]
fn a_running_old_version_is_kept_even_beyond_the_cap() {
    let plan = eviction_plan(&v(&["1.1.410", "1.1.414"]), Some("1.1.410"), KEEP_VERSIONS);
    assert!(plan.is_empty(), "nothing to evict, got {:?}", plan);
    // The cap's two slots go to the newest two, and `in_use` is a *third*
    // protected version, so the middle one is not what gets freed.
    let plan = eviction_plan(
        &v(&["1.1.410", "1.1.412", "1.1.414"]),
        Some("1.1.410"),
        KEEP_VERSIONS,
    );
    assert!(plan.is_empty(), "all three are protected, got {:?}", plan);
    // A fourth version is what finally goes, and the running one is not it.
    let plan = eviction_plan(
        &v(&["1.1.408", "1.1.410", "1.1.412", "1.1.414"]),
        Some("1.1.410"),
        KEEP_VERSIONS,
    );
    assert_eq!(
        plan,
        v(&["1.1.408"]),
        "the oldest goes; the running one stays"
    );
}

#[test]
fn eviction_degenerates_correctly() {
    assert!(eviction_plan(&[], None, KEEP_VERSIONS).is_empty());
    assert!(eviction_plan(&v(&["1.0.0"]), None, KEEP_VERSIONS).is_empty());
    // keep = 0 still protects the newest, or nothing would ever be usable.
    assert_eq!(
        eviction_plan(&v(&["1.0.0", "2.0.0"]), None, 0),
        v(&["1.0.0"])
    );
    // An in-use version that is not installed is a no-op, not a crash.
    assert!(eviction_plan(&v(&["1.0.0"]), Some("9.9.9"), KEEP_VERSIONS).is_empty());
}

#[test]
fn eviction_uses_numeric_ordering_not_string_order() {
    // Lexicographically "1.1.9" > "1.1.414", which would keep the wrong one.
    let plan = eviction_plan(&v(&["1.1.9", "1.1.414"]), None, KEEP_VERSIONS);
    assert!(plan.is_empty(), "both fit under the cap: {:?}", plan);
    let plan = eviction_plan(&v(&["1.1.9", "1.1.414", "1.1.100"]), None, KEEP_VERSIONS);
    assert_eq!(plan, v(&["1.1.9"]), "1.1.9 is genuinely the oldest");
    assert_eq!(
        compare_versions("1.1.414", "1.1.9"),
        std::cmp::Ordering::Greater
    );
}

/// A manifest whose entry file is gone is not an install.
#[test]
fn a_record_resolves_only_to_a_file_that_exists() {
    let dir = std::env::temp_dir().join(format!("haru-record-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("package")).unwrap();

    let record = InstallRecord {
        version: "1.1.414".into(),
        sha256: "a".repeat(64),
        entry: "package/pyright-typeserver.js".into(),
        asset: "pyright-typeserver.tgz".into(),
        installed_at: 0,
    };
    assert_eq!(record.resolves(&dir), None, "the entry does not exist yet");
    std::fs::write(dir.join("package/pyright-typeserver.js"), b"//").unwrap();
    assert_eq!(
        record.resolves(&dir),
        Some(dir.join("package/pyright-typeserver.js"))
    );

    // A record that names a directory is not an entry point.
    std::fs::create_dir_all(dir.join("package/dist")).unwrap();
    let dir_entry = InstallRecord {
        entry: "package/dist".into(),
        ..record
    };
    assert_eq!(dir_entry.resolves(&dir), None);
    let _ = std::fs::remove_dir_all(&dir);
}

/// The manifest round-trips and, written into a real layout, makes the version
/// discoverable — and a staged directory stays invisible.
#[test]
fn enumeration_needs_a_manifest_and_ignores_staging_directories() {
    let base = std::env::temp_dir().join(format!("haru-enum-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).unwrap();

    // No manifest ? not an install.
    std::fs::create_dir_all(base.join("1.1.413")).unwrap();
    // Manifest ? an install, and its entry must resolve to be trusted later.
    let good = base.join("1.1.414");
    std::fs::create_dir_all(&good).unwrap();
    std::fs::write(good.join("entry.js"), b"//").unwrap();
    write_record(
        &good,
        &InstallRecord {
            version: "1.1.414".into(),
            sha256: "b".repeat(64),
            entry: "entry.js".into(),
            asset: "pkg.tgz".into(),
            installed_at: 1,
        },
    )
    .unwrap();
    // A staging directory with a manifest is still invisible.
    let staged = base.join(format!("{}1.1.415", TMP_PREFIX));
    std::fs::create_dir_all(&staged).unwrap();
    std::fs::write(staged.join("entry.js"), b"//").unwrap();
    write_record(
        &staged,
        &InstallRecord {
            version: "1.1.415".into(),
            sha256: "c".repeat(64),
            entry: "entry.js".into(),
            asset: "pkg.tgz".into(),
            installed_at: 2,
        },
    )
    .unwrap();
    // A malformed manifest is skipped rather than panicking.
    std::fs::create_dir_all(base.join("1.1.412")).unwrap();
    std::fs::write(base.join("1.1.412.json"), b"{ not json").unwrap();

    // Driven through the real reader rather than a copy of its logic — the copy
    // is exactly what a `with_extension` bug would have survived.
    let found: Vec<String> = list_versions_in(&base)
        .into_iter()
        .map(|i| i.version)
        .collect();
    assert_eq!(found, v(&["1.1.414"]));

    // The manifest is a sibling `<version>.json`, never inside the version
    // directory. The whole file name is suffixed: `with_extension` would turn
    // `1.1.414` into `1.1.json`, colliding every version of a server onto one
    // file.
    assert!(
        record_path_for(&good).is_file(),
        "manifest must sit beside the install"
    );
    assert_eq!(record_path_for(&good), base.join("1.1.414.json"));
    assert!(
        !good.join("1.1.414.json").exists(),
        "the manifest must not be inside the install"
    );
    // A version with no dots still gets a clean sibling name.
    let simple = base.join("24");
    assert_eq!(record_path_for(&simple), base.join("24.json"));
    let _ = std::fs::remove_dir_all(&base);
}

/// `retire_from` removes the directories the plan selects and leaves the rest
/// alone. Exercised against a real temp tree so the filesystem behaviour (a
/// manifest outside the directory being removed too) is covered.
#[test]
fn retiring_removes_the_planned_versions_only() {
    let base = std::env::temp_dir().join(format!("haru-retire-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let versions = ["1.1.410", "1.1.412", "1.1.413", "1.1.414"];
    for version in versions {
        let dir = base.join(version);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("entry.js"), b"//").unwrap();
        write_record(
            &dir,
            &InstallRecord {
                version: version.into(),
                sha256: "d".repeat(64),
                entry: "entry.js".into(),
                asset: "pkg.tgz".into(),
                installed_at: 0,
            },
        )
        .unwrap();
    }

    let mut installed: Vec<Installed> = versions
        .iter()
        .map(|version| {
            let dir = base.join(version);
            Installed {
                version: version.to_string(),
                dir: dir.clone(),
                record: InstallRecord {
                    version: version.to_string(),
                    sha256: "d".repeat(64),
                    entry: "entry.js".into(),
                    asset: "pkg.tgz".into(),
                    installed_at: 0,
                },
            }
        })
        .collect();
    installed.sort_by(|a, b| compare_versions(&b.version, &a.version));

    // Nothing in use ? the two oldest go, with their manifests.
    let removed = retire_from(installed.clone(), None);
    assert_eq!(removed, v(&["1.1.410", "1.1.412"]));
    assert!(!base.join("1.1.410").exists());
    assert!(
        !base.join("1.1.410.json").exists(),
        "the manifest must go with the directory"
    );
    assert!(base.join("1.1.413").exists());
    assert!(base.join("1.1.414").exists());

    // 1.1.413 is now in use ? it survives even though the cap is two.
    let removed = retire_from(installed.clone(), Some("1.1.413"));
    assert!(
        removed.is_empty(),
        "nothing left to evict, got {:?}",
        removed
    );
    assert!(base.join("1.1.413").exists());

    // With only the in-use version left, retiring it is still refused.
    let only_old = vec![installed[3].clone()];
    assert!(retire_from(only_old, Some("1.1.410")).is_empty());
    let _ = std::fs::remove_dir_all(&base);
}

/// The install lock is exclusive and reentrant-free: a nested acquisition would
/// deadlock, so the guarantee tested here is simply that two threads serialise.
#[test]
fn the_install_lock_serialises_callers() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    static ACTIVE: AtomicUsize = AtomicUsize::new(0);
    let overlaps = Arc::new(AtomicUsize::new(0));
    let mut handles = Vec::new();
    for _ in 0..4 {
        let overlaps = overlaps.clone();
        handles.push(std::thread::spawn(move || {
            with_install_lock(|| {
                if ACTIVE.fetch_add(1, Ordering::SeqCst) > 0 {
                    overlaps.fetch_add(1, Ordering::SeqCst);
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
                ACTIVE.fetch_sub(1, Ordering::SeqCst);
            });
        }));
    }
    for h in handles {
        h.join().unwrap();
    }
    assert_eq!(
        overlaps.load(Ordering::SeqCst),
        0,
        "two installs overlapped"
    );
}
