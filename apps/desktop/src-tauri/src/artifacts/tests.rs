use super::model::{ArtifactCreateInput, ArtifactUpdateInput, MAX_SOURCE_BYTES};
use super::store;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::path::PathBuf;

struct TempProject {
    path: PathBuf,
}

impl TempProject {
    fn new(label: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("haru-artifacts-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn dir(&self) -> String {
        self.path.to_string_lossy().to_string()
    }

    fn write(&self, relative: &str, content: &str) {
        let path = self.path.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, content).unwrap();
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn memory_conn() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    store::ensure_schema(&conn).unwrap();
    conn
}

fn create_input(
    title: &str,
    artifact_type: &str,
    renderer: &str,
    project_dir: &str,
) -> ArtifactCreateInput {
    ArtifactCreateInput {
        title: title.to_string(),
        artifact_type: artifact_type.to_string(),
        renderer: renderer.to_string(),
        source: "<div>hello</div>".to_string(),
        state: json!({}),
        project_dir: project_dir.to_string(),
        session_id: Some("session-1".to_string()),
        agent_id: Some("agent-1".to_string()),
        dependencies: None,
        permissions: None,
        references: None,
    }
}

#[test]
fn schema_migration_is_additive_and_idempotent() {
    let conn = Connection::open_in_memory().unwrap();
    store::ensure_schema(&conn).unwrap();
    store::ensure_schema(&conn).unwrap();

    let mut tables: Vec<String> = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name")
            .unwrap();
        let rows = stmt.query_map([], |row| row.get::<_, String>(0)).unwrap();
        for row in rows {
            tables.push(row.unwrap());
        }
    }
    for expected in [
        "artifacts",
        "artifact_versions",
        "artifact_links",
        "artifact_events",
    ] {
        assert!(tables.contains(&expected.to_string()), "missing {expected}");
    }

    let mut columns: Vec<String> = Vec::new();
    let mut stmt = conn.prepare("PRAGMA table_info(artifacts)").unwrap();
    let rows = stmt.query_map([], |row| row.get::<_, String>(1)).unwrap();
    for row in rows {
        columns.push(row.unwrap());
    }
    for expected in [
        "id",
        "project_dir",
        "session_id",
        "agent_id",
        "title",
        "type",
        "renderer",
        "source",
        "state_json",
        "dependencies_json",
        "permissions_json",
        "references_json",
        "version",
        "created_at_ms",
        "updated_at_ms",
    ] {
        assert!(
            columns.contains(&expected.to_string()),
            "missing column {expected}"
        );
    }
}

#[test]
fn crud_and_versioning_round_trip() {
    let conn = memory_conn();
    let created = store::create_artifact(
        &conn,
        create_input("First", "canvas", "canvas", "/tmp/project"),
        1_000,
    )
    .unwrap();
    assert_eq!(created.version, 1);
    assert_eq!(created.versions_count, 1);
    assert_eq!(created.artifact_type, "canvas");
    assert_eq!(created.permissions, vec!["read".to_string()]);
    assert!(!created.read_only);

    let fetched = store::get_artifact(&conn, &created.id).unwrap();
    assert_eq!(fetched.title, "First");
    assert_eq!(fetched.source, "<div>hello</div>");

    let updated = store::update_artifact(
        &conn,
        &created.id,
        ArtifactUpdateInput {
            title: Some("Second".to_string()),
            source: Some("<div>updated</div>".to_string()),
            ..Default::default()
        },
        2_000,
    )
    .unwrap();
    assert_eq!(updated.version, 2);
    assert_eq!(updated.versions_count, 2);
    assert_eq!(updated.title, "Second");
    assert_eq!(updated.source, "<div>updated</div>");
    assert!(updated.updated_at_ms > created.updated_at_ms);

    let versions = store::versions_artifact(&conn, &created.id).unwrap();
    assert_eq!(versions.len(), 2);
    assert_eq!(versions[0].version, 2);
    assert_eq!(versions[0].title, "Second");
    assert_eq!(versions[1].version, 1);
    assert_eq!(versions[1].title, "First");
    assert_eq!(versions[1].source, "<div>hello</div>");

    assert!(store::delete_artifact(&conn, &created.id).unwrap());
    assert!(!store::delete_artifact(&conn, &created.id).unwrap());
    assert!(store::get_artifact(&conn, &created.id).is_err());
    assert!(store::versions_artifact(&conn, &created.id).is_err());
}

#[test]
fn merge_patch_semantics_and_version_snapshot() {
    let conn = memory_conn();
    let mut input = create_input("Patched", "visualization", "chart", "/tmp/project");
    input.state = json!({
        "a": 1,
        "keep": true,
        "nested": { "c": 2, "d": 3 }
    });
    let created = store::create_artifact(&conn, input, 1_000).unwrap();

    let patched = store::patch_artifact(
        &conn,
        &created.id,
        json!({
            "title": "Patched v2",
            "state": {
                "a": null,
                "nested": { "c": 9 },
                "list": [1, 2, 3]
            }
        }),
        2_000,
    )
    .unwrap();
    assert_eq!(patched.version, 2);
    assert_eq!(patched.title, "Patched v2");
    assert_eq!(
        patched.state,
        json!({
            "keep": true,
            "nested": { "c": 9, "d": 3 },
            "list": [1, 2, 3]
        })
    );
    assert_eq!(patched.versions_count, 2);

    let versions = store::versions_artifact(&conn, &created.id).unwrap();
    assert_eq!(versions[0].version, 2);
    assert_eq!(versions[0].state, patched.state);
    assert_eq!(versions[1].version, 1);
    assert_eq!(
        versions[1].state,
        json!({ "a": 1, "keep": true, "nested": { "c": 2, "d": 3 } })
    );

    // Unknown patch keys and non-object patches are rejected.
    assert!(store::patch_artifact(&conn, &created.id, json!({ "bogus": 1 }), 3_000).is_err());
    assert!(store::patch_artifact(&conn, &created.id, json!([1, 2]), 3_000).is_err());
}

#[test]
fn restore_creates_a_new_version_without_deleting_history() {
    let conn = memory_conn();
    let created = store::create_artifact(
        &conn,
        create_input("Original", "document", "markdown", "/tmp/project"),
        1_000,
    )
    .unwrap();
    let updated = store::update_artifact(
        &conn,
        &created.id,
        ArtifactUpdateInput {
            title: Some("Changed".to_string()),
            source: Some("changed source".to_string()),
            ..Default::default()
        },
        2_000,
    )
    .unwrap();
    assert_eq!(updated.version, 2);

    let restored = store::restore_artifact(&conn, &created.id, 1, 3_000).unwrap();
    assert_eq!(restored.version, 3);
    assert_eq!(restored.title, "Original");
    assert_eq!(restored.source, "<div>hello</div>");
    assert_eq!(restored.versions_count, 3);

    let versions = store::versions_artifact(&conn, &created.id).unwrap();
    let numbers: Vec<i64> = versions.iter().map(|v| v.version).collect();
    assert_eq!(numbers, vec![3, 2, 1]);
    assert_eq!(versions[1].title, "Changed");
    assert!(store::restore_artifact(&conn, &created.id, 99, 4_000).is_err());
}

#[test]
fn link_dedupe_and_self_link_are_rejected() {
    let conn = memory_conn();
    let a = store::create_artifact(
        &conn,
        create_input("A", "prototype", "html-sandbox", "/tmp/project"),
        1_000,
    )
    .unwrap();
    let b = store::create_artifact(
        &conn,
        create_input("B", "prototype", "html-sandbox", "/tmp/project"),
        1_001,
    )
    .unwrap();
    let c = store::create_artifact(
        &conn,
        create_input("C", "prototype", "html-sandbox", "/tmp/project"),
        1_002,
    )
    .unwrap();

    assert!(store::link_artifacts(&conn, &a.id, &a.id, None, 2_000).is_err());
    let link = store::link_artifacts(&conn, &a.id, &b.id, None, 2_000).unwrap();
    assert_eq!(link.relation, "related");
    assert!(store::link_artifacts(&conn, &a.id, &b.id, None, 2_100).is_err());

    let a_after = store::get_artifact(&conn, &a.id).unwrap();
    assert_eq!(a_after.version, 2);
    assert!(a_after.references.as_array().unwrap().iter().any(|item| {
        item.get("artifact_id").and_then(|v| v.as_str()) == Some(b.id.as_str())
            && item.get("relation").and_then(|v| v.as_str()) == Some("related")
    }));

    let dep = store::link_artifacts(&conn, &a.id, &c.id, Some("depends_on"), 2_500).unwrap();
    assert_eq!(dep.relation, "depends_on");
    let a_after_dep = store::get_artifact(&conn, &a.id).unwrap();
    assert_eq!(a_after_dep.version, 3);
    assert!(a_after_dep.dependencies.contains(&c.id));
    assert!(store::link_artifacts(&conn, &a.id, &c.id, Some("depends_on"), 2_600).is_err());
}

#[test]
fn export_has_stable_bundle_shape() {
    let conn = memory_conn();
    let created = store::create_artifact(
        &conn,
        create_input("Exported", "notebook", "notebook", "/tmp/project"),
        1_000,
    )
    .unwrap();
    let _ = store::update_artifact(
        &conn,
        &created.id,
        ArtifactUpdateInput {
            title: Some("Exported v2".to_string()),
            ..Default::default()
        },
        2_000,
    )
    .unwrap();
    let raw = store::export_artifact(&conn, &created.id).unwrap();
    let bundle: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(bundle["version"], json!(1));
    assert!(bundle["exported_at_ms"].as_i64().unwrap() > 0);
    assert_eq!(bundle["artifact"]["id"], json!(created.id));
    assert_eq!(bundle["artifact"]["title"], json!("Exported v2"));
    assert_eq!(bundle["artifact"]["version"], json!(2));
    assert_eq!(bundle["versions"].as_array().unwrap().len(), 2);
    assert!(bundle.get("secrets").is_none());
}

#[test]
fn permissions_and_bounds_are_validated() {
    let conn = memory_conn();
    let mut input = create_input("Bad perm", "custom", "custom", "/tmp/project");
    input.permissions = Some(vec!["read".to_string(), "admin".to_string()]);
    assert!(store::create_artifact(&conn, input, 1_000).is_err());

    let mut input = create_input("Bad type", "spaceship", "custom", "/tmp/project");
    input.permissions = Some(vec!["read".to_string()]);
    assert!(store::create_artifact(&conn, input, 1_000).is_err());

    let mut input = create_input("Bad refs", "custom", "custom", "/tmp/project");
    input.references = Some(json!({ "not": "an array" }));
    assert!(store::create_artifact(&conn, input, 1_000).is_err());

    let mut input = create_input("Huge", "custom", "custom", "/tmp/project");
    input.source = "a".repeat(MAX_SOURCE_BYTES + 1);
    assert!(store::create_artifact(&conn, input, 1_000).is_err());

    let mut input = create_input("Good", "tool", "tool", "");
    input.permissions = Some(vec![
        "READ".to_string(),
        "execute".to_string(),
        "read".to_string(),
    ]);
    input.dependencies = Some(vec!["a".to_string(), "a".to_string(), "b".to_string()]);
    input.references = Some(json!(["doc:1"]));
    let created = store::create_artifact(&conn, input, 1_000).unwrap();
    assert_eq!(created.permissions, vec!["read", "execute"]);
    assert_eq!(created.dependencies, vec!["a", "b"]);
    assert_eq!(created.references, json!(["doc:1"]));
    assert_eq!(created.project_dir, "");
}

#[test]
fn execute_returns_sandbox_descriptor_or_refuses() {
    let conn = memory_conn();
    let mut refused = create_input("Tool", "tool", "custom", "/tmp/project");
    refused.permissions = Some(vec!["read".to_string()]);
    let refused = store::create_artifact(&conn, refused, 1_000).unwrap();
    let error = store::execute_artifact(&conn, &refused.id, None).unwrap_err();
    assert!(error.contains("execute"), "{error}");

    let mut allowed = create_input("Executable tool", "tool", "custom", "/tmp/project");
    allowed.permissions = Some(vec!["read".to_string(), "execute".to_string()]);
    let allowed = store::create_artifact(&conn, allowed, 1_001).unwrap();
    let execution =
        store::execute_artifact(&conn, &allowed.id, Some(json!({ "seed": 42 }))).unwrap();
    assert_eq!(execution.mode, "sandbox");
    assert_eq!(execution.artifact_id, allowed.id);
    assert_eq!(execution.artifact_type, "tool");
    assert_eq!(execution.renderer, "custom");
    assert_eq!(execution.source, "<div>hello</div>");
    assert_eq!(execution.permissions, vec!["read", "execute"]);
    assert_eq!(execution.input, json!({ "seed": 42 }));

    let prototype = store::create_artifact(
        &conn,
        create_input("Prototype", "prototype", "html-sandbox", "/tmp/project"),
        1_002,
    )
    .unwrap();
    let prototype_exec = store::execute_artifact(&conn, &prototype.id, None).unwrap();
    assert_eq!(prototype_exec.mode, "sandbox");
    assert_eq!(prototype_exec.input, Value::Null);
}

#[test]
fn legacy_prototype_component_and_document_aggregation() {
    let project = TempProject::new("legacy");
    let dir = project.dir();
    let slug = format!("card-{}", &uuid::Uuid::new_v4().to_string()[..8]);
    project.write(
        &format!(".haru/prototypes/{slug}/index.html"),
        "<!doctype html><html><body>legacy proto</body></html>",
    );
    project.write(
        &format!(".haru/prototypes/{slug}/meta.json"),
        &json!({ "name": "Legacy Card", "description": "old" }).to_string(),
    );
    let component_id = format!("widget-{}", &uuid::Uuid::new_v4().to_string()[..8]);
    project.write(
        &format!(".haru/components/{component_id}/index.html"),
        "<div>legacy component</div>",
    );
    let doc_name = format!("guide-{}.md", &uuid::Uuid::new_v4().to_string()[..8]);
    project.write(
        &format!(".haru/artifacts/{doc_name}"),
        "# Legacy Guide\n\nSome body text.",
    );

    let conn = memory_conn();
    let all = store::list_artifacts(&conn, Some(&dir), None, None, None).unwrap();
    assert_eq!(all.len(), 3);
    let proto_id = format!("legacy-prototype:{slug}");
    let comp_id = format!("legacy-component:{component_id}");
    let doc_id = format!("legacy-doc:.haru/artifacts/{doc_name}");
    for id in [&proto_id, &comp_id, &doc_id] {
        let summary = all
            .iter()
            .find(|s| &s.id == id)
            .unwrap_or_else(|| panic!("missing {id}"));
        assert!(summary.read_only);
        assert_eq!(summary.project_dir, dir);
        assert_eq!(summary.version, 1);
        assert!(summary.legacy_source.is_some());
    }

    let prototype = all.iter().find(|s| s.id == proto_id).unwrap();
    assert_eq!(prototype.artifact_type, "prototype");
    assert_eq!(prototype.renderer, "legacy-html");
    assert_eq!(prototype.title, "Legacy Card");
    let component = all.iter().find(|s| s.id == comp_id).unwrap();
    assert_eq!(component.artifact_type, "prototype");
    assert_eq!(component.renderer, "legacy-component");
    let document = all.iter().find(|s| s.id == doc_id).unwrap();
    assert_eq!(document.artifact_type, "document");
    assert_eq!(document.renderer, "markdown");
    assert_eq!(document.title, "Legacy Guide");

    // Filters are case-insensitive.
    let prototypes =
        store::list_artifacts(&conn, Some(&dir), Some("PROTOTYPE"), None, None).unwrap();
    assert_eq!(prototypes.len(), 2);
    let html = store::list_artifacts(&conn, Some(&dir), None, Some("LEGACY-HTML"), None).unwrap();
    assert_eq!(html.len(), 1);
    assert_eq!(html[0].id, proto_id);
    let searched = store::list_artifacts(&conn, Some(&dir), None, None, Some("GUIDE")).unwrap();
    assert_eq!(searched.len(), 1);
    assert_eq!(searched[0].id, doc_id);

    // Detail synthesis is read-only and reads file content.
    let proto_detail = store::get_artifact(&conn, &proto_id).unwrap();
    assert!(proto_detail.read_only);
    assert!(proto_detail.source.contains("legacy proto"));
    assert_eq!(proto_detail.permissions, vec!["read".to_string()]);
    let comp_detail = store::get_artifact(&conn, &comp_id).unwrap();
    assert!(comp_detail.source.contains("legacy component"));
    let doc_detail = store::get_artifact(&conn, &doc_id).unwrap();
    assert!(doc_detail.source.contains("Some body text."));

    // Legacy artifacts reject mutations.
    assert!(
        store::update_artifact(&conn, &proto_id, ArtifactUpdateInput::default(), 2_000).is_err()
    );
    assert!(store::patch_artifact(&conn, &proto_id, json!({ "title": "x" }), 2_000).is_err());
    assert!(store::delete_artifact(&conn, &proto_id).is_err());
    assert!(store::restore_artifact(&conn, &proto_id, 1, 2_000).is_err());
    assert!(store::link_artifacts(&conn, &proto_id, &comp_id, None, 2_000).is_err());

    // Legacy HTML is executable only as a sandbox descriptor; markdown is not.
    let exec = store::execute_artifact(&conn, &proto_id, Some(json!({ "k": 1 }))).unwrap();
    assert_eq!(exec.mode, "sandbox");
    assert_eq!(exec.artifact_id, proto_id);
    assert_eq!(exec.input, json!({ "k": 1 }));
    assert!(store::execute_artifact(&conn, &doc_id, None).is_err());
}

#[test]
fn legacy_markdown_falls_back_to_haru_root_and_avoids_db_duplicates() {
    let project = TempProject::new("fallback");
    let dir = project.dir();
    let doc_name = format!("notes-{}.md", &uuid::Uuid::new_v4().to_string()[..8]);
    project.write(&format!(".haru/{doc_name}"), "# Root Notes\n");

    let conn = memory_conn();
    let listed = store::list_artifacts(&conn, Some(&dir), None, None, None).unwrap();
    let doc_id = format!("legacy-doc:.haru/{doc_name}");
    assert!(listed.iter().any(|s| s.id == doc_id));

    // A DB row with the same id suppresses the legacy duplicate.
    let mut input = create_input("DB shadow", "document", "markdown", &dir);
    input.permissions = Some(vec!["read".to_string()]);
    let created = store::create_artifact(&conn, input, 1_000).unwrap();
    conn.execute(
        "INSERT INTO artifacts
         (id, project_dir, session_id, agent_id, title, type, renderer, source,
          state_json, dependencies_json, permissions_json, references_json,
          version, created_at_ms, updated_at_ms)
         VALUES (?1, ?2, '', '', 'shadow', 'document', 'markdown', '',
                 '{}', '[]', '[\"read\"]', '[]', 1, 1000, 1000)",
        rusqlite::params![doc_id, dir],
    )
    .unwrap();
    let listed = store::list_artifacts(&conn, Some(&dir), None, None, None).unwrap();
    assert_eq!(
        listed.iter().filter(|s| s.id == doc_id).count(),
        1,
        "legacy duplicate should be skipped when a DB row has the id"
    );
    assert!(listed.iter().any(|s| s.id == created.id));
}

#[test]
fn filters_search_and_ordering_cover_db_artifacts() {
    let conn = memory_conn();
    let dir_a = "/tmp/project-a";
    let dir_b = "/tmp/project-b";
    let first = store::create_artifact(
        &conn,
        create_input("Alpha Dashboard", "visualization", "chart", dir_a),
        1_000,
    )
    .unwrap();
    let second = store::create_artifact(
        &conn,
        create_input("Beta Doc", "document", "markdown", dir_b),
        2_000,
    )
    .unwrap();

    let all = store::list_artifacts(&conn, None, None, None, None).unwrap();
    let db_all: Vec<&str> = all
        .iter()
        .filter(|s| s.id == first.id || s.id == second.id)
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(db_all, vec![second.id.as_str(), first.id.as_str()]);

    let by_type = store::list_artifacts(&conn, None, Some("VISUALIZATION"), None, None).unwrap();
    assert!(by_type.iter().any(|s| s.id == first.id));
    assert!(!by_type.iter().any(|s| s.id == second.id));

    let by_renderer = store::list_artifacts(&conn, None, None, Some("Markdown"), None).unwrap();
    assert!(by_renderer.iter().any(|s| s.id == second.id));
    assert!(!by_renderer.iter().any(|s| s.id == first.id));

    let by_query = store::list_artifacts(&conn, None, None, None, Some("alpha")).unwrap();
    assert!(by_query.iter().any(|s| s.id == first.id));
    assert!(!by_query.iter().any(|s| s.id == second.id));

    let by_dir = store::list_artifacts(&conn, Some(dir_a), None, None, None).unwrap();
    assert_eq!(by_dir.len(), 1);
    assert_eq!(by_dir[0].id, first.id);

    let updated = store::update_artifact(
        &conn,
        &first.id,
        ArtifactUpdateInput {
            title: Some("Alpha Updated".to_string()),
            ..Default::default()
        },
        3_000,
    )
    .unwrap();
    assert_eq!(updated.version, 2);
    let all = store::list_artifacts(&conn, None, None, None, None).unwrap();
    let pos_first = all.iter().position(|s| s.id == first.id).unwrap();
    let pos_second = all.iter().position(|s| s.id == second.id).unwrap();
    assert!(pos_first < pos_second, "newest updated should come first");
}
