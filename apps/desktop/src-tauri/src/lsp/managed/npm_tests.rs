//! The private-npm resolution table, and the invariants that keep it from
//! drifting into "installs fine, spawns nothing".

use super::{
    entry_path, installed_major_version, languages_for_package, manifest_engine_min_for_shim,
    npm_prefix, package_dir, parse_engine_min, readable_tsserver, source_for, typescript_lib,
    PrivateNpmSource, SOURCES, TYPESCRIPT_SERVER_MIN_NODE,
};
use crate::lsp::install::builtin_recipes;
use std::collections::HashMap;
use std::path::Path;

/// Every npm recipe has a private source naming the same package - except
/// `python`, which is excluded for a stated reason (see
/// `python_is_left_to_the_managed_pyright_download`).
///
/// These are two tables answering the same question from opposite ends - what to
/// run globally, and what to run privately - so they have to agree. If they do
/// not, the manifest tells the user one thing and the Install button does
/// another, which is the shape of the original bug.
#[test]
fn every_npm_recipe_has_a_private_source_naming_the_same_package() {
    let mut checked = 0;
    for recipe in builtin_recipes() {
        if recipe.manager != "npm" || recipe.id == "python" {
            continue;
        }
        let source = source_for(&recipe.id)
            .unwrap_or_else(|| panic!("no private npm source for '{}'", recipe.id));
        let packages: Vec<String> = recipe
            .command
            .iter()
            .skip_while(|a| *a != "install")
            .skip(2)
            .cloned()
            .collect();
        assert!(
            packages.contains(&source.package),
            "'{}' installs {packages:?} globally but privately installs '{}'",
            recipe.id,
            source.package
        );
        checked += 1;
    }
    assert!(checked >= 10, "only {} npm recipes were checked", checked);
}

/// The manifest and the resolver cannot disagree, because the manifest reads its
/// `privateNpm` straight from this table. Asserted anyway: the moment someone
/// hand-writes the manifest field instead of deriving it, this is the test that
/// notices.
#[test]
fn every_manifest_row_that_claims_private_npm_has_a_table_entry() {
    let mut claimed = 0;
    for row in crate::lsp_support::language_support_manifest() {
        let Some(declared) = &row.private_npm else {
            continue;
        };
        let resolved = source_for(&row.language_id).unwrap_or_else(|| {
            panic!(
                "'{}' claims a private package but has no entry",
                row.language_id
            )
        });
        assert_eq!(
            resolved.package, declared.package,
            "'{}' package drifted",
            row.language_id
        );
        assert_eq!(
            resolved.entry, declared.entry,
            "'{}' entry drifted",
            row.language_id
        );
        claimed += 1;
    }
    assert!(
        claimed >= 12,
        "only {} manifest rows advertise a private install",
        claimed
    );
}

/// The exact table, pinned. A package rename or a `bin` change upstream has to be
/// a deliberate edit here with an `npm view <pkg> bin --json` behind it, not a
/// silent breakage.
#[test]
fn the_package_to_entry_table_is_the_published_one() {
    let expected: HashMap<&str, (&str, &str)> = [
        ("typescript", ("typescript-language-server", "lib/cli.mjs")),
        ("javascript", ("typescript-language-server", "lib/cli.mjs")),
        ("sql", ("sql-language-server", "npm_bin/cli.js")),
        (
            "json",
            (
                "vscode-langservers-extracted",
                "bin/vscode-json-language-server",
            ),
        ),
        (
            "html",
            (
                "vscode-langservers-extracted",
                "bin/vscode-html-language-server",
            ),
        ),
        (
            "css",
            (
                "vscode-langservers-extracted",
                "bin/vscode-css-language-server",
            ),
        ),
        (
            "eslint",
            (
                "vscode-langservers-extracted",
                "bin/vscode-eslint-language-server",
            ),
        ),
        (
            "markdown",
            (
                "vscode-langservers-extracted",
                "bin/vscode-markdown-language-server",
            ),
        ),
        ("yaml", ("yaml-language-server", "bin/yaml-language-server")),
        ("php", ("intelephense", "lib/intelephense.js")),
        (
            "vue",
            ("@vue/language-server", "bin/vue-language-server.js"),
        ),
        ("svelte", ("svelte-language-server", "bin/server.js")),
        ("shellscript", ("bash-language-server", "out/cli.js")),
    ]
    .into_iter()
    .collect();

    let actual: HashMap<String, PrivateNpmSource> = SOURCES
        .iter()
        .filter_map(|(id, ..)| source_for(id).map(|s| ((*id).to_string(), s)))
        .collect();
    assert_eq!(
        actual.len(),
        expected.len(),
        "the table gained or lost a language"
    );

    for (id, (package, entry)) in expected {
        let source = actual
            .get(id)
            .unwrap_or_else(|| panic!("no private source for '{}'", id));
        assert_eq!(source.package, package, "'{}' package", id);
        assert_eq!(source.entry, entry, "'{}' entry", id);
    }
}

/// The workspace compiler is what `tsserver.path` must point at: a project's
/// own TypeScript version is the one its language features should reflect.
#[test]
fn a_workspace_typescript_install_is_preferred_over_the_private_one() {
    let dir = std::env::temp_dir().join(format!("haru-ts-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let lib = dir.join("node_modules").join("typescript").join("lib");
    std::fs::create_dir_all(&lib).expect("mkdir");
    let tsserver = lib.join("tsserver.js");
    std::fs::write(&tsserver, "// tsserver").expect("write");
    assert_eq!(
        typescript_lib(Some(&dir.to_string_lossy())),
        Some(tsserver),
        "workspace TypeScript must win over HARU's private copy"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// `python` is left out on purpose.
///
/// It has a *managed* pyright install, and `resolve_with` reads the `managed`
/// record before the managed path - so a private record for python would shadow
/// the verified download and permanently switch off its detached upgrade.
#[test]
fn python_is_left_to_the_managed_pyright_download() {
    assert!(
        source_for("python").is_none(),
        "python must not get a private record"
    );
    assert!(
        crate::lsp::managed::server::spec_for("python").is_some(),
        "python is expected to keep its managed server"
    );
}

/// Entry paths are joined onto the private prefix, so they must be relative and
/// must not climb out of it. A `..` or a drive letter here would put an arbitrary
/// path into `~/.haru/lsp.json`, which `configured_command` then spawns.
#[test]
fn entry_paths_cannot_escape_the_private_prefix() {
    for (id, package, entry, _) in SOURCES {
        assert!(
            !entry.contains(".."),
            "'{}' entry climbs out: {}",
            id,
            entry
        );
        assert!(
            !entry.contains('\\'),
            "'{}' entry is not a /-separated relative path: {}",
            id,
            entry
        );
        assert!(
            Path::new(entry).is_relative(),
            "'{}' entry is absolute: {}",
            id,
            entry
        );
        assert!(
            !package.contains(".."),
            "'{}' package climbs out: {}",
            id,
            package
        );
    }
}

/// The prefix lives inside the managed tree, and a scoped package keeps its
/// scope directory rather than being flattened.
#[test]
fn the_prefix_is_under_the_managed_root_and_scopes_survive() {
    let root = crate::lsp::managed::store::lsp_root();
    assert!(
        npm_prefix().starts_with(&root),
        "{} is outside {}",
        npm_prefix().display(),
        root.display()
    );
    let vue = source_for("vue").expect("vue");
    let dir = package_dir(&vue.package);
    assert!(
        dir.starts_with(npm_prefix().join("node_modules")),
        "the package is not inside the prefix: {}",
        dir.display()
    );
    assert!(
        dir.ends_with("language-server"),
        "the @vue scope was lost: {}",
        dir.display()
    );
    assert!(
        entry_path(&vue).starts_with(&dir),
        "the entry escapes its own package: {}",
        entry_path(&vue).display()
    );
}

/// The languages that are *not* in the table are not npm-delivered, so asking for
/// a private install of one is an error rather than a silent no-op.
#[test]
fn a_language_with_no_private_package_resolves_to_nothing() {
    for id in [
        "rust",
        "go",
        "ruby",
        "java",
        "csharp",
        "dart",
        "kotlin",
        "powershell",
    ] {
        assert!(
            source_for(id).is_none(),
            "'{}' must not claim an npm package",
            id
        );
    }
}

/// typescript-language-server declares no dependencies and no peer dependencies,
/// but resolves tsserver by name at runtime, so the compiler has to be installed
/// next to it in the same `node_modules`.
#[test]
fn typescript_brings_its_own_compiler() {
    for id in ["typescript", "javascript"] {
        let source = source_for(id).unwrap_or_else(|| panic!("no source for '{}'", id));
        assert!(
            source.companions.contains(&"typescript@5.9.3".to_string()),
            "'{}' must install typescript@5.9.3 alongside the server (7.x has no tsserver.js)",
            id
        );
    }
    // And nobody else drags a compiler in behind it.
    for (id, ..) in SOURCES {
        let source = source_for(id).unwrap();
        if *id == "typescript" || *id == "javascript" {
            continue;
        }
        assert!(
            source.companions.is_empty(),
            "'{}' has unexplained companions",
            id
        );
    }
}

/// One package is one install, but one *record per language*.
///
/// `install_language` installs a package once and the private prefix is shared.
/// Recording only the language that triggered the install is what left a sibling
/// unable to resolve the binary it had just paid for — and, because the
/// auto-install latch is keyed on the package, unable to ever ask again.
#[test]
fn a_shared_package_names_every_language_it_serves() {
    let mut ts = languages_for_package("typescript-language-server");
    ts.sort_unstable();
    assert_eq!(
        ts,
        vec!["javascript", "typescript"],
        "the TS server serves both languages from one package"
    );

    // The bundle publishes five servers, so one install must record all five.
    let mut bundle = languages_for_package("vscode-langservers-extracted");
    bundle.sort_unstable();
    assert_eq!(
        bundle,
        vec!["css", "eslint", "html", "json", "markdown"],
        "the vscode server bundle serves five languages"
    );

    assert_eq!(languages_for_package("intelephense"), vec!["php"]);
    for (id, package, ..) in SOURCES {
        assert!(
            languages_for_package(package).contains(id),
            "'{}' is not in its own package's language list",
            id
        );
    }
}

/// The five bundle servers share a package but not an entry point. Recording the
/// triggering language's entry under all five names would run the JSON server for
/// `.css`, which analyses nothing useful and reports the wrong diagnostics.
#[test]
fn a_shared_package_has_a_distinct_entry_point_per_language() {
    let json = source_for("json").expect("json");
    let css = source_for("css").expect("css");
    assert_eq!(json.package, css.package, "the bundle is one package");
    assert_ne!(
        json.entry, css.entry,
        "each language has its own executable inside the bundle"
    );
    assert!(
        entry_path(&json).ends_with("bin/vscode-json-language-server"),
        "json resolves to its own entry: {}",
        entry_path(&json).display()
    );
    assert!(
        entry_path(&css).ends_with("bin/vscode-css-language-server"),
        "css resolves to its own entry: {}",
        entry_path(&css).display()
    );

    // `typescript` and `javascript` really do share one entry, which is why the
    // per-language loop must not assume distinct ones.
    let ts = source_for("typescript").expect("typescript");
    let js = source_for("javascript").expect("javascript");
    assert_eq!(ts.package, js.package);
    assert_eq!(ts.entry, js.entry);
}

/// The private prefix is a shared npm tree, not a TypeScript-only one: the
/// `vscode-langservers-extracted` bundle declares `typescript: ^4.0.5`, so a
/// perfectly valid `lib/tsserver.js` can belong to a 4.x compiler. The manifest
/// is the only thing that tells 4.9 from 5.9, which is why the major version is
/// read rather than assumed.
#[test]
fn an_installed_compiler_reports_its_own_major_version() {
    let root = std::env::temp_dir().join(format!("haru-ts-major-{}", std::process::id()));
    let dir = root.join("typescript");
    std::fs::create_dir_all(dir.join("lib")).expect("create fixture");
    std::fs::write(dir.join("lib").join("tsserver.js"), "").expect("write tsserver");
    assert!(
        readable_tsserver(&dir).is_some(),
        "a tsserver.js must be found on its own"
    );
    assert_eq!(
        installed_major_version(&dir),
        None,
        "no package.json means no version claim"
    );

    std::fs::write(dir.join("package.json"), r#"{"version":"4.9.5"}"#).expect("write manifest");
    assert_eq!(installed_major_version(&dir), Some(4));
    std::fs::write(dir.join("package.json"), r#"{"version":"5.9.3"}"#).expect("write manifest");
    assert_eq!(installed_major_version(&dir), Some(5));

    let _ = std::fs::remove_dir_all(root);
}

/// The floor the TypeScript server declares is a semver range, and only the
/// forms packages actually publish need to be understood. Anything unreadable
/// falls back to the pinned registry floor rather than inventing a claim.
#[test]
fn a_packages_node_engine_range_parses_to_its_floor() {
    assert_eq!(parse_engine_min(">=22.22.2"), Some("22.22.2".into()));
    assert_eq!(
        parse_engine_min(">=22.22.2 <23"),
        Some("22.22.2".into()),
        "the first clause is the floor"
    );
    assert_eq!(parse_engine_min("^22.22.2"), Some("22.22.2".into()));
    assert_eq!(parse_engine_min("~22.22.2"), Some("22.22.2".into()));
    assert_eq!(parse_engine_min("22.22.2"), Some("22.22.2".into()));
    assert_eq!(parse_engine_min(">=14"), Some("14.0.0".into()));
    assert_eq!(parse_engine_min("beta"), None);
    assert_eq!(parse_engine_min(""), None);
    // What the live registry reports for typescript-language-server 6.1.0.
    assert_eq!(
        parse_engine_min(">=22.22.2"),
        Some(TYPESCRIPT_SERVER_MIN_NODE.to_string())
    );
}

/// A global shim does not carry its package's `engines.node`; the manifest has
/// to be found beside it. All three layouts npm produces are covered, because a
/// wrong guess would either lower the requirement or demand a newer Node than
/// the installed server declares.
#[test]
fn a_global_shim_finds_its_servers_engine_floor() {
    let root = std::env::temp_dir().join(format!("haru-ts-shim-{}", std::process::id()));
    let write_manifest = |dir: &std::path::Path, engine: &str| {
        std::fs::create_dir_all(dir).expect("mkdir");
        std::fs::write(
            dir.join("package.json"),
            format!(
                r#"{{"name":"typescript-language-server","engines":{{"node":"{}"}}}}"#,
                engine
            ),
        )
        .expect("write manifest");
    };

    // Windows/npm global prefix: <prefix>/<shim> and <prefix>/node_modules/<pkg>.
    let prefix = root.join("prefix");
    write_manifest(
        &prefix
            .join("node_modules")
            .join("typescript-language-server"),
        ">=22.22.2",
    );
    assert_eq!(
        manifest_engine_min_for_shim(&prefix.join("typescript-language-server.cmd")),
        Some("22.22.2".into())
    );

    // A local install: node_modules/.bin/<shim>.
    let project = root.join("project");
    write_manifest(
        &project
            .join("node_modules")
            .join("typescript-language-server"),
        ">=20.9.0",
    );
    assert_eq!(
        manifest_engine_min_for_shim(
            &project
                .join("node_modules")
                .join(".bin")
                .join("typescript-language-server")
        ),
        Some("20.9.0".into())
    );

    // A Unix global install: <prefix>/bin/<shim>, <prefix>/lib/node_modules/<pkg>.
    let unix = root.join("unix");
    write_manifest(
        &unix
            .join("lib")
            .join("node_modules")
            .join("typescript-language-server"),
        ">=20",
    );
    assert_eq!(
        manifest_engine_min_for_shim(&unix.join("bin").join("typescript-language-server")),
        Some("20.0.0".into())
    );

    // Nothing beside the shim: the caller falls back rather than lowering the
    // requirement.
    assert_eq!(
        manifest_engine_min_for_shim(&root.join("nowhere").join("typescript-language-server")),
        None
    );

    let _ = std::fs::remove_dir_all(root);
}
