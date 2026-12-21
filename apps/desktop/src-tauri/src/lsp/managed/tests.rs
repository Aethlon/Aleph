//! Tests for the managed resolve path.
//!
//! The escape hatch, the two-phase cached path, the cold detach/wait split and
//! the fallback decision are all driven here through [`resolve_with`] with
//! injected steps and a recording [`StatusSink`] — no network, no Tauri event
//! loop, no writes to the real `~/.haru`.

use super::*;
use std::path::PathBuf;

type StatusEvent = (String, String, Option<String>, Option<String>);

/// Records every `lsp-dl-status` the resolve emits.
#[derive(Default)]
struct RecordingSink {
    events: parking_lot::Mutex<Vec<StatusEvent>>,
}

impl StatusSink for RecordingSink {
    fn emit_status(&self, language_id: &str, report: &ResolveReport) {
        self.events.lock().push((
            language_id.to_string(),
            report.phase.as_str().to_string(),
            report.version.clone(),
            report.error.clone(),
        ));
    }
}

impl RecordingSink {
    fn phases(&self) -> Vec<String> {
        self.events
            .lock()
            .iter()
            .map(|(_, p, _, _)| p.clone())
            .collect()
    }
    fn into_shared(self) -> Arc<RecordingSink> {
        Arc::new(self)
    }
}

/// Coerce the concrete recorder to the sink trait object `resolve_with` takes.
fn as_dyn(sink: &Arc<RecordingSink>) -> Arc<dyn StatusSink> {
    sink.clone()
}

fn stub_binary(version: &str) -> ServerBinary {
    ServerBinary {
        language: "python".into(),
        version: version.into(),
        program: PathBuf::from("/managed/node/24.21.0/bin/node"),
        args: vec![
            format!("/managed/python/{}/pyright-typeserver.js", version),
            "--stdio".into(),
        ],
        managed: true,
    }
}

/// Steps that never touch the network.
fn offline_steps<U, W>(upgrade: U, cold: W) -> Steps<U, W>
where
    U: FnOnce(String) -> ResolveReport + Send + 'static,
    W: FnOnce() -> Result<ServerBinary, String> + Send + 'static,
{
    Steps {
        upgrade,
        cold_install: cold,
    }
}

/// A language HARU does not manage gets no answer and no events, so the caller
/// falls through to `lsp_install_server` / PATH. `go` is the example: it is a
/// shipped language and it is *not* managed, because gopls is a `go install`
/// tool in practice and a hopeful spec would be worse than none.
#[test]
fn an_unmanaged_language_resolves_to_nothing_without_events() {
    let sink = RecordingSink::default().into_shared();
    let resolved = resolve_with(
        "go",
        ColdStart::Detach,
        as_dyn(&sink),
        offline_steps(
            |_| panic!("must not upgrade an unmanaged language"),
            || panic!("must not install an unmanaged language"),
        ),
    );
    assert_eq!(resolved.command, None);
    assert!(!resolved.downloading);
    assert_eq!(resolved.error, None);
    assert!(
        sink.phases().is_empty(),
        "no status events for a language we do not manage"
    );
}

/// The escape hatch: a configured absolute path wins outright and no step runs.
#[test]
fn a_configured_binary_path_short_circuits_everything() {
    // Written to a real file so `configured_binary_path`'s `is_file` check
    // passes; the lookup itself is HOME-relative, so this exercises the parsing
    // rules through the same function the production path uses.
    let marker = std::env::temp_dir().join(format!("haru-escape-{}", std::process::id()));
    std::fs::write(&marker, b"#!/bin/sh\n").unwrap();
    assert!(marker.is_file());

    // Direct test of the parsing rules with a temporary HOME.
    let home = std::env::temp_dir().join(format!("haru-escape-home-{}", std::process::id()));
    let haru = home.join(".haru");
    std::fs::create_dir_all(&haru).unwrap();
    let real = marker.to_string_lossy().replace('\\', "\\\\");

    let cases = [
        // A present file resolves.
        (
            format!(r#"{{"managed":{{"python":{{"binary":"{}"}}}}}}"#, real),
            Some(marker.clone()),
        ),
        // A missing file falls through: the managed path's own error is more
        // useful than "your configured path does not exist".
        (
            r#"{"managed":{"python":{"binary":"/nope/pyright"}}}"#.to_string(),
            None,
        ),
        // An empty string is not a path.
        (
            r#"{"managed":{"python":{"binary":"  "}}}"#.to_string(),
            None,
        ),
        // No `managed` key at all.
        (r#"{"servers":[]}"#.to_string(), None),
        // A non-string binary.
        (r#"{"managed":{"python":{"binary":42}}}"#.to_string(), None),
        // Malformed JSON must not panic.
        ("{ not json".to_string(), None),
    ];

    // `configured_binary_path` reads `USERPROFILE` before `HOME` on Windows, so
    // setting only `HOME` leaves the real profile in place and the test reads a
    // developer's actual `lsp.json`. Both names are set, and both restored.
    let previous_home = std::env::var("HOME").ok();
    let previous_profile = std::env::var("USERPROFILE").ok();
    std::env::set_var("HOME", &home);
    std::env::set_var("USERPROFILE", &home);
    for (body, expected) in cases {
        std::fs::write(haru.join("lsp.json"), &body).unwrap();
        let got = configured_binary_path("python");
        assert_eq!(got, expected, "for {}", body);
    }
    // And the resolve itself takes the short-circuit path with no steps run.
    std::fs::write(
        haru.join("lsp.json"),
        format!(r#"{{"managed":{{"python":{{"binary":"{}"}}}}}}"#, real),
    )
    .unwrap();
    let sink = RecordingSink::default().into_shared();
    let resolved = resolve_with(
        "python",
        ColdStart::Detach,
        as_dyn(&sink),
        offline_steps(
            |_| panic!("no upgrade may run for a configured path"),
            || panic!("no install may run for a configured path"),
        ),
    );
    assert_eq!(
        resolved.command,
        Some((
            marker.to_string_lossy().into_owned(),
            vec!["--stdio".to_string()]
        )),
        "the configured binary is used verbatim, with the spec's args"
    );
    assert!(!resolved.downloading);
    assert_eq!(
        resolved.version, None,
        "a configured path has no managed version"
    );
    assert!(
        sink.phases().is_empty(),
        "the escape hatch emits no status events"
    );

    match previous_home {
        Some(v) => std::env::set_var("HOME", v),
        None => std::env::remove_var("HOME"),
    }
    match previous_profile {
        Some(v) => std::env::set_var("USERPROFILE", v),
        None => std::env::remove_var("USERPROFILE"),
    }
    let _ = std::fs::remove_dir_all(&home);
    let _ = std::fs::remove_file(&marker);
}

/// Two-phase resolve, cold: `Detach` returns immediately with no path and
/// `downloading: true`, and the install runs on a worker. This is what makes
/// `lsp_resolve_binary`'s "never blocks" claim true.
#[test]
fn a_cold_resolve_detaches_and_returns_immediately() {
    let sink = RecordingSink::default().into_shared();
    let (tx, rx) = std::sync::mpsc::channel();
    let started = std::time::Instant::now();
    let resolved = resolve_with(
        "python",
        ColdStart::Detach,
        as_dyn(&sink),
        offline_steps(
            |_| panic!("nothing is cached, so no upgrade may run"),
            move || {
                tx.send(()).ok();
                Ok(stub_binary("1.1.414"))
            },
        ),
    );
    assert!(
        started.elapsed() < std::time::Duration::from_millis(500),
        "the cold resolve must not wait for the install"
    );
    assert_eq!(resolved.command, None, "nothing usable yet");
    assert!(
        resolved.downloading,
        "the install is running behind the answer"
    );
    assert_eq!(resolved.error, None);
    // The install really did run on the worker.
    rx.recv_timeout(std::time::Duration::from_secs(5))
        .expect("the detached install ran");
    // And the phases were announced before it detached. The worker announces
    // `Downloading` before it starts the install, so both are present by now —
    // asserting only `CheckingForUpdate` could never have held.
    let phases = sink.phases();
    assert_eq!(
        phases.first().map(String::as_str),
        Some("CheckingForUpdate"),
        "the check is announced first"
    );
    assert!(
        phases.iter().any(|p| p == "Downloading"),
        "an install in flight announces Downloading, got {:?}",
        phases
    );
}

/// `Wait` is the server-start path: with nothing cached it blocks, because a
/// language server cannot start without a binary.
#[test]
fn a_cold_resolve_waits_when_the_caller_needs_the_binary_now() {
    let sink = RecordingSink::default().into_shared();
    let resolved = resolve_with(
        "python",
        ColdStart::Wait(COLD_INSTALL_BUDGET),
        as_dyn(&sink),
        offline_steps(|_| panic!("no upgrade"), || Ok(stub_binary("1.1.414"))),
    );
    let (program, args) = resolved.command.expect("a usable binary");
    assert!(program.ends_with("node"), "got {}", program);
    // The entry point comes first, then the spec's own flags: this pair is what
    // becomes an `LspServerConfig`.
    assert_eq!(
        args,
        vec![
            "/managed/python/1.1.414/pyright-typeserver.js".to_string(),
            "--stdio".to_string()
        ]
    );
    assert_eq!(resolved.version.as_deref(), Some("1.1.414"));
    assert!(!resolved.downloading);
    assert_eq!(
        sink.phases(),
        vec!["CheckingForUpdate".to_string(), "Ready".to_string()]
    );
}

/// A cold wait that fails emits `Failed` — this is the one case where it is
/// correct, because there is no fallback.
#[test]
fn a_cold_install_failure_is_the_only_failure_reported_without_a_fallback() {
    let sink = RecordingSink::default().into_shared();
    let resolved = resolve_with(
        "python",
        ColdStart::Wait(COLD_INSTALL_BUDGET),
        as_dyn(&sink),
        offline_steps(
            |_| panic!("no upgrade"),
            || Err("GET https://api.github.com/... returned HTTP 503".into()),
        ),
    );
    assert_eq!(resolved.command, None);
    assert_eq!(
        resolved.error.as_deref(),
        Some("GET https://api.github.com/... returned HTTP 503"),
        "the reason is preserved verbatim so the UI can show it"
    );
    assert_eq!(
        sink.phases(),
        vec!["CheckingForUpdate".to_string(), "Failed".to_string()]
    );
    let events = sink.events.lock();
    assert_eq!(
        events[1].3.as_deref(),
        Some("GET https://api.github.com/... returned HTTP 503")
    );
}

/// The three-tier decision, as the resolve uses it: a failed upgrade while a
/// working version is cached is reported `Ready` at the *old* version.
#[test]
fn a_failed_upgrade_falls_back_to_the_previously_downloaded_version() {
    // `status::report` is the decision; this asserts the shape the resolve path
    // depends on, with the real fallback version string.
    let report = status::report(Some("1.1.413"), Some(Err("HTTP 503")));
    assert_eq!(report.phase, status::Phase::Ready);
    assert_eq!(report.version.as_deref(), Some("1.1.413"));
    assert_eq!(report.error, None);
}

/// At most one detached upgrade per language per process — otherwise six open
/// `.py` tabs start six identical 38 MB downloads.
#[test]
fn only_one_upgrade_runs_per_language_at_a_time() {
    let started = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let release = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));

    let mut handles = Vec::new();
    for _ in 0..4 {
        let started = started.clone();
        let release = release.clone();
        handles.push(spawn_upgrade("haru-dedup-lang".to_string(), move || {
            started.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            // Hold the in-flight slot until every contender has tried.
            while !release.load(std::sync::atomic::Ordering::SeqCst) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            ResolveReport::ready("1.0.0")
        }));
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(
        started.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "only one upgrade may be in flight for a language"
    );
    release.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(handles.iter().filter(|h| **h).count(), 1);

    // Once it finishes, the slot is released — a failure must not wedge the
    // language into "never try again" for the life of the process.
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(!UPGRADE_IN_FLIGHT.lock().contains("haru-dedup-lang"));
    assert!(spawn_upgrade("haru-dedup-lang2".to_string(), || {
        ResolveReport::ready("1.0.0")
    }));
}

/// The DTO mapping is where "never blocks" could quietly become a lie, so the
/// three states are pinned here.
#[test]
fn the_dto_reports_ready_downloading_and_failed_distinctly() {
    let ready = ResolveBinaryDto::from_resolved(Resolved {
        command: Some(("/node".into(), vec!["entry.js".into(), "--stdio".into()])),
        version: Some("1.1.414".into()),
        downloading: true,
        error: None,
    });
    assert_eq!(ready.status, "Ready");
    assert_eq!(ready.path.as_deref(), Some("/node"));
    assert_eq!(
        ready.args,
        vec!["entry.js".to_string(), "--stdio".to_string()]
    );
    assert!(
        ready.downloading,
        "a cached binary plus a running upgrade is Ready + downloading"
    );

    let cold = ResolveBinaryDto::from_resolved(Resolved {
        command: None,
        version: None,
        downloading: true,
        error: None,
    });
    assert_eq!(cold.status, "Downloading");
    assert_eq!(cold.path, None);
    assert!(cold.downloading);

    let failed = ResolveBinaryDto::from_resolved(Resolved {
        command: None,
        version: None,
        downloading: false,
        error: Some("HTTP 503".into()),
    });
    assert_eq!(failed.status, "Failed");
    assert_eq!(failed.error.as_deref(), Some("HTTP 503"));

    // The wire shape the frontend was written against.
    let value = serde_json::to_value(&ready).unwrap();
    for key in ["path", "status", "downloading", "args", "version"] {
        assert!(value.get(key).is_some(), "missing `{}` in {:?}", key, value);
    }
}

/// The status event name and payload shape are a contract with the frontend.
#[test]
fn the_event_payload_shape_is_stable() {
    let report = ResolveReport::ready("1.1.414");
    let value = serde_json::to_value(status::DownloadStatusEvent::new("python", &report)).unwrap();
    assert_eq!(
        value,
        serde_json::json!({ "id": "python", "phase": "Ready", "version": "1.1.414" })
    );
    let failed = ResolveReport::failed("HTTP 503");
    let value = serde_json::to_value(status::DownloadStatusEvent::new("go", &failed)).unwrap();
    assert_eq!(
        value,
        serde_json::json!({ "id": "go", "phase": "Failed", "error": "HTTP 503" })
    );
}

/// `runtime_info` must never claim more than it knows. With no managed runtime
/// it reports the system's Node, marked unverified.
#[test]
fn runtime_info_reports_the_system_node_as_unverified() {
    let info = runtime_info();
    assert!(
        PathBuf::from(&info.root).ends_with(PathBuf::from(".haru").join("lsp")),
        "the store root must be under ~/.haru/lsp, got {}",
        info.root
    );
    if !info.managed {
        // A system Node is never `verified`: HARU did not check its provenance.
        assert!(
            !info.verified,
            "an unverified runtime must not claim verification"
        );
        // Whatever it reports must be self-consistent.
        assert_eq!(
            info.node_version.is_some(),
            info.node_path.is_some(),
            "version and path are reported together or not at all"
        );
    } else {
        assert!(
            info.verified,
            "a managed runtime is verified by construction"
        );
        assert!(info
            .node_path
            .as_ref()
            .is_some_and(|p| p.ends_with("node") || p.ends_with("node.exe")));
        assert!(info.node_version.as_ref().is_some_and(|v| !v.is_empty()));
    }
    assert!(info.installed_versions.iter().all(|v| !v.is_empty()));
}

/// The managed table and the shipped configs must not drift: a spec id that no
/// config declares would never be resolved by anything.
#[test]
fn every_managed_spec_is_a_shipped_language() {
    let config_ids: std::collections::HashSet<String> = crate::lsp::default_lsp_configs()
        .into_iter()
        .map(|c| c.language_id)
        .collect();
    for spec in server::managed_servers() {
        assert!(
            config_ids.contains(spec.id),
            "'{}' is not a default_lsp_configs language_id, so nothing would resolve it",
            spec.id
        );
        // And every spec needs the pieces the install path dereferences.
        assert!(!spec.entry.is_empty());
        assert!(!spec.repo.0.is_empty() && !spec.repo.1.is_empty());
        // A spec must be able to *name* an asset: either by fixed name, or by a
        // template plus at least one extension to complete it. An empty template
        // would render to the bare prefix and match nothing, and that failure
        // would only surface as a 404 against the live API.
        assert!(
            !spec.extensions.is_empty() || !spec.preferred_assets.is_empty(),
            "'{}' names no asset at all",
            spec.id
        );
        if let Some(template) = spec.target_triple_template {
            assert!(!template.is_empty());
            assert!(
                !spec.extensions.is_empty(),
                "'{}' templates a name but supplies no extension, so it can never match",
                spec.id
            );
            assert!(
                spec.preferred_assets.is_empty(),
                "'{}' has both a template and a fixed name list; the template wins and the \
                 fixed list is dead weight that will drift",
                spec.id
            );
            assert!(
                spec.reject_contains.contains(&".vsix"),
                "'{}' publishes per-platform binaries alongside VS Code extensions",
                spec.id
            );
        }
    }
}

/// Managed installs live under `~/.haru/lsp`, never inside a project, and never
/// outside the home directory.
#[test]
fn managed_installs_stay_inside_the_haru_home() {
    let root = store::lsp_root();
    assert!(
        root.is_absolute() || root.starts_with("."),
        "got {}",
        root.display()
    );
    for spec in server::managed_servers() {
        for version in ["1.0.0", "v1.0.0", "../escape"] {
            let dir = store::server_dir(spec.id, version);
            assert!(
                dir.starts_with(&root),
                "{} escaped {} to {}",
                spec.id,
                root.display(),
                dir.display()
            );
        }
    }
    for version in ["24.21.0", "v24.21.0", "../../escape"] {
        let dir = store::node_dir(version);
        assert!(dir.starts_with(root.join("node")), "got {}", dir.display());
    }
}

/// The install opt-out at the resolve layer: a cold managed language reports
/// why, and **no** install step runs. Skipped when this developer's real
/// `~/.haru/lsp` already has a spawnable python, because then the resolve
/// correctly stops before the cold path.
#[test]
fn an_install_opt_out_reports_the_reason_and_downloads_nothing() {
    let runtime = node::installed();
    if configured_command("python").is_some()
        || server::installed_binary("python", runtime.as_ref()).is_some()
    {
        eprintln!("skipping: python is already installed on this machine");
        return;
    }

    let sink = RecordingSink::default().into_shared();
    let resolved = resolve_with(
        "python",
        ColdStart::Reject,
        as_dyn(&sink),
        offline_steps(
            |_| panic!("no upgrade may run when installs are off"),
            || panic!("no install may run when installs are off"),
        ),
    );
    assert_eq!(resolved.command, None);
    assert!(!resolved.downloading);
    let error = resolved.error.expect("an opt-out must explain itself");
    assert!(
        error.contains("automatic installation is off"),
        "unexpected reason: {error}"
    );
    assert!(
        sink.phases().is_empty(),
        "a policy refusal is not a download phase"
    );
}
