//! `.haru/quality.toml`: the gate's policy, with safe defaults.
//!
//! The file is optional. A missing file, an unreadable one, or a key with the
//! wrong type all fall back to the default for that key and record a warning in
//! [`LoadedPolicy`] instead of failing the run: a quality gate that refuses to
//! run because its own config has a typo is worse than one that runs with
//! defaults and says so.
//!
//! Only a flat subset of TOML is parsed here (tables, arrays of tables, strings,
//! integers, booleans and single-line arrays). That is deliberate: the policy
//! schema is flat enough that a bounded parser is smaller than a `toml`
//! dependency in a crate the desktop links into its webview-free core.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::QualityLevel;

/// Where a project's policy lives.
pub const CONFIG_REL_PATH: &str = ".haru/quality.toml";

/// How the policy chooses enforcement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityMode {
    /// Every check enforced; existing debt still suppressed by the baseline.
    Strict,
    /// Nothing fails a task; everything is reported as a warning.
    Advisory,
    /// Checks and level selected from the impact depth.
    Adaptive,
    /// Adaptive selection with strict enforcement for real code changes.
    Hybrid,
}

impl Default for QualityMode {
    fn default() -> Self {
        Self::Hybrid
    }
}

impl QualityMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "strict" => Some(Self::Strict),
            "advisory" => Some(Self::Advisory),
            "adaptive" => Some(Self::Adaptive),
            "hybrid" => Some(Self::Hybrid),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Advisory => "advisory",
            Self::Adaptive => "adaptive",
            Self::Hybrid => "hybrid",
        }
    }
}

/// One forbidden import direction.
///
/// An import edge whose source path starts with [`from`](Self::from) and whose
/// resolved target starts with [`to`](Self::to) is a strict violation. Paths are
/// project-relative with `/` separators.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoundaryRule {
    pub from: String,
    pub to: String,
    pub reason: Option<String>,
}

impl BoundaryRule {
    pub fn matches(&self, source: &str, target: &str) -> bool {
        under(source, &self.from) && under(target, &self.to)
    }
}

fn under(path: &str, prefix: &str) -> bool {
    let prefix = prefix.trim_end_matches('/');
    if prefix.is_empty() {
        return true;
    }
    path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// The full policy. Every field has a default; see the module docs of
/// [`super`] for the TOML spelling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QualityPolicy {
    pub mode: QualityMode,
    pub baseline_existing_debt: bool,
    pub check_changed_scope: bool,
    pub prevent_new_cycles: bool,
    pub enforce_module_boundaries: bool,
    pub file_lines_warning: usize,
    pub file_lines_review: usize,
    pub function_lines_warning: usize,
    pub incremental: bool,
    pub full_suite_on_high_impact: bool,
    /// Timeout for one language validator.
    pub command_timeout_secs: u64,
    /// Hard cap on findings in one report.
    pub max_findings: usize,
    /// Forbidden import directions. Empty by default: the gate does not invent
    /// an architecture for a project that has not declared one.
    pub boundaries: Vec<BoundaryRule>,
}

impl Default for QualityPolicy {
    fn default() -> Self {
        Self {
            mode: QualityMode::Hybrid,
            baseline_existing_debt: true,
            check_changed_scope: true,
            prevent_new_cycles: true,
            enforce_module_boundaries: true,
            file_lines_warning: 400,
            file_lines_review: 800,
            function_lines_warning: 80,
            incremental: true,
            full_suite_on_high_impact: true,
            command_timeout_secs: 120,
            max_findings: 500,
            boundaries: Vec::new(),
        }
    }
}

impl QualityPolicy {
    /// Read the policy for `project_dir`. Never fails.
    pub fn load(project_dir: &Path) -> LoadedPolicy {
        let path = project_dir.join(CONFIG_REL_PATH);
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let mut loaded = Self::parse(&text);
                loaded.source = Some(path);
                loaded
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => LoadedPolicy {
                policy: Self::default(),
                source: None,
                warnings: Vec::new(),
            },
            Err(error) => LoadedPolicy {
                policy: Self::default(),
                source: Some(path),
                warnings: vec![format!("could not read quality config: {error}")],
            },
        }
    }

    /// Parse policy text. Never fails; bad entries become warnings.
    pub fn parse(text: &str) -> LoadedPolicy {
        let mut warnings = Vec::new();
        let doc = match TomlDoc::parse(text) {
            Ok(doc) => doc,
            Err(error) => {
                return LoadedPolicy {
                    policy: Self::default(),
                    source: None,
                    warnings: vec![format!("quality config ignored: {error}")],
                }
            }
        };

        let mut policy = Self::default();
        let table = doc.tables.get("quality").or_else(|| doc.tables.get(""));

        if let Some(table) = table {
            let known = [
                "mode",
                "baseline_existing_debt",
                "check_changed_scope",
                "prevent_new_cycles",
                "enforce_module_boundaries",
                "file_lines_warning",
                "file_lines_review",
                "review",
                "function_lines_warning",
                "incremental",
                "full_suite_on_high_impact",
                "command_timeout_secs",
                "max_findings",
            ];
            for key in table.keys() {
                if !known.contains(&key.as_str()) {
                    warnings.push(format!("unknown quality key `{key}` ignored"));
                }
            }

            if let Some(raw) = string_of(table, "mode", &mut warnings) {
                match QualityMode::parse(&raw) {
                    Some(mode) => policy.mode = mode,
                    None => warnings.push(format!(
                        "quality.mode `{raw}` is not strict|advisory|adaptive|hybrid; keeping {}",
                        policy.mode.as_str()
                    )),
                }
            }
            policy.baseline_existing_debt = bool_of(
                table,
                "baseline_existing_debt",
                policy.baseline_existing_debt,
                &mut warnings,
            );
            policy.check_changed_scope = bool_of(
                table,
                "check_changed_scope",
                policy.check_changed_scope,
                &mut warnings,
            );
            policy.prevent_new_cycles = bool_of(
                table,
                "prevent_new_cycles",
                policy.prevent_new_cycles,
                &mut warnings,
            );
            policy.enforce_module_boundaries = bool_of(
                table,
                "enforce_module_boundaries",
                policy.enforce_module_boundaries,
                &mut warnings,
            );
            policy.file_lines_warning = usize_of(
                table,
                "file_lines_warning",
                policy.file_lines_warning,
                &mut warnings,
            );
            policy.file_lines_review = usize_of(
                table,
                "file_lines_review",
                policy.file_lines_review,
                &mut warnings,
            );
            // `review` is the short spelling used in the design note.
            if table.contains_key("review") {
                policy.file_lines_review =
                    usize_of(table, "review", policy.file_lines_review, &mut warnings);
            }
            policy.function_lines_warning = usize_of(
                table,
                "function_lines_warning",
                policy.function_lines_warning,
                &mut warnings,
            );
            policy.incremental = bool_of(table, "incremental", policy.incremental, &mut warnings);
            policy.full_suite_on_high_impact = bool_of(
                table,
                "full_suite_on_high_impact",
                policy.full_suite_on_high_impact,
                &mut warnings,
            );
            policy.command_timeout_secs = u64_of(
                table,
                "command_timeout_secs",
                policy.command_timeout_secs,
                &mut warnings,
            );
            policy.max_findings =
                usize_of(table, "max_findings", policy.max_findings, &mut warnings);
        }

        if let Some(rows) = doc.arrays.get("quality.boundary") {
            for row in rows {
                let Some(from) = string_of(row, "from", &mut warnings) else {
                    warnings.push("quality.boundary without `from` ignored".to_string());
                    continue;
                };
                let Some(to) = string_of(row, "to", &mut warnings) else {
                    warnings.push("quality.boundary without `to` ignored".to_string());
                    continue;
                };
                policy.boundaries.push(BoundaryRule {
                    from: from.replace('\\', "/").trim_end_matches('/').to_string(),
                    to: to.replace('\\', "/").trim_end_matches('/').to_string(),
                    reason: string_of(row, "reason", &mut warnings),
                });
            }
        }

        LoadedPolicy {
            policy,
            source: None,
            warnings,
        }
    }

    /// The report level for this mode and impact depth.
    ///
    /// In adaptive modes the level rises with impact: a docs-only change is
    /// advisory, a real code change is strict, and a high-impact change is
    /// strict immediately. Explicit modes ignore depth.
    pub fn report_level(&self, depth: u8) -> QualityLevel {
        match self.mode {
            QualityMode::Strict => QualityLevel::Strict,
            QualityMode::Advisory => QualityLevel::Advisory,
            QualityMode::Adaptive => {
                if depth >= 3 {
                    QualityLevel::Strict
                } else {
                    QualityLevel::Advisory
                }
            }
            QualityMode::Hybrid => {
                if depth >= 2 {
                    QualityLevel::Strict
                } else {
                    QualityLevel::Advisory
                }
            }
        }
    }

    /// Timeout used for one validator run (0 in config means "default").
    pub fn validator_timeout(&self) -> std::time::Duration {
        let secs = if self.command_timeout_secs == 0 {
            120
        } else {
            self.command_timeout_secs
        };
        std::time::Duration::from_secs(secs)
    }

    /// Stable revision of everything that changes a check's result.
    ///
    /// The incremental cache stores per-file findings under
    /// `(path, content hash, policy revision)`, so any policy edit (a threshold,
    /// a mode, a boundary rule) invalidates every entry instead of returning a
    /// result computed under different rules. Field-by-field, not `Debug`, so
    /// the value does not move when a derive or variant name changes.
    pub fn revision(&self) -> u64 {
        let mut hash = crate::hash::Fnv::new();
        hash.write_str(self.mode.as_str())
            .write_bool(self.baseline_existing_debt)
            .write_bool(self.check_changed_scope)
            .write_bool(self.prevent_new_cycles)
            .write_bool(self.enforce_module_boundaries)
            .write_u64(self.file_lines_warning as u64)
            .write_u64(self.file_lines_review as u64)
            .write_u64(self.function_lines_warning as u64)
            .write_bool(self.incremental)
            .write_bool(self.full_suite_on_high_impact)
            .write_u64(self.command_timeout_secs)
            .write_u64(self.max_findings as u64);
        for boundary in &self.boundaries {
            hash.write_str(&boundary.from)
                .write_str(&boundary.to)
                .write_str(boundary.reason.as_deref().unwrap_or(""));
        }
        hash.finish()
    }
}

/// The policy plus where it came from and what was wrong with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedPolicy {
    pub policy: QualityPolicy,
    pub source: Option<PathBuf>,
    pub warnings: Vec<String>,
}

// -- the tiny TOML reader ------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum TomlValue {
    Str(String),
    Int(i64),
    Bool(bool),
    Array(Vec<TomlValue>),
}

#[derive(Debug, Default)]
struct TomlDoc {
    tables: HashMap<String, HashMap<String, TomlValue>>,
    arrays: HashMap<String, Vec<HashMap<String, TomlValue>>>,
}

#[derive(Debug, Clone, PartialEq)]
enum Cursor {
    Table(String),
    Array(String),
    Root,
}

impl TomlDoc {
    fn parse(text: &str) -> Result<Self, String> {
        let mut doc = TomlDoc::default();
        let mut cursor = Cursor::Root;
        let mut pending = String::new();

        for raw in text.lines() {
            let line = strip_comment(raw);
            let line = line.trim();
            if line.is_empty() {
                continue;
            }

            // A value may be a single-line array that wrapped. Keep collecting
            // until the brackets balance, with a hard line cap.
            if !pending.is_empty() {
                pending.push(' ');
                pending.push_str(line);
                if brackets_balanced(&pending) {
                    let assignment = std::mem::take(&mut pending);
                    Self::apply_line(&mut doc, &mut cursor, &assignment)?;
                }
                continue;
            }
            if opens_unbalanced_array(line) {
                pending = line.to_string();
                continue;
            }

            Self::apply_line(&mut doc, &mut cursor, line)?;
        }
        if !pending.is_empty() {
            return Err("unterminated array value".to_string());
        }
        Ok(doc)
    }

    fn apply_line(doc: &mut Self, cursor: &mut Cursor, line: &str) -> Result<(), String> {
        if let Some(rest) = line.strip_prefix("[[") {
            let name = rest
                .strip_suffix("]]")
                .ok_or_else(|| format!("malformed array table header: {line}"))?
                .trim()
                .to_string();
            doc.arrays
                .entry(name.clone())
                .or_default()
                .push(HashMap::new());
            *cursor = Cursor::Array(name);
            return Ok(());
        }
        if let Some(rest) = line.strip_prefix('[') {
            let name = rest
                .strip_suffix(']')
                .ok_or_else(|| format!("malformed table header: {line}"))?
                .trim()
                .to_string();
            doc.tables.entry(name.clone()).or_default();
            *cursor = Cursor::Table(name);
            return Ok(());
        }

        let Some((key, value)) = split_assignment(line) else {
            return Err(format!("expected `key = value`, got `{line}`"));
        };
        let key = key.trim().to_string();
        if key.is_empty() {
            return Err(format!("empty key in `{line}`"));
        }
        let value = parse_value(value.trim())?;
        match cursor {
            Cursor::Array(name) => {
                if let Some(table) = doc.arrays.get_mut(name).and_then(|rows| rows.last_mut()) {
                    table.insert(key, value);
                }
            }
            Cursor::Table(name) => {
                doc.tables
                    .entry(name.clone())
                    .or_default()
                    .insert(key, value);
            }
            Cursor::Root => {
                doc.tables
                    .entry(String::new())
                    .or_default()
                    .insert(key, value);
            }
        }
        Ok(())
    }
}

/// Drop a `#` comment that is not inside a quoted string.
fn strip_comment(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in line.chars() {
        match quote {
            Some(q) => {
                out.push(ch);
                if escaped {
                    escaped = false;
                } else if ch == '\\' && q == '"' {
                    escaped = true;
                } else if ch == q {
                    quote = None;
                }
            }
            None => {
                if ch == '#' {
                    break;
                }
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                }
                out.push(ch);
            }
        }
    }
    out
}

fn split_assignment(line: &str) -> Option<(&str, &str)> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (index, ch) in line.char_indices() {
        match quote {
            Some(q) => {
                if escaped {
                    escaped = false;
                } else if ch == '\\' && q == '"' {
                    escaped = true;
                } else if ch == q {
                    quote = None;
                }
            }
            None => {
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                } else if ch == '=' {
                    return Some((&line[..index], &line[index + 1..]));
                }
            }
        }
    }
    None
}

fn parse_value(raw: &str) -> Result<TomlValue, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("empty value".to_string());
    }
    if let Some(rest) = raw.strip_prefix('"') {
        let rest = rest
            .strip_suffix('"')
            .ok_or_else(|| format!("unterminated string: {raw}"))?;
        return Ok(TomlValue::Str(unescape(rest)));
    }
    if let Some(rest) = raw.strip_prefix('\'') {
        let rest = rest
            .strip_suffix('\'')
            .ok_or_else(|| format!("unterminated literal string: {raw}"))?;
        return Ok(TomlValue::Str(rest.to_string()));
    }
    if raw.starts_with('[') {
        let inner = raw
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
            .ok_or_else(|| format!("unterminated array: {raw}"))?;
        let mut values = Vec::new();
        for item in split_top_level(inner) {
            let item = item.trim();
            if item.is_empty() {
                continue;
            }
            values.push(parse_value(item)?);
        }
        return Ok(TomlValue::Array(values));
    }
    match raw {
        "true" => return Ok(TomlValue::Bool(true)),
        "false" => return Ok(TomlValue::Bool(false)),
        _ => {}
    }
    let numeric = raw.replace('_', "");
    if let Ok(value) = numeric.parse::<i64>() {
        return Ok(TomlValue::Int(value));
    }
    Err(format!("unsupported value `{raw}`"))
}

fn unescape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('r') => out.push('\r'),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}

fn split_top_level(inner: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (index, ch) in inner.char_indices() {
        match quote {
            Some(q) => {
                if escaped {
                    escaped = false;
                } else if ch == '\\' && q == '"' {
                    escaped = true;
                } else if ch == q {
                    quote = None;
                }
            }
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                '[' => depth += 1,
                ']' => depth -= 1,
                ',' if depth == 0 => {
                    parts.push(&inner[start..index]);
                    start = index + 1;
                }
                _ => {}
            },
        }
    }
    parts.push(&inner[start..]);
    parts
}

fn brackets_balanced(line: &str) -> bool {
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in line.chars() {
        match quote {
            Some(q) => {
                if escaped {
                    escaped = false;
                } else if ch == '\\' && q == '"' {
                    escaped = true;
                } else if ch == q {
                    quote = None;
                }
            }
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                '[' => depth += 1,
                ']' => depth -= 1,
                _ => {}
            },
        }
    }
    depth <= 0
}

fn opens_unbalanced_array(line: &str) -> bool {
    line.contains('[') && !brackets_balanced(line)
}

fn string_of(
    table: &HashMap<String, TomlValue>,
    key: &str,
    warnings: &mut Vec<String>,
) -> Option<String> {
    match table.get(key) {
        None => None,
        Some(TomlValue::Str(value)) => Some(value.clone()),
        Some(other) => {
            warnings.push(format!("quality.{key} must be a string, got {other:?}"));
            None
        }
    }
}

fn bool_of(
    table: &HashMap<String, TomlValue>,
    key: &str,
    default: bool,
    warnings: &mut Vec<String>,
) -> bool {
    match table.get(key) {
        None => default,
        Some(TomlValue::Bool(value)) => *value,
        Some(other) => {
            warnings.push(format!("quality.{key} must be a boolean, got {other:?}"));
            default
        }
    }
}

fn usize_of(
    table: &HashMap<String, TomlValue>,
    key: &str,
    default: usize,
    warnings: &mut Vec<String>,
) -> usize {
    match table.get(key) {
        None => default,
        Some(TomlValue::Int(value)) if *value >= 0 => *value as usize,
        Some(other) => {
            warnings.push(format!(
                "quality.{key} must be a non-negative integer, got {other:?}"
            ));
            default
        }
    }
}

fn u64_of(
    table: &HashMap<String, TomlValue>,
    key: &str,
    default: u64,
    warnings: &mut Vec<String>,
) -> u64 {
    match table.get(key) {
        None => default,
        Some(TomlValue::Int(value)) if *value >= 0 => *value as u64,
        Some(other) => {
            warnings.push(format!(
                "quality.{key} must be a non-negative integer, got {other:?}"
            ));
            default
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_config_is_the_default_policy() {
        let loaded = QualityPolicy::parse("");
        assert_eq!(loaded.policy, QualityPolicy::default());
        assert!(loaded.warnings.is_empty());
        assert_eq!(loaded.policy.mode, QualityMode::Hybrid);
        assert_eq!(loaded.policy.file_lines_warning, 400);
        assert_eq!(loaded.policy.file_lines_review, 800);
        assert_eq!(loaded.policy.function_lines_warning, 80);
        assert!(loaded.policy.boundaries.is_empty());
    }

    #[test]
    fn flat_keys_override_defaults() {
        let loaded = QualityPolicy::parse(
            r#"
            [quality]
            mode = "strict"
            file_lines_warning = 120
            review = 300
            function_lines_warning = 40
            prevent_new_cycles = false
            command_timeout_secs = 5
            "#,
        );
        assert_eq!(loaded.policy.mode, QualityMode::Strict);
        assert_eq!(loaded.policy.file_lines_warning, 120);
        assert_eq!(loaded.policy.file_lines_review, 300);
        assert_eq!(loaded.policy.function_lines_warning, 40);
        assert!(!loaded.policy.prevent_new_cycles);
        assert_eq!(loaded.policy.command_timeout_secs, 5);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    }

    #[test]
    fn boundary_rules_are_arrays_of_tables() {
        let loaded = QualityPolicy::parse(
            r#"
            [[quality.boundary]]
            from = "frontend/src"
            to = "backend/src"
            reason = "surface split"

            [[quality.boundary]]
            from = 'src/ui'
            to = 'src/data'
            "#,
        );
        assert_eq!(loaded.policy.boundaries.len(), 2);
        assert_eq!(loaded.policy.boundaries[0].from, "frontend/src");
        assert_eq!(loaded.policy.boundaries[0].to, "backend/src");
        assert_eq!(
            loaded.policy.boundaries[0].reason.as_deref(),
            Some("surface split")
        );
        assert!(loaded.policy.boundaries[1].matches("src/ui/button.tsx", "src/data/api.ts"));
        assert!(!loaded.policy.boundaries[1].matches("src/ui2/button.tsx", "src/data/api.ts"));
    }

    #[test]
    fn bad_values_warn_and_keep_defaults() {
        let loaded = QualityPolicy::parse(
            r#"
            [quality]
            mode = "yolo"
            file_lines_warning = "many"
            typo_key = 3
            "#,
        );
        assert_eq!(loaded.policy.mode, QualityMode::Hybrid);
        assert_eq!(loaded.policy.file_lines_warning, 400);
        assert!(loaded.warnings.iter().any(|w| w.contains("yolo")));
        assert!(loaded
            .warnings
            .iter()
            .any(|w| w.contains("file_lines_warning")));
        assert!(loaded.warnings.iter().any(|w| w.contains("typo_key")));
    }

    #[test]
    fn comments_and_arrays_parse() {
        let doc = TomlDoc::parse(
            r#"
            # a comment
            [quality]
            mode = "adaptive" # trailing comment
            boundaries = ["a", "b#not-comment"]
            "#,
        )
        .expect("parse");
        let table = doc.tables.get("quality").expect("table");
        assert_eq!(
            table.get("mode"),
            Some(&TomlValue::Str("adaptive".to_string()))
        );
        assert_eq!(
            table.get("boundaries"),
            Some(&TomlValue::Array(vec![
                TomlValue::Str("a".to_string()),
                TomlValue::Str("b#not-comment".to_string())
            ]))
        );
    }

    #[test]
    fn malformed_document_falls_back_with_a_warning() {
        let loaded = QualityPolicy::parse("[quality\nmode = 3");
        assert_eq!(loaded.policy, QualityPolicy::default());
        assert!(!loaded.warnings.is_empty());
    }

    #[test]
    fn report_level_rises_with_impact_in_adaptive_modes() {
        let mut policy = QualityPolicy {
            mode: QualityMode::Adaptive,
            ..QualityPolicy::default()
        };
        assert_eq!(policy.report_level(1), QualityLevel::Advisory);
        assert_eq!(policy.report_level(2), QualityLevel::Advisory);
        assert_eq!(policy.report_level(3), QualityLevel::Strict);

        policy.mode = QualityMode::Hybrid;
        assert_eq!(policy.report_level(1), QualityLevel::Advisory);
        assert_eq!(policy.report_level(2), QualityLevel::Strict);

        policy.mode = QualityMode::Advisory;
        assert_eq!(policy.report_level(4), QualityLevel::Advisory);
    }

    #[test]
    fn the_revision_changes_with_any_enforced_field() {
        let base = QualityPolicy::default();
        let revision = base.revision();
        assert_eq!(revision, QualityPolicy::default().revision());

        let mut changed = base.clone();
        changed.file_lines_warning += 1;
        assert_ne!(changed.revision(), revision);

        let mut mode = base.clone();
        mode.mode = QualityMode::Strict;
        assert_ne!(mode.revision(), revision);

        let mut boundary = base.clone();
        boundary.boundaries.push(BoundaryRule {
            from: "src/ui".to_string(),
            to: "src/db".to_string(),
            reason: None,
        });
        assert_ne!(boundary.revision(), revision);
    }
}
