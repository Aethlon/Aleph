//! `ContextPackage`: the bounded, versioned thing an agent actually receives.
//!
//! Two rules govern this type, and both are load-bearing:
//!
//! 1. **It carries no prose.** No prompt wording, no markdown, no "here is
//!    what you need to know". Rendering is HARU's job (`PromptRenderer`), and
//!    keeping the two apart means a prompt-wording change cannot regress the
//!    engine and vice versa. There is a test below that asserts the serialized
//!    form contains no prompt tokens.
//! 2. **It is pinned to a revision.** An agent that planned against
//!    revision 10492 can be told, cheaply and exactly, what moved since - see
//!    `vanta_incremental::diff_since`. That is what makes multi-agent
//!    coordination safe without full MVCC.

use serde::{Deserialize, Serialize};

use crate::activity::Tier;
use crate::channel::Channel;
use crate::edge::Edge;
use crate::entity::{FileEntity, SymbolKind};
use crate::id::EntityId;
use crate::revision::{EpochSnapshot, Revision};

/// A symbol that matched the query, with why it matched.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SymbolMatch {
    pub symbol: EntityId,
    pub name: String,
    pub qualified_name: String,
    pub kind: SymbolKind,
    pub file: EntityId,
    pub start_line: u32,
    /// How the match was made. Exact symbol resolution outranks a lexical hit,
    /// which outranks a semantic one; an agent can reason differently about a
    /// name it is certain of than one it merely guessed.
    pub match_kind: MatchKind,
    /// The channel and direction the query traversed to reach this symbol.
    pub via: Option<(Channel, bool)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MatchKind {
    /// Resolved an exact qualified or unqualified name.
    Exact,
    /// Found by name search.
    Lexical,
    /// Found by an optional embedding backend.
    Semantic,
    /// Reached by walking a channel from another match.
    Neighbour,
}

/// Relationships between the matched symbols, filtered by the confidence floor.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Relationships {
    /// Edges strong enough to have driven traversal.
    pub confirmed: Vec<Edge>,
    /// Edges below the confidence floor. Present so the agent can see the
    /// uncertainty rather than have it silently applied or silently dropped.
    pub caveats: Vec<Edge>,
}

/// A file in the package, with only as much content as the budget allowed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FileContext {
    pub file: EntityId,
    pub path: String,
    /// The declaration span the query cared about, not the whole file.
    pub start_line: u32,
    pub end_line: u32,
    /// Source text. Present only for the highest-ranked files; the rest carry a
    /// span and let the agent read more if it wants to.
    pub content: Option<String>,
    pub truncated: bool,
}

/// Live world state folded into the package.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentState {
    pub agent: String,
    pub role: String,
    pub status: String,
    /// Files or symbols this agent holds a claim on, which the receiving agent
    /// must not race.
    pub claiming: Vec<EntityId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Claim {
    pub agent: String,
    pub resource: EntityId,
    pub acquired_ms: u64,
}

/// A rule that constrains work in this context, e.g. `READ_ONLY` or
/// `MANDATORY_TESTS`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    pub kind: String,
    pub scope: String,
    pub detail: Option<String>,
}

/// One committed change, for the agent to see what moved.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub revision: Revision,
    pub file: EntityId,
    pub class: crate::change::ChangeClass,
}

/// Everything one agent needs for one task, and nothing else.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextPackage {
    /// The revision this package was compiled against.
    pub revision: Revision,
    /// Domain epochs observed while compiling. A later reader compares these
    /// to reject a stale package in two comparisons.
    pub epochs: EpochSnapshot,
    pub query: String,
    pub matches: Vec<SymbolMatch>,
    pub relationships: Relationships,
    pub files: Vec<FileContext>,
    pub rules: Vec<Rule>,
    pub active_agents: Vec<AgentState>,
    pub active_claims: Vec<Claim>,
    pub recent_changes: Vec<Change>,
    /// How the package was built, for diagnosis: which tiers were read, how
    /// much of the budget was spent.
    pub trace: PackageTrace,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PackageTrace {
    /// Whether the answer came from cache, and which tier of invalidation
    /// accepted it.
    pub cache: CacheOutcome,
    /// Approximate token count of the rendered form.
    pub approx_tokens: u32,
    /// Entities read while compiling, i.e. the dependency set a later reader
    /// has to re-validate.
    pub entities_read: u32,
    /// Tiers of the source index that had to be consulted.
    pub resident_tiers: Vec<Tier>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CacheOutcome {
    /// Compiled fresh.
    #[default]
    Fresh,
    /// Tier 1 accepted: no domain the package read has moved.
    EpochHit,
    /// Tier 3 accepted: inputs moved, result was byte-identical. This is the
    /// early-cutoff path - the package is not just reusable, it never needed
    /// rebuilding.
    CutoffGreen,
    /// Revalidated and found different. Dependents were invalidated.
    Revalidated,
}

impl ContextPackage {
    /// Whether this package can be served from cache at `current`.
    ///
    /// Deliberately a cheap check, not a deep one: it answers "is it worth
    /// re-deriving?", and the honest answer for a package whose inputs moved
    /// is yes, because only recompiling can find out the result is unchanged.
    pub fn is_reusable_at(&self, current: Revision, epochs: &crate::revision::EpochTable) -> bool {
        self.revision >= current && !epochs.is_stale(&self.epochs)
    }

    /// Whether the agent is working from a package that has since been
    /// overtaken, and if so by how much.
    pub fn staleness(&self, current: Revision) -> u64 {
        current.since(self.revision)
    }

    /// Approximate size, for budget accounting.
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<ContextPackage>()
            + self.matches.len() * std::mem::size_of::<SymbolMatch>()
            + self
                .files
                .iter()
                .map(|f| f.content.as_ref().map_or(0, |c| c.len()))
                .sum::<usize>()
            + (self.relationships.confirmed.len() + self.relationships.caveats.len())
                * std::mem::size_of::<Edge>()
            + self.active_agents.len() * std::mem::size_of::<AgentState>()
            + self.active_claims.len() * std::mem::size_of::<Claim>()
            + self.rules.len() * std::mem::size_of::<Rule>()
            + self.recent_changes.len() * std::mem::size_of::<Change>()
    }
}

/// Hard ceilings on package size.
///
/// These exist because the failure mode of a retrieval system is not "returns
/// nothing", it is "returns everything" - and an unbounded package is both a
/// billing problem and a correctness one, because the relevant symbol falls out
/// of the model's attention.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackageLimits {
    pub max_matches: usize,
    pub max_files: usize,
    pub max_bytes: usize,
    pub max_files_with_content: usize,
}

impl Default for PackageLimits {
    fn default() -> Self {
        PackageLimits {
            max_matches: 64,
            max_files: 24,
            max_bytes: 96 * 1024,
            max_files_with_content: 6,
        }
    }
}

impl PackageLimits {
    pub fn clamp(
        &self,
        matches: Vec<SymbolMatch>,
        files: Vec<FileContext>,
    ) -> Result<(Vec<SymbolMatch>, Vec<FileContext>), crate::error::VantaError> {
        if matches.len() > self.max_matches {
            return Err(crate::error::VantaError::LimitExceeded {
                what: "matches",
                requested: matches.len(),
                cap: self.max_matches,
            });
        }
        if files.len() > self.max_files {
            return Err(crate::error::VantaError::LimitExceeded {
                what: "files",
                requested: files.len(),
                cap: self.max_files,
            });
        }
        let mut files = files;
        for (i, f) in files.iter_mut().enumerate() {
            if i >= self.max_files_with_content {
                f.content = None;
                f.truncated = true;
            }
        }
        Ok((matches, files))
    }
}

/// Convenience for building a package over a set of files without the caller
/// having to enumerate the fields.
pub fn file_context(
    file: &FileEntity,
    start_line: u32,
    end_line: u32,
    content: Option<String>,
) -> FileContext {
    FileContext {
        file: file.id,
        path: file.path.clone(),
        start_line,
        end_line,
        content,
        truncated: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edge::Evidence;
    use crate::revision::{Domain, EpochTable};

    fn pkg_at(revision: u64, epoch: u64) -> ContextPackage {
        let mut epochs = EpochSnapshot::default();
        epochs.record(&Domain::new("auth"), epoch);
        ContextPackage {
            revision: Revision::new(revision),
            epochs,
            query: "q".into(),
            matches: vec![],
            relationships: Relationships::default(),
            files: vec![],
            rules: vec![],
            active_agents: vec![],
            active_claims: vec![],
            recent_changes: vec![],
            trace: PackageTrace::default(),
        }
    }

    #[test]
    fn a_package_serializes_without_any_prompt_prose() {
        // The boundary that keeps the engine and the renderer separable: this
        // payload is data, and HARU's PromptRenderer is what turns it into
        // words. If a prompt string ever appears here the split has eroded.
        let json = serde_json::to_string(&pkg_at(1, 1)).expect("serialize");
        for forbidden in [
            "##",      // markdown heading
            "You are", // persona
            "system",
            "prompt",
            "instruction",
            "\n\n",
        ] {
            assert!(
                !json.contains(forbidden),
                "package leaked prompt prose: {:?}",
                forbidden
            );
        }
    }

    #[test]
    fn a_package_at_the_current_revision_is_reusable() {
        let mut table = EpochTable::new();
        table.bump(&Domain::new("auth"));
        let p = pkg_at(5, table.get(&Domain::new("auth")));
        assert!(p.is_reusable_at(Revision::new(5), &table));
    }

    #[test]
    fn a_moved_domain_rejects_the_package() {
        let mut table = EpochTable::new();
        table.bump(&Domain::new("auth"));
        let p = pkg_at(5, table.get(&Domain::new("auth")));
        table.bump(&Domain::new("auth"));
        assert!(!p.is_reusable_at(Revision::new(5), &table));
    }

    #[test]
    fn a_later_revision_rejects_even_untouched() {
        let table = EpochTable::new();
        let p = pkg_at(5, 0);
        assert!(!p.is_reusable_at(Revision::new(6), &table));
    }

    #[test]
    fn staleness_reports_the_gap() {
        assert_eq!(pkg_at(10, 0).staleness(Revision::new(15)), 5);
        assert_eq!(pkg_at(15, 0).staleness(Revision::new(15)), 0);
    }

    #[test]
    fn limits_reject_oversized_packages_rather_than_truncating_matches() {
        // Matches are ranked, so silently dropping the tail would hide the
        // lowest-ranked result without telling anyone. Files are spans, so
        // dropping content is safe and is done quietly instead.
        let limits = PackageLimits::default();
        let matches: Vec<SymbolMatch> = (0..limits.max_matches + 1)
            .map(|i| SymbolMatch {
                symbol: EntityId::new(0, i as u32),
                name: format!("s{}", i),
                qualified_name: format!("s{}", i),
                kind: SymbolKind::Function,
                file: EntityId::new(0, 1),
                start_line: 1,
                match_kind: MatchKind::Exact,
                via: None,
            })
            .collect();
        let err = limits.clamp(matches, vec![]).unwrap_err();
        assert!(matches!(
            err,
            crate::error::VantaError::LimitExceeded { .. }
        ));
    }

    #[test]
    fn excess_file_content_is_stripped_but_the_spans_stay() {
        let limits = PackageLimits {
            max_files_with_content: 1,
            ..PackageLimits::default()
        };
        let files: Vec<FileContext> = (0..3)
            .map(|i| FileContext {
                file: EntityId::new(0, i as u32),
                path: format!("f{}.rs", i),
                start_line: 1,
                end_line: 5,
                content: Some("body".into()),
                truncated: false,
            })
            .collect();
        let (_, files) = limits.clamp(vec![], files).expect("within limits");
        assert!(files[0].content.is_some());
        assert!(files[1].content.is_none());
        assert!(files[1].truncated);
        assert!(files[1].end_line == 5, "the span must survive stripping");
    }

    #[test]
    fn caveats_are_carried_separately_from_confirmed_edges() {
        // An agent must be able to tell "this calls that" from "this probably
        // calls that".
        let mut r = Relationships::default();
        r.confirmed.push(Edge::new(
            EntityId::new(0, 1),
            EntityId::new(0, 2),
            Channel::Callees,
            Evidence::ResolvedSymbol {
                symbol: EntityId::new(0, 2),
            },
            Revision::ZERO,
        ));
        r.caveats.push(Edge::new(
            EntityId::new(0, 1),
            EntityId::new(0, 3),
            Channel::Callees,
            Evidence::DynamicDispatch { candidate_count: 3 },
            Revision::ZERO,
        ));
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("caveats") && json.contains("confirmed"));
    }
}
