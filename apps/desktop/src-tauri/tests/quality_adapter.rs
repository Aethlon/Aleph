//! The desktop adapter must not change what the gate decides.
//!
//! Unit tests inside the app crate cover the private adapter pieces; this
//! integration test pins the public report parity against the crate-only run
//! and can run without the app's test target (which has an unrelated,
//! pre-existing compile error in `agent::turn_claims`).

use std::path::{Path, PathBuf};

use haru_lib::quality::{run_with, QualityOptions, QualityScope};

struct TempProject {
    root: PathBuf,
}

impl TempProject {
    fn new(tag: &str) -> Self {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "haru-quality-parity-{tag}-{}-{unique}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("temp project");
        Self { root }
    }

    fn path(&self) -> &Path {
        &self.root
    }

    fn file(&self, relative: &str, content: &str) {
        let path = self.root.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("parent");
        }
        std::fs::write(path, content).expect("fixture");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn desktop_adapter_and_crate_reach_the_same_verdict() {
    let project = TempProject::new("cycle");
    project.file("src/lib.rs", "pub mod a;\npub mod b;\n");
    project.file("src/a.rs", "use crate::b::b;\npub fn a() { b(); }\n");
    project.file("src/b.rs", "use crate::a::a;\npub fn b() { a(); }\n");
    project.file("tests/a.rs", "#[test]\nfn t() {}\n");
    let scope = QualityScope::Explicit {
        paths: vec!["src/a.rs".to_string()],
    };

    let crate_only = haru_quality::run(project.path(), &scope).expect("crate run");
    let adapted = run_with(project.path(), &scope, QualityOptions::default()).expect("adapter run");

    assert_eq!(adapted.level, crate_only.level);
    assert_eq!(adapted.findings, crate_only.findings);
    assert_eq!(adapted.affected_tests, crate_only.affected_tests);
    assert_eq!(adapted.passed(), crate_only.passed());
    assert!(!adapted.passed(), "the fixture has a new cycle");
}
