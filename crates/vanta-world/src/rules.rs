//! Rules: constraints the world observes and reports, but never enforces.
//!
//! A rule here is a statement the world can answer questions about — "is any
//! agent in a `READ_ONLY` scope holding a write tool?", "does this claim violate
//! what its scope allows?" — and nothing more. Enforcement belongs to the
//! harness, which owns the lifecycle and can actually stop an agent.
//!
//! That boundary is why a rule has a *scope* and not just a kind. `READ_ONLY`
//! means something different for an agent working in a scratch directory than for
//! one working in a package's public API, and a rule that cannot express the
//! difference cannot be checked.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use vanta_core::EntityId;

/// A constraint, scoped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub kind: RuleKind,
    /// What the rule applies to. A domain name, a path prefix, or `"*"`.
    pub scope: String,
    /// Free-form parameter — a tool name, a test command.
    pub detail: Option<String>,
}

impl Rule {
    pub fn new(kind: RuleKind, scope: impl Into<String>) -> Self {
        Rule {
            kind,
            scope: scope.into(),
            detail: None,
        }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Whether this rule covers something in `scope`.
    ///
    /// Prefix matching on path-like scopes and equality on domain-like ones, with
    /// `"*"` matching everything. Prefix rather than substring, because
    /// `src/auth` must not match `src/author`.
    ///
    /// An empty `scope` matches nothing, *including* `"*"`. A package with no
    /// files has no scope, and matching a wildcard there would apply the entire
    /// rule set to a package that is about no code at all — freezing an agent's
    /// work over a question that touches no source.
    pub fn covers(&self, scope: &str) -> bool {
        if scope.is_empty() {
            return false;
        }
        if self.scope == "*" {
            return true;
        }
        if self.scope.is_empty() {
            return false;
        }
        scope == self.scope
            || (scope.starts_with(&self.scope) && scope[self.scope.len()..].starts_with('/'))
    }
}

/// The constraints VANTA knows how to check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum RuleKind {
    /// The agent may not modify anything in scope.
    ReadOnly,
    /// The agent must run this before finishing.
    MandatoryTests,
    /// Only these agents may write in scope. `detail` lists them.
    ExclusiveWrite,
    /// The agent must not exceed this many files. `detail` is the count.
    FileBudget,
    /// A free-form instruction, carried so it reaches the package.
    Advisory,
}

/// A rule check that came back negative.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuleViolation {
    pub kind: RuleKind,
    pub scope: String,
    /// The agent the violation is about, when it is about one.
    pub agent: Option<String>,
    pub detail: String,
}

/// The active rule set.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RuleSet {
    rules: Vec<Rule>,
}

impl RuleSet {
    pub fn new() -> Self {
        RuleSet::default()
    }

    pub fn len(&self) -> usize {
        self.rules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub fn rules(&self) -> &[Rule] {
        &self.rules
    }

    /// Add a rule, ignoring an exact duplicate.
    ///
    /// Idempotent because rules arrive from configuration reloads and from
    /// per-task overlays, and a duplicate would make a violation report name the
    /// same rule twice.
    pub fn add(&mut self, rule: Rule) -> bool {
        if self.rules.contains(&rule) {
            return false;
        }
        self.rules.push(rule);
        true
    }

    pub fn remove(&mut self, kind: RuleKind, scope: &str) -> bool {
        let before = self.rules.len();
        self.rules.retain(|r| !(r.kind == kind && r.scope == scope));
        self.rules.len() != before
    }

    /// Rules that cover a scope, most specific first.
    ///
    /// Specificity order matters: a `READ_ONLY` on `src/auth` and a `FileBudget`
    /// on `*` both apply inside `src/auth`, and neither is more true than the
    /// other — but a reader needs a stable order to report them in.
    pub fn applicable(&self, scope: &str) -> Vec<&Rule> {
        let mut out: Vec<&Rule> = self.rules.iter().filter(|r| r.covers(scope)).collect();
        out.sort_by_key(|r| (r.scope == "*", std::cmp::Reverse(r.scope.len())));
        out
    }

    /// Whether a scope is read-only.
    ///
    /// The permissive direction is deliberate: an unknown scope is *not* read-only,
    /// so a misconfigured rule set cannot silently freeze the whole project. A
    /// rule system that fails closed by default makes every typo a deadlock.
    pub fn is_read_only(&self, scope: &str) -> bool {
        self.applicable(scope)
            .iter()
            .any(|r| r.kind == RuleKind::ReadOnly)
    }

    /// Whether a tool is permitted in a scope.
    ///
    /// A `READ_ONLY` rule's `detail` names the tools that remain allowed, so a
    /// read-only agent can still read and search.
    pub fn tool_permitted(&self, scope: &str, tool: &str) -> bool {
        for rule in self.applicable(scope) {
            if rule.kind != RuleKind::ReadOnly {
                continue;
            }
            match &rule.detail {
                // A read-only rule with no allow-list permits only reads.
                None => return !tool.starts_with("write_") && !tool.starts_with("edit_"),
                Some(allowed) => {
                    if !allowed.split(',').any(|t| t.trim() == tool) {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// The file budget for a scope, if one applies.
    pub fn file_budget(&self, scope: &str) -> Option<u64> {
        self.applicable(scope)
            .iter()
            .filter_map(|r| r.detail.as_ref())
            .filter(|_| {
                self.applicable(scope)
                    .iter()
                    .any(|r| r.kind == RuleKind::FileBudget)
            })
            .find_map(|d| d.trim().parse().ok())
    }

    /// The agents permitted to write in a scope.
    ///
    /// Empty means unrestricted, and an `EXCLUSIVE_WRITE` rule with no `detail`
    /// means nobody — an allow-list that names nobody is not an allow-list.
    pub fn writers(&self, scope: &str) -> Option<BTreeSet<String>> {
        let mut writers: BTreeSet<String> = BTreeSet::new();
        let mut found = false;
        for rule in self.applicable(scope) {
            if rule.kind != RuleKind::ExclusiveWrite {
                continue;
            }
            found = true;
            if let Some(detail) = &rule.detail {
                writers.extend(
                    detail
                        .split(',')
                        .map(|t| t.trim().to_string())
                        .filter(|t| !t.is_empty()),
                );
            }
        }
        if found {
            Some(writers)
        } else {
            None
        }
    }

    /// Check one agent's write against the rules.
    pub fn check_write(&self, agent: &str, scope: &str) -> Vec<RuleViolation> {
        let mut violations = Vec::new();
        if self.is_read_only(scope) {
            violations.push(RuleViolation {
                kind: RuleKind::ReadOnly,
                scope: scope.to_string(),
                agent: Some(agent.to_string()),
                detail: "this scope is read-only".into(),
            });
        }
        if let Some(writers) = self.writers(scope) {
            if !writers.contains(agent) {
                violations.push(RuleViolation {
                    kind: RuleKind::ExclusiveWrite,
                    scope: scope.to_string(),
                    agent: Some(agent.to_string()),
                    detail: format!("{agent} is not among the permitted writers"),
                });
            }
        }
        violations
    }

    /// Check a task's footprint against the rules.
    pub fn check_footprint(&self, scope: &str, files: usize) -> Vec<RuleViolation> {
        let mut violations = Vec::new();
        if let Some(budget) = self.file_budget(scope) {
            if files as u64 > budget {
                violations.push(RuleViolation {
                    kind: RuleKind::FileBudget,
                    scope: scope.to_string(),
                    agent: None,
                    detail: format!("{files} files exceeds the budget of {budget}"),
                });
            }
        }
        violations
    }

    /// The tests a scope must run, from its `MANDATORY_TESTS` rules.
    pub fn required_tests(&self, scope: &str) -> Vec<String> {
        self.applicable(scope)
            .iter()
            .filter(|r| r.kind == RuleKind::MandatoryTests)
            .filter_map(|r| r.detail.clone())
            .collect()
    }

    /// Every distinct scope the set constrains.
    pub fn scopes(&self) -> BTreeSet<String> {
        self.rules.iter().map(|r| r.scope.clone()).collect()
    }

    pub fn clear(&mut self) {
        self.rules.clear();
    }
}

/// Translate a scope string into the domains a context package would read.
pub fn scopes_of(resources: &[EntityId]) -> BTreeSet<String> {
    resources.iter().map(|r| r.raw().to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_only(scope: &str) -> Rule {
        Rule::new(RuleKind::ReadOnly, scope)
    }

    fn set_with(rules: Vec<Rule>) -> RuleSet {
        let mut set = RuleSet::new();
        for rule in rules {
            set.add(rule);
        }
        set
    }

    #[test]
    fn a_rule_applies_to_its_own_scope() {
        let set = set_with(vec![read_only("src/auth")]);
        assert!(set.is_read_only("src/auth"));
    }

    #[test]
    fn a_rule_applies_below_its_scope() {
        let set = set_with(vec![read_only("src/auth")]);
        assert!(set.is_read_only("src/auth/token.rs"));
    }

    #[test]
    fn a_rule_does_not_apply_to_a_similarly_named_sibling() {
        // `src/auth` must not match `src/author`; a substring match would freeze
        // an unrelated package.
        let set = set_with(vec![read_only("src/auth")]);
        assert!(!set.is_read_only("src/author"));
    }

    #[test]
    fn a_star_scope_applies_everywhere() {
        let set = set_with(vec![read_only("*")]);
        assert!(set.is_read_only("anything/at/all"));
    }

    #[test]
    fn an_uncovered_scope_is_not_read_only() {
        // Failing closed here would make one misconfigured rule freeze the project.
        let set = set_with(vec![read_only("src/auth")]);
        assert!(!set.is_read_only("src/db"));
    }

    #[test]
    fn a_read_only_scope_refuses_a_write_tool() {
        let set = set_with(vec![read_only("src/auth")]);
        assert!(!set.tool_permitted("src/auth", "write_file"));
        assert!(!set.tool_permitted("src/auth", "edit_file"));
    }

    #[test]
    fn a_read_only_scope_still_permits_reading() {
        let set = set_with(vec![read_only("src/auth")]);
        assert!(set.tool_permitted("src/auth", "read_file"));
        assert!(set.tool_permitted("src/auth", "search"));
    }

    #[test]
    fn a_read_only_rule_can_allowlist_tools() {
        let set = set_with(vec![
            read_only("src/auth").with_detail("read_file, run_tests")
        ]);
        assert!(set.tool_permitted("src/auth", "run_tests"));
        assert!(!set.tool_permitted("src/auth", "search"), "not on the list");
        assert!(!set.tool_permitted("src/auth", "write_file"));
    }

    #[test]
    fn a_wildcard_read_only_propagates_into_a_sub_scope() {
        let set = set_with(vec![read_only("*")]);
        assert!(!set.tool_permitted("src/anything", "write_file"));
    }

    #[test]
    fn a_write_outside_a_read_only_scope_is_permitted() {
        let set = set_with(vec![read_only("src/auth")]);
        assert!(set.tool_permitted("src/db", "write_file"));
    }

    #[test]
    fn an_duplicate_rule_is_not_added_twice() {
        // Rules arrive from config reloads and per-task overlays; a duplicate
        // would make a violation report name the same rule twice.
        let mut set = RuleSet::new();
        assert!(set.add(read_only("src/auth")));
        assert!(!set.add(read_only("src/auth")));
        assert_eq!(set.len(), 1);
    }

    #[test]
    fn a_rule_can_be_removed() {
        let mut set = set_with(vec![read_only("src/auth")]);
        assert!(set.remove(RuleKind::ReadOnly, "src/auth"));
        assert!(set.is_empty());
        assert!(!set.remove(RuleKind::ReadOnly, "src/auth"));
    }

    #[test]
    fn a_read_only_write_is_reported_with_the_agent_named() {
        let set = set_with(vec![read_only("src/auth")]);
        let violations = set.check_write("a1", "src/auth/token.rs");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].kind, RuleKind::ReadOnly);
        assert_eq!(violations[0].agent.as_deref(), Some("a1"));
        assert_eq!(violations[0].scope, "src/auth/token.rs");
    }

    #[test]
    fn an_exclusive_write_rule_names_the_permitted_agents() {
        let set = set_with(vec![
            Rule::new(RuleKind::ExclusiveWrite, "src/auth").with_detail("a1, a2")
        ]);
        let writers = set.writers("src/auth").expect("restricted");
        assert!(writers.contains("a1") && writers.contains("a2"));
        assert!(set.check_write("a1", "src/auth").is_empty());
        let violations = set.check_write("a3", "src/auth");
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].kind, RuleKind::ExclusiveWrite);
    }

    #[test]
    fn an_exclusive_write_rule_with_no_allowlist_permits_nobody() {
        // An allow-list naming nobody is not an allow-list, and treating it as
        // unrestricted would silently disable the rule.
        let set = set_with(vec![Rule::new(RuleKind::ExclusiveWrite, "src/auth")]);
        assert_eq!(set.writers("src/auth").expect("restricted").len(), 0);
        assert_eq!(set.check_write("a1", "src/auth").len(), 1);
    }

    #[test]
    fn an_unrestricted_scope_has_no_writer_set() {
        let set = set_with(vec![read_only("src/auth")]);
        assert!(set.writers("src/db").is_none(), "unrestricted is not empty");
    }

    #[test]
    fn a_file_budget_is_reported_only_when_exceeded() {
        let set = set_with(vec![Rule::new(RuleKind::FileBudget, "*").with_detail("5")]);
        assert_eq!(set.file_budget("src/a.rs"), Some(5));
        assert!(set.check_footprint("src/a.rs", 3).is_empty());
        let violations = set.check_footprint("src/a.rs", 9);
        assert_eq!(violations.len(), 1);
        assert_eq!(violations[0].kind, RuleKind::FileBudget);
        assert!(violations[0].detail.contains('9') && violations[0].detail.contains('5'));
    }

    #[test]
    fn a_malformed_budget_is_ignored_rather_than_treated_as_zero() {
        // Zero would fail every footprint, which reads as a broken engine.
        let set = set_with(vec![
            Rule::new(RuleKind::FileBudget, "*").with_detail("many")
        ]);
        assert!(set.check_footprint("src/a.rs", 1_000).is_empty());
    }

    #[test]
    fn required_tests_are_collected_for_a_scope() {
        let set = set_with(vec![
            Rule::new(RuleKind::MandatoryTests, "src/auth").with_detail("cargo test -p auth"),
            Rule::new(RuleKind::MandatoryTests, "*").with_detail("cargo fmt --check"),
        ]);
        let mut required = set.required_tests("src/auth");
        required.sort();
        assert_eq!(required, vec!["cargo fmt --check", "cargo test -p auth"]);
        assert_eq!(set.required_tests("src/db"), vec!["cargo fmt --check"]);
    }

    #[test]
    fn a_more_specific_rule_is_reported_first() {
        let set = set_with(vec![
            read_only("*"),
            Rule::new(RuleKind::FileBudget, "*").with_detail("5"),
            read_only("src/auth"),
        ]);
        let applicable: Vec<&str> = set
            .applicable("src/auth")
            .iter()
            .map(|r| r.scope.as_str())
            .collect();
        assert_eq!(applicable[0], "src/auth", "the specific one leads");
    }

    #[test]
    fn scopes_are_listed_in_order() {
        let set = set_with(vec![read_only("src/b"), read_only("src/a")]);
        let scopes: Vec<String> = set.scopes().into_iter().collect();
        assert_eq!(scopes, vec!["src/a", "src/b"]);
    }

    #[test]
    fn an_empty_rule_set_permits_everything() {
        let set = RuleSet::new();
        assert!(set.is_empty());
        assert!(set.is_read_only("anything") == false);
        assert!(set.tool_permitted("anything", "write_file"));
        assert!(set.check_write("a1", "anything").is_empty());
    }

    #[test]
    fn clearing_removes_every_rule() {
        let mut set = set_with(vec![read_only("src/auth")]);
        set.clear();
        assert!(set.is_empty());
        assert!(set.tool_permitted("src/auth", "write_file"));
    }

    #[test]
    fn resource_scopes_are_listed_in_order() {
        let scopes = scopes_of(&[EntityId::new(0, 3), EntityId::new(0, 1)]);
        assert_eq!(scopes.len(), 2);
        assert_eq!(scopes.iter().next().map(|s| s.as_str()), Some("1"));
    }
}
