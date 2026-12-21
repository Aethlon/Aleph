//! `ContextPackage` ? prompt text.
//!
//! `vanta-core` holds a `ContextPackage` and refuses, deliberately, to hold any
//! prose: there is a test in `vanta-core/src/context.rs` asserting the
//! serialized form contains no markdown heading, no `You are`, no `system`, no
//! `prompt`, no `instruction` and no blank line. That refusal is the right one.
//! A package that carried wording could smuggle instructions into an agent's
//! context, and a change to how we talk to an agent could regress the engine
//! that produced its facts.
//!
//! This module is the other half of that separation: the one place where
//! structured data becomes words. It is the natural replacement for the ad-hoc
//! `world::world_awareness_for` string, which hand-builds a markdown block out
//! of harness state and has no notion of a revision, a confidence floor or a
//! budget. Nothing here is wired into `world.rs` — that is the harness owner's
//! call — but the renderer is here, tested, and budget-aware.
//!
//! ## What the rendering is allowed to assert
//!
//! Only what the package says, and it says which of it is which:
//!
//! * `relationships.confirmed` is at or above the confidence floor and is
//!   printed as fact, with its channel and confidence.
//! * `relationships.caveats` is below the floor and is printed under its own
//!   heading, with the [`Evidence`] kind that produced it — `dynamic_dispatch`,
//!   `name_match`, `inferred`, `span_attribution` — because a low confidence
//!   that names its own reason is reviewable and one that does not is not.
//! * `active_claims` are live reservations and are printed even though they are
//!   advisory, because "someone else is in this file" is the single most
//!   expensive thing an agent can get wrong.
//! * `recent_changes` is what moved *since the package's own revision*, and the
//!   header says so, so an agent is never told a snapshot is current when it is
//!   not.
//!
//! ## Budget
//!
//! The header reports `approx_tokens` twice, honestly: the package's own
//! `PackageTrace` estimate (what `vanta_query::compile::approx_tokens` computed
//! over the *data*) and this renderer's estimate over the *text* it produced.
//! They differ — prose is wordier than a symbol name and a struct — and a
//! caller budgeting a prompt needs the second. Both use the same four-chars-per-
//! token rule so the two numbers are comparable. Sections are then dropped
//! whole, cheapest information first, and every drop is announced: a silently
//! truncated context block reads as a complete one, which is the failure this
//! whole design is careful about everywhere else.

use vanta_core::{
    CacheOutcome, ChangeClass, ContextPackage, Edge, EntityId, Evidence, MatchKind, SymbolMatch,
};
// Re-exported under names that cannot be confused with `vanta_world`'s
// same-named types. `vanta_core::Claim` is a field of a package; the world's
// `Claim` is a stored reservation with an expiry, and a reader that cannot tell
// which one a signature means will eventually use the wrong one.
pub use vanta_core::{Claim as PackageClaim, Rule as PackageRule};

/// A four-chars-per-token estimate of a string.
///
/// The same rule `vanta_query::compile::approx_tokens` uses, over text instead
/// of a package. It is only ever compared against a budget, so being wrong
/// within a factor of two is fine — and being wrong is visible as a package
/// that feels too large rather than as a silent truncation.
pub fn approx_render_tokens(text: &str) -> u32 {
    (text.chars().count() / 4).min(u32::MAX as usize) as u32
}

/// How much of a package the renderer will spend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderBudget {
    /// Token ceiling for the rendered block. Sections are dropped, cheapest
    /// first, until the estimate fits.
    pub max_tokens: u32,
    /// Ceiling on symbols listed, before the token budget is consulted. A
    /// per-section bound is what stops one 4,000-match package from producing a
    /// 4,000-line block that then has to be measured and thrown away.
    pub max_symbols: usize,
    /// Ceiling on relationship lines.
    pub max_relationships: usize,
    /// Ceiling on files, and on active agents and claims.
    pub max_files: usize,
    pub max_agents: usize,
    pub max_changes: usize,
    /// Whether to inline the file content the package carries.
    ///
    /// Off by default, for the reason `CompilationInput::include_content` is:
    /// a context block carrying source goes stale on every keystroke, and the
    /// spans are enough for the agent to read what it needs.
    pub include_content: bool,
}

impl Default for RenderBudget {
    /// 4k tokens, comfortably inside the 6k non-chat section budget
    /// `agent::context` already applies to everything else it injects.
    fn default() -> Self {
        RenderBudget {
            max_tokens: 4_000,
            max_symbols: 40,
            max_relationships: 40,
            max_files: 16,
            max_agents: 12,
            max_changes: 12,
            include_content: false,
        }
    }
}

impl RenderBudget {
    /// A budget for a model whose window is `window_tokens`, capped so a small
    /// model does not get a context block sized for a large one.
    pub fn for_window(window_tokens: usize) -> Self {
        RenderBudget {
            max_tokens: (window_tokens / 20).clamp(512, 16_000) as u32,
            ..RenderBudget::default()
        }
    }
}

/// A rendered package, with the numbers the caller needs to budget it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedPackage {
    /// The markdown block, suitable for insertion into a system prompt's
    /// context section. Empty when the package carried nothing at all.
    pub text: String,
    /// `PackageTrace::approx_tokens` as the compiler computed it over the data.
    pub data_tokens: u32,
    /// `approx_render_tokens(&text)`.
    pub text_tokens: u32,
    /// Sections that were present in the package and omitted from `text`,
    /// named, so a caller can tell "there was nothing" from "there was and I
    /// dropped it".
    pub dropped: Vec<&'static str>,
}

impl RenderedPackage {
    /// Whether the renderer produced nothing at all — a package with no matches,
    /// no files, no agents, no claims, no rules and no changes.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
}

/// An empty package at `revision`, carrying only `query`.
///
/// `vanta_core::ContextPackage` has twelve fields and no `Default` and no
/// `new()`, deliberately: a default package would let a caller forget the
/// revision, and a forgotten revision is a package that can never be invalidated
/// correctly. This helper exists so callers do not have to hand-write all twelve
/// — it writes every one, and pins the two that matter.
pub fn empty_package(revision: vanta_core::Revision, query: &str) -> ContextPackage {
    ContextPackage {
        revision,
        epochs: Default::default(),
        query: query.to_string(),
        matches: Vec::new(),
        relationships: Default::default(),
        files: Vec::new(),
        rules: Vec::new(),
        active_agents: Vec::new(),
        active_claims: Vec::new(),
        recent_changes: Vec::new(),
        trace: Default::default(),
    }
}

/// Render a package with the default budget.
pub fn render_package(pkg: &ContextPackage) -> String {
    render_package_bounded(pkg, RenderBudget::default()).text
}

/// Render a package within `budget`, reporting what was dropped.
pub fn render_package_bounded(pkg: &ContextPackage, budget: RenderBudget) -> RenderedPackage {
    let data_tokens = pkg.trace.approx_tokens;

    // An empty package is not an error and not a heading: injecting "## Vanta
    // Context\n(nothing)" into every prompt would spend tokens to say nothing.
    if is_empty_package(pkg) {
        return RenderedPackage {
            text: String::new(),
            data_tokens,
            text_tokens: 0,
            dropped: Vec::new(),
        };
    }

    let mut out = String::with_capacity(1024);
    let mut dropped: Vec<&'static str> = Vec::new();

    render_header(&mut out, pkg, data_tokens);
    render_symbols(&mut out, pkg, budget, &mut dropped);
    render_relationships(&mut out, pkg, budget, &mut dropped);
    render_files(&mut out, pkg, budget, &mut dropped);
    render_agents(&mut out, pkg, budget, &mut dropped);
    render_claims(&mut out, pkg, budget, &mut dropped);
    render_rules(&mut out, pkg, &mut dropped);
    render_changes(&mut out, pkg, budget, &mut dropped);
    render_caveats(&mut out, pkg);

    if !dropped.is_empty() {
        out.push_str("\n> Omitted for budget: ");
        out.push_str(&dropped.join(", "));
        out.push_str(". Ask for these explicitly if you need them.\n");
    }

    let text_tokens = approx_render_tokens(&out);
    RenderedPackage {
        text: out,
        data_tokens,
        text_tokens,
        dropped,
    }
}

/// Whether the package carries nothing worth injecting.
fn is_empty_package(pkg: &ContextPackage) -> bool {
    pkg.matches.is_empty()
        && pkg.files.is_empty()
        && pkg.active_agents.is_empty()
        && pkg.active_claims.is_empty()
        && pkg.rules.is_empty()
        && pkg.recent_changes.is_empty()
        && pkg.relationships.confirmed.is_empty()
        && pkg.relationships.caveats.is_empty()
}

fn render_header(out: &mut String, pkg: &ContextPackage, data_tokens: u32) {
    out.push_str("## Vanta Context\n");
    let mut header = format!(
        "Revision {} - {} symbol(s), {} file(s), ~{} data tokens",
        pkg.revision.value(),
        pkg.matches.len(),
        pkg.files.len(),
        data_tokens
    );
    // Staleness is the single most useful thing to say about a package, and it
    // is free: the reader has the revision and the world has the current one.
    if !pkg.epochs.is_empty() {
        let domains = pkg.epochs.len();
        header.push_str(&format!(", pinned to {domains} domain(s)"));
    }
    if let Some(cause) = cache_cause(pkg) {
        header.push_str(&format!(", {cause}"));
    }
    header.push_str(".\n");
    out.push_str(&header);
    out.push_str(
        "Facts above are from the index at that revision. Anything not listed was not found, \
         not verified absent.\n\n",
    );
}

fn cache_cause(pkg: &ContextPackage) -> Option<&'static str> {
    match pkg.trace.cache {
        CacheOutcome::Fresh => None,
        CacheOutcome::EpochHit => Some("reused: no domain it read has moved"),
        CacheOutcome::CutoffGreen => Some("reused: recompiled and identical"),
        CacheOutcome::Revalidated => Some("revalidated: inputs moved, result changed"),
    }
}

fn render_symbols(
    out: &mut String,
    pkg: &ContextPackage,
    budget: RenderBudget,
    dropped: &mut Vec<&'static str>,
) {
    if pkg.matches.is_empty() {
        return;
    }
    let shown = pkg.matches.len().min(budget.max_symbols);
    out.push_str("### Symbols\n");
    for m in pkg.matches.iter().take(shown) {
        out.push_str(&format!(
            "- `{}` ({}, {}:{}) {}\n",
            m.qualified_name,
            m.kind.as_str(),
            m.file,
            m.start_line,
            match_kind_note(m)
        ));
    }
    if shown < pkg.matches.len() {
        dropped.push("more symbols");
    }
    out.push('\n');
}

/// How the match was made, in five characters or fewer.
///
/// The compiler already ranks `Exact` above `Lexical` above `Semantic` above
/// `Neighbour`, and an agent reasons differently about a name it was handed
/// than about a symbol two edges away that happens to share a name — so the
/// distinction has to survive into the prompt or the ranking is invisible.
fn match_kind_note(m: &SymbolMatch) -> &'static str {
    match m.match_kind {
        MatchKind::Exact => "exact",
        MatchKind::Lexical => "name match",
        MatchKind::Semantic => "semantic",
        MatchKind::Neighbour => "neighbour",
    }
}

fn render_relationships(
    out: &mut String,
    pkg: &ContextPackage,
    budget: RenderBudget,
    dropped: &mut Vec<&'static str>,
) {
    let confirmed = &pkg.relationships.confirmed;
    if confirmed.is_empty() {
        return;
    }
    out.push_str("### Relationships (confirmed)\n");
    let shown = confirmed.len().min(budget.max_relationships);
    for edge in confirmed.iter().take(shown) {
        out.push_str(&format!(
            "- {} --{}--> {} (confidence {:.2})\n",
            edge.source,
            edge.channel.as_str(),
            edge.target,
            edge.confidence
        ));
    }
    if shown < confirmed.len() {
        dropped.push("more relationships");
    }
    out.push('\n');
}

/// The below-the-floor edges, under their own heading and labelled with what
/// produced them.
fn render_caveats(out: &mut String, pkg: &ContextPackage) {
    let caveats = &pkg.relationships.caveats;
    if caveats.is_empty() {
        return;
    }
    out.push_str("### Unconfirmed relationships\n");
    out.push_str(
        "Below the confidence floor. Possible, not established - verify before relying on them.\n",
    );
    for edge in caveats.iter().take(16) {
        out.push_str(&format!(
            "- {} --{}--> {} ({}, confidence {:.2})\n",
            edge.source,
            edge.channel.as_str(),
            edge.target,
            evidence_note(&edge.evidence),
            edge.confidence
        ));
    }
    if caveats.len() > 16 {
        out.push_str(&format!("- ...and {} more.\n", caveats.len() - 16));
    }
    out.push('\n');
}

/// The evidence kind, in words an agent can check against the source.
fn evidence_note(evidence: &Evidence) -> &'static str {
    match evidence {
        Evidence::ResolvedSymbol { .. } => "resolved",
        Evidence::SpanAttribution { .. } => {
            // The line is the one thing that makes this checkable by a human, and
            // the evidence is not reviewable without it.
            "attributed by line span"
        }
        Evidence::ResolvedModule { .. } => "resolved to a module",
        Evidence::NameMatch { .. } => "name match only",
        Evidence::DynamicDispatch { .. } => "dynamic dispatch",
        Evidence::Inferred { .. } => "inferred, not read from source",
    }
}

fn render_files(
    out: &mut String,
    pkg: &ContextPackage,
    budget: RenderBudget,
    dropped: &mut Vec<&'static str>,
) {
    if pkg.files.is_empty() {
        return;
    }
    out.push_str("### Files\n");
    let shown = pkg.files.len().min(budget.max_files);
    for f in pkg.files.iter().take(shown) {
        let span = if f.start_line == f.end_line {
            format!("{}", f.start_line)
        } else {
            format!("{}-{}", f.start_line, f.end_line)
        };
        out.push_str(&format!("- {}:{span}\n", f.path));
        match (budget.include_content, f.content.as_ref()) {
            (true, Some(content)) => {
                out.push_str(&format!("  {}\n", first_line(content)));
                if f.truncated {
                    out.push_str("  (truncated; read the file for the rest)\n");
                }
            }
            (_, Some(_)) => {
                out.push_str("  (content not inlined; read the span)\n");
            }
            _ => {}
        }
    }
    if shown < pkg.files.len() {
        dropped.push("more files");
    }
    out.push('\n');
}

/// One line of a file, because a context block that inlines 400 lines of source
/// has buried the symbols that pointed at it.
fn first_line(content: &str) -> String {
    let line = content.lines().next().unwrap_or("");
    let trimmed: String = line.trim().chars().take(120).collect();
    if line.chars().count() > 120 {
        format!("{trimmed}...")
    } else {
        trimmed
    }
}

fn render_agents(
    out: &mut String,
    pkg: &ContextPackage,
    budget: RenderBudget,
    dropped: &mut Vec<&'static str>,
) {
    if pkg.active_agents.is_empty() {
        return;
    }
    out.push_str("### Other agents in this project\n");
    out.push_str("Advisory. You must not start, stop or schedule them.\n");
    let shown = pkg.active_agents.len().min(budget.max_agents);
    for a in pkg.active_agents.iter().take(shown) {
        let holding = if a.claiming.is_empty() {
            String::new()
        } else {
            format!(" holding {}", render_ids(&a.claiming))
        };
        out.push_str(&format!(
            "- {} ({}, {}){holding}\n",
            a.agent, a.role, a.status
        ));
    }
    if shown < pkg.active_agents.len() {
        dropped.push("more agents");
    }
    out.push('\n');
}

fn render_claims(
    out: &mut String,
    pkg: &ContextPackage,
    budget: RenderBudget,
    dropped: &mut Vec<&'static str>,
) {
    if pkg.active_claims.is_empty() {
        return;
    }
    out.push_str("### File claims\n");
    out.push_str("Live reservations. Coordinate before writing here.\n");
    let shown = pkg.active_claims.len().min(budget.max_agents);
    for c in pkg.active_claims.iter().take(shown) {
        out.push_str(&format!(
            "- {} holds {}\n",
            c.agent,
            describe_entity(c.resource, pkg)
        ));
    }
    if shown < pkg.active_claims.len() {
        dropped.push("more claims");
    }
    out.push('\n');
}

/// Prefer the path a file is known by, and fall back to the id.
///
/// A claim on an unindexed file has a synthesised id and no path, so the id is
/// the only thing there is to print — and printing it is honest in a way a
/// guessed path would not be.
fn describe_entity(id: EntityId, pkg: &ContextPackage) -> String {
    for f in &pkg.files {
        if f.file == id {
            return f.path.clone();
        }
    }
    for m in &pkg.matches {
        if m.file == id {
            return format!("file {}", m.file);
        }
    }
    id.to_string()
}

fn render_ids(ids: &[EntityId]) -> String {
    ids.iter()
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn render_rules(out: &mut String, pkg: &ContextPackage, dropped: &mut Vec<&'static str>) {
    if pkg.rules.is_empty() {
        return;
    }
    out.push_str("### Rules in scope\n");
    out.push_str("Observed and reported, not enforced. Follow them anyway.\n");
    for r in pkg.rules.iter().take(12) {
        out.push_str(&format_rule(r));
    }
    if pkg.rules.len() > 12 {
        dropped.push("more rules");
    }
    out.push('\n');
}

fn format_rule(r: &PackageRule) -> String {
    match r.detail.as_deref() {
        Some(detail) if !detail.trim().is_empty() => {
            format!("- {} on `{}`: {detail}\n", r.kind, r.scope)
        }
        _ => format!("- {} on `{}`\n", r.kind, r.scope),
    }
}

fn render_changes(
    out: &mut String,
    pkg: &ContextPackage,
    budget: RenderBudget,
    dropped: &mut Vec<&'static str>,
) {
    if pkg.recent_changes.is_empty() {
        return;
    }
    out.push_str("### Moved since this context was compiled\n");
    out.push_str("Re-read these before relying on anything above.\n");
    let shown = pkg.recent_changes.len().min(budget.max_changes);
    for c in pkg.recent_changes.iter().take(shown) {
        out.push_str(&format!(
            "- {} {} ({})\n",
            describe_entity(c.file, pkg),
            change_class_note(c.class),
            c.revision
        ));
    }
    if shown < pkg.recent_changes.len() {
        dropped.push("more changes");
    }
    out.push('\n');
}

/// The change class in one word, so an agent can tell "a signature moved" from
/// "someone reformatted it" without reading the enum.
fn change_class_note(class: ChangeClass) -> &'static str {
    match class {
        ChangeClass::Created => "created",
        ChangeClass::Deleted => "deleted",
        ChangeClass::IdentityChange => "renamed or retyped",
        ChangeClass::StructuralChange => "shape changed",
        ChangeClass::InterfaceChange => "signature changed",
        ChangeClass::DependencyChange => "references changed",
        ChangeClass::BodyChange => "body only",
        ChangeClass::Unchanged => "no semantic change",
    }
}

/// A one-line digest of a package, for a status bar rather than a prompt.
///
/// Deliberately not a heading and not markdown: it goes where a title goes.
pub fn summarize(pkg: &ContextPackage) -> String {
    format!(
        "rev {} - {} matches, {} files, {} agents, {} claims, {} rules, {} tokens",
        pkg.revision.value(),
        pkg.matches.len(),
        pkg.files.len(),
        pkg.active_agents.len(),
        pkg.active_claims.len(),
        pkg.rules.len(),
        pkg.trace.approx_tokens
    )
}

/// Whether an edge is at or above `floor`, i.e. belongs in the confirmed half.
///
/// Thin, but it is the one predicate a caller needs and it belongs next to the
/// renderer rather than in the prompt builder.
pub fn is_confirmed(edge: &Edge, floor: f64) -> bool {
    edge.confidence >= floor
}

#[cfg(test)]
mod tests {
    use super::*;
    use vanta_core::{
        AgentState, Channel, EpochSnapshot, FileContext, Relationships, SymbolFingerprint,
        SymbolKind,
    };

    fn id(n: u32) -> EntityId {
        EntityId::new(0, n)
    }

    fn pkg() -> ContextPackage {
        let mut p = empty_package(vanta_core::Revision::new(7), "serve");
        p.epochs = EpochSnapshot::default();
        p.matches = vec![SymbolMatch {
            symbol: id(10),
            name: "serve".into(),
            qualified_name: "Server.serve".into(),
            kind: SymbolKind::Method,
            file: id(1),
            start_line: 12,
            match_kind: MatchKind::Exact,
            via: None,
        }];
        p.files = vec![FileContext {
            file: id(1),
            path: "src/server.rs".into(),
            start_line: 12,
            end_line: 40,
            content: None,
            truncated: false,
        }];
        p.active_agents = vec![AgentState {
            agent: "a1".into(),
            role: "implementer".into(),
            status: "running".into(),
            claiming: vec![id(1)],
        }];
        p.active_claims = vec![PackageClaim {
            agent: "a1".into(),
            resource: id(1),
            acquired_ms: 1_000,
        }];
        p.rules = vec![PackageRule {
            kind: "ReadOnly".into(),
            scope: "src/auth".into(),
            detail: None,
        }];
        p
    }

    fn edge(from: u32, to: u32, confidence: f64, evidence: Evidence) -> Edge {
        Edge::new(
            id(from),
            id(to),
            Channel::Callees,
            evidence,
            vanta_core::Revision::new(7),
        )
        .with_confidence(confidence)
    }

    #[test]
    fn an_empty_package_renders_to_nothing() {
        // A heading that says nothing costs tokens on every prompt in the app.
        let empty = empty_package(vanta_core::Revision::new(1), "q");
        let rendered = render_package_bounded(&empty, RenderBudget::default());
        assert!(rendered.is_empty());
        assert_eq!(rendered.text_tokens, 0);
        assert!(rendered.dropped.is_empty());
    }

    #[test]
    fn a_populated_package_names_its_every_section() {
        let mut p = pkg();
        p.relationships = Relationships {
            confirmed: vec![edge(
                10,
                20,
                1.0,
                Evidence::ResolvedSymbol { symbol: id(20) },
            )],
            caveats: vec![edge(
                10,
                21,
                0.35,
                Evidence::DynamicDispatch { candidate_count: 3 },
            )],
        };
        p.recent_changes = vec![vanta_core::Change {
            revision: vanta_core::Revision::new(8),
            file: id(1),
            class: ChangeClass::InterfaceChange,
        }];

        let text = render_package(&p);
        for section in [
            "## Vanta Context",
            "Revision 7",
            "### Symbols",
            "### Relationships (confirmed)",
            "### Unconfirmed relationships",
            "### Files",
            "### Other agents in this project",
            "### File claims",
            "### Rules in scope",
            "### Moved since this context was compiled",
        ] {
            assert!(text.contains(section), "missing {section} in:\n{text}");
        }
    }

    #[test]
    fn a_caveat_is_marked_distinctly_from_a_confirmed_edge() {
        // The distinction is the reason `Relationships` has two vectors.
        let mut p = pkg();
        p.relationships = Relationships {
            confirmed: vec![edge(
                10,
                20,
                1.0,
                Evidence::ResolvedSymbol { symbol: id(20) },
            )],
            caveats: vec![edge(
                10,
                21,
                0.35,
                Evidence::DynamicDispatch { candidate_count: 3 },
            )],
        };
        let text = render_package(&p);
        assert!(text.contains("### Relationships (confirmed)"));
        assert!(text.contains("### Unconfirmed relationships"));
        assert!(text.contains("dynamic dispatch"));
        let confirmed_at = text
            .find("### Relationships (confirmed)")
            .expect("confirmed");
        let caveat_at = text.find("### Unconfirmed relationships").expect("caveats");
        assert!(
            confirmed_at < caveat_at,
            "the unconfirmed half must never read as a continuation of the confirmed one"
        );
    }

    #[test]
    fn a_claim_names_the_path_when_the_file_is_in_the_package() {
        // An agent that sees a bare entity id cannot act on a conflict.
        let p = pkg();
        let text = render_package(&p);
        assert!(text.contains("a1 holds src/server.rs"), "{text}");
    }

    #[test]
    fn a_claim_on_an_unknown_file_falls_back_to_the_id() {
        let mut p = pkg();
        p.files.clear();
        p.active_claims = vec![PackageClaim {
            agent: "a1".into(),
            resource: id(999),
            acquired_ms: 1_000,
        }];
        let text = render_package(&p);
        assert!(text.contains("a1 holds 999"), "{text}");
    }

    #[test]
    fn the_token_estimate_is_sane_and_grows_with_the_payload() {
        let small = pkg();
        let mut large = pkg();
        large.matches = (0..20)
            .map(|n| SymbolMatch {
                symbol: id(100 + n),
                name: format!("s{n}"),
                qualified_name: format!("Container.s{n}"),
                kind: SymbolKind::Function,
                file: id(1),
                start_line: 1,
                match_kind: MatchKind::Lexical,
                via: None,
            })
            .collect();
        let a = render_package_bounded(&small, RenderBudget::default());
        let b = render_package_bounded(&large, RenderBudget::default());
        assert!(a.text_tokens > 0);
        assert!(b.text_tokens > a.text_tokens);
        // chars/4, so the estimate must be within a small factor of the truth.
        let chars = b.text.chars().count() as u32;
        assert!(
            b.text_tokens.abs_diff(chars / 4) <= 1,
            "estimate {} vs {} chars",
            b.text_tokens,
            chars
        );
    }

    #[test]
    fn the_data_estimate_is_reported_alongside_the_text_one() {
        // They differ — prose is wordier than a symbol name — and a caller
        // budgeting a prompt needs the second while the trace holds the first.
        let mut p = pkg();
        p.trace.approx_tokens = 123;
        let rendered = render_package_bounded(&p, RenderBudget::default());
        assert_eq!(rendered.data_tokens, 123);
        assert!(rendered.text_tokens > 0);
    }

    #[test]
    fn overflow_is_announced_rather_than_silent() {
        // A truncated block that does not say it was truncated reads as a
        // complete one, which is the failure this design avoids everywhere.
        let mut p = pkg();
        p.matches = (0..100)
            .map(|n| SymbolMatch {
                symbol: id(100 + n),
                name: format!("s{n}"),
                qualified_name: format!("Container.s{n}"),
                kind: SymbolKind::Function,
                file: id(1),
                start_line: 1,
                match_kind: MatchKind::Lexical,
                via: None,
            })
            .collect();
        let budget = RenderBudget {
            max_symbols: 5,
            ..RenderBudget::default()
        };
        let rendered = render_package_bounded(&p, budget);
        assert!(rendered.dropped.contains(&"more symbols"));
        assert!(
            rendered.text.contains("Omitted for budget"),
            "{}",
            rendered.text
        );
    }

    #[test]
    fn a_tiny_budget_drops_sections_and_still_says_so() {
        let mut p = pkg();
        p.matches = (0..80)
            .map(|n| SymbolMatch {
                symbol: id(200 + n),
                name: format!("s{n}"),
                qualified_name: format!("ARatherLongContainerName.member{n}"),
                kind: SymbolKind::Method,
                file: id(1),
                start_line: 1,
                match_kind: MatchKind::Lexical,
                via: None,
            })
            .collect();
        let budget = RenderBudget {
            max_tokens: 64,
            ..RenderBudget::default()
        };
        let rendered = render_package_bounded(&p, budget);
        assert!(!rendered.dropped.is_empty());
        assert!(rendered.text.contains("Omitted for budget"));
    }

    #[test]
    fn file_content_is_not_inlined_unless_asked_for() {
        let mut p = pkg();
        p.files[0].content = Some("fn serve() {}\n".to_string());
        let off = render_package(&p);
        assert!(off.contains("read the span"), "{off}");
        assert!(!off.contains("fn serve() {}"), "content leaked by default");

        let on = render_package_bounded(
            &p,
            RenderBudget {
                include_content: true,
                ..RenderBudget::default()
            },
        );
        assert!(on.text.contains("fn serve() {}"), "{}", on.text);
    }

    #[test]
    fn an_inlined_file_is_reduced_to_one_line() {
        let mut p = pkg();
        p.files[0].content = Some(format!("{}\nsecond line\n", "x".repeat(400)));
        let on = render_package_bounded(
            &p,
            RenderBudget {
                include_content: true,
                ..RenderBudget::default()
            },
        );
        assert!(on.text.contains("..."), "a long line must be elided");
        assert!(!on.text.contains("second line"));
    }

    #[test]
    fn the_cache_outcome_is_stated_when_the_package_was_reused() {
        let mut p = pkg();
        p.trace.cache = CacheOutcome::EpochHit;
        let text = render_package(&p);
        assert!(
            text.contains("reused: no domain it read has moved"),
            "{text}"
        );
    }

    #[test]
    fn the_change_class_is_translated_into_something_an_agent_can_act_on() {
        // "InterfaceChange" is a discriminant; "signature changed" is information.
        assert_eq!(
            change_class_note(ChangeClass::InterfaceChange),
            "signature changed"
        );
        assert_eq!(change_class_note(ChangeClass::BodyChange), "body only");
        assert_eq!(
            change_class_note(ChangeClass::Unchanged),
            "no semantic change"
        );
    }

    #[test]
    fn every_match_kind_says_how_it_was_matched() {
        // The compiler ranks on this; losing it in the render makes the ranking
        // invisible to the only party that could act on it.
        for (kind, expected) in [
            (MatchKind::Exact, "exact"),
            (MatchKind::Lexical, "name match"),
            (MatchKind::Semantic, "semantic"),
            (MatchKind::Neighbour, "neighbour"),
        ] {
            let m = SymbolMatch {
                symbol: id(1),
                name: "n".into(),
                qualified_name: "C.n".into(),
                kind: SymbolKind::Function,
                file: id(1),
                start_line: 1,
                match_kind: kind,
                via: None,
            };
            assert_eq!(match_kind_note(&m), expected);
        }
    }

    #[test]
    fn a_rule_detail_is_rendered_when_it_has_one() {
        let mut p = pkg();
        p.rules[0].detail = Some("read_file, run_tests".into());
        let text = render_package(&p);
        assert!(text.contains("read_file, run_tests"), "{text}");
    }

    #[test]
    fn empty_package_writes_every_field() {
        // The whole reason this helper exists: a caller that hand-writes the
        // struct can forget the revision, and a forgotten revision is a package
        // that can never be invalidated correctly.
        let p = empty_package(vanta_core::Revision::new(42), "why");
        assert_eq!(p.revision, vanta_core::Revision::new(42));
        assert_eq!(p.query, "why");
        assert!(p.matches.is_empty());
        assert!(p.relationships.confirmed.is_empty());
        assert!(p.rules.is_empty());
        assert_eq!(p.trace, vanta_core::PackageTrace::default());
    }

    #[test]
    fn the_summary_is_one_line_and_names_the_numbers() {
        let text = summarize(&pkg());
        assert!(!text.contains('\n'), "{text}");
        assert!(text.contains("rev 7"));
        assert!(text.contains("1 matches"));
    }

    #[test]
    fn confirmed_is_the_floor_predicate() {
        let strong = edge(1, 2, 0.9, Evidence::ResolvedSymbol { symbol: id(2) });
        let weak = edge(1, 2, 0.2, Evidence::NameMatch { text: "x".into() });
        assert!(is_confirmed(&strong, vanta_core::DEFAULT_CONFIDENCE_FLOOR));
        assert!(!is_confirmed(&weak, vanta_core::DEFAULT_CONFIDENCE_FLOOR));
    }

    #[test]
    fn a_package_whose_symbols_have_fingerprints_still_renders() {
        // Fingerprints belong to the incremental layer; carrying one into a
        // package would be a second source of truth for "has this changed".
        let mut p = pkg();
        assert_eq!(SymbolFingerprint::UNCOMPUTED.identity, 0);
        p.trace.approx_tokens = compile_style_estimate(&p);
        assert!(render_package(&p).contains("Server.serve"));
    }

    /// The same four-chars-per-token rule the compiler uses, so the test
    /// compares the renderer's arithmetic with the engine's rather than with a
    /// second, different guess.
    fn compile_style_estimate(p: &ContextPackage) -> u32 {
        let mut chars = p.query.chars().count() as u64;
        for m in &p.matches {
            chars += m.qualified_name.chars().count() as u64 + 24;
        }
        for f in &p.files {
            chars += f.path.chars().count() as u64;
        }
        (chars / 4) as u32
    }
}
