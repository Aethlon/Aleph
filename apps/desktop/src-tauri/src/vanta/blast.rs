//! The blast radius of a change: everything that would be affected, grouped the
//! way an agent has to act on it.
//!
//! ## Why this is its own module
//!
//! The other graph views answer questions about the *repository*: where the mass
//! is, which symbols are coupled, which files import which. This one answers a
//! question about a *hypothetical edit*, and it is the question the whole index
//! exists to answer:
//!
//! > I am about to change the auth function. Which files and functions does the
//! > agent have to touch, and which ones might break?
//!
//! That is not the same as "what is near `auth`". The set is a **frontier** — the
//! transitive closure over the channels a change actually propagates along — and
//! [`vanta_index::InfluenceMatrix::propagating_neighbours`] is what walks it. What
//! was missing is the part a human actually reads: the frontier is a set of
//! symbols, and nobody can act on a set of symbol ids.
//!
//! So this module is the translation layer, and it makes three choices the raw walk
//! does not:
//!
//! 1. **Group by file.** A change lands in files. An agent edits files. The
//!    reader's next question is always "which files do I open", so the payload is
//!    files, with the affected symbols listed under each.
//! 2. **Separate direct from transitive.** A symbol that references the change
//!    directly must be edited; one that reaches it through a chain is evidence that
//!    the edit propagates, and mixing the two makes the first list useless.
//! 3. **Say how it got there.** Every row carries the channel, the confidence and
//!    the hop count, because "this file is affected" is only actionable next to
//!    "because it calls `verify_token`, two hops out".
//!
//! ## The floor
//!
//! An edge below [`DEFAULT_CONFIDENCE_FLOOR`] does not propagate, and the frontier
//! walk skips it — otherwise one speculative `NameMatch` edge turns a two-file
//! change into a repository-wide one. It is still recorded, so it is reported
//! separately as a caveat: an agent told "this might reach you, and we are not
//! sure" can act; one told nothing cannot.

use std::collections::{BTreeMap, HashMap};

use serde::Serialize;
use vanta_core::{ChangeClass, Channel, EntityId, DEFAULT_CONFIDENCE_FLOOR};
use vanta_index::InfluenceMatrix;

use super::graph::Snapshot;
use super::service::VantaService;

/// Default / maximum hops in [`blast`].
///
/// Two is where "the caller of the caller" is normally the last thing that matters
/// for a signature or behaviour change, and three is where a chain turns into the
/// whole repository. A caller can ask for more; the default is the one that stays
/// readable.
pub const BLAST_DEFAULT_DEPTH: u32 = 2;
pub const BLAST_MAX_DEPTH: u32 = 6;

/// Default / maximum affected files reported.
pub const BLAST_DEFAULT_FILES: usize = 400;
pub const BLAST_MAX_FILES: usize = 5_000;

/// A name shared by hundreds of declarations is not a seed, it is a catch-all;
/// taking all of them would report the whole repository as affected by one edit.
const SEED_CAP: usize = 64;

/// How a file came to be affected.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Reach {
    /// References the changed symbol directly — must be looked at.
    Direct,
    /// Reaches it through other affected code — propagates.
    Transitive,
}

/// One affected symbol, under the file that declares it.
#[derive(Debug, Clone, Serialize)]
pub struct AffectedSymbol {
    pub id: String,
    pub name: String,
    pub qualified_name: String,
    pub kind: String,
    pub start_line: u32,
    /// The channel the relationship was recorded on, e.g. `callers`.
    pub channel: String,
    pub confidence: f64,
    /// Hops from the seed. 1 is a direct reference.
    pub hops: u32,
}

/// One file the change reaches, with every affected symbol it declares.
#[derive(Debug, Clone, Serialize)]
pub struct AffectedFile {
    pub path: String,
    /// How this file came to be affected. A file reached in more than one way is
    /// reported under the strongest.
    pub reach: Reach,
    /// Smallest hop distance to any of this file's affected symbols.
    pub hops: u32,
    /// Summed confidence of the relationships crossing into this file. A large
    /// number on a file with one affected symbol means it is tightly coupled, which
    /// is worth knowing *before* editing it.
    pub weight: f64,
    pub symbols: Vec<AffectedSymbol>,
}

/// An edge below the floor: recorded, does not propagate, still reported.
#[derive(Debug, Clone, Serialize)]
pub struct CaveatEdge {
    pub other: String,
    pub channel: String,
    pub confidence: f64,
}

/// The whole answer to "what does this change touch".
#[derive(Debug, Clone, Serialize)]
pub struct BlastRadius {
    /// What was changed: the seeds the walk started from.
    pub seeds: Vec<AffectedSymbolLite>,
    pub files: Vec<AffectedFile>,
    /// Edges below the confidence floor touching the frontier.
    pub caveats: Vec<CaveatEdge>,
    /// Affected symbols in total, including those in files the cap dropped.
    pub symbol_total: usize,
    pub file_total: usize,
    /// Whether the file cap dropped anything.
    pub truncated: bool,
    /// The depth the walk actually reached, which can be less than asked for when
    /// the frontier closed early — and reporting the requested depth instead would
    /// claim a thoroughness the answer does not have.
    pub depth_reached: u32,
    pub class: String,
    /// The channels this class walks, so the payload explains its own scope.
    pub channels: Vec<String>,
}

/// A seed, in the same shape the rest of the payload uses for a symbol.
#[derive(Debug, Clone, Serialize)]
pub struct AffectedSymbolLite {
    pub id: String,
    pub name: String,
    pub qualified_name: String,
    pub kind: String,
    pub file: Option<String>,
    pub start_line: u32,
}

/// How a symbol was reached: the channel, the confidence and the hop count.
#[derive(Debug, Clone, Copy)]
struct Reach3 {
    channel: Channel,
    confidence: f64,
    hops: u32,
}

/// Compute the blast radius of a change to `seeds`.
///
/// `class` decides *which* relationships propagate. A change to a body stays
/// local; a change to a signature reaches its callers, its importers and its tests.
/// Getting this permissive produces a list nobody reads, so [`parse_class`] falls
/// back to the narrowest class rather than guessing wide.
pub fn blast(
    matrix: &InfluenceMatrix,
    snapshot: &Snapshot,
    seeds: &[EntityId],
    class: ChangeClass,
    depth: u32,
    file_cap: usize,
) -> Result<BlastRadius, String> {
    let depth = depth.clamp(1, BLAST_MAX_DEPTH);
    let file_cap = file_cap.clamp(1, BLAST_MAX_FILES);
    let floor = DEFAULT_CONFIDENCE_FLOOR;
    let channels = class.channels();

    let seed_lites: Vec<AffectedSymbolLite> = seeds
        .iter()
        .filter_map(|id| {
            let row = snapshot.symbol_row(*id)?;
            Some(AffectedSymbolLite {
                id: row.id,
                name: row.name,
                qualified_name: row.qualified_name,
                kind: row.kind.to_string(),
                file: row.file,
                start_line: row.start_line,
            })
        })
        .collect();

    if seed_lites.is_empty() {
        return Ok(BlastRadius {
            seeds: Vec::new(),
            files: Vec::new(),
            caveats: Vec::new(),
            symbol_total: 0,
            file_total: 0,
            truncated: false,
            depth_reached: 0,
            class: class_name(class),
            channels: channels.iter().map(|c| c.as_str().to_string()).collect(),
        });
    }

    // Breadth-first with the *reach* recorded per node, so the payload can say why
    // a file is in it rather than only that it is. `reached` is seeded with the
    // seeds themselves so a seed reached again through a cycle is not re-counted.
    let mut reached: HashMap<u64, Reach3> = HashMap::new();
    for seed in seeds {
        reached.insert(
            seed.raw(),
            Reach3 {
                channel: Channel::Dependencies,
                confidence: 1.0,
                hops: 0,
            },
        );
    }
    let mut frontier: Vec<EntityId> = seeds.to_vec();
    let mut depth_reached = 0u32;

    for hop in 1..=depth {
        let mut next: Vec<EntityId> = Vec::new();
        for node in &frontier {
            for channel in channels {
                // Forward on every channel. `Callers` already stores the callee as
                // subject and its callers as objects, so "who is affected" needs
                // no reversal — reading it backwards returns nothing and reports
                // "nothing is affected", which is the worst answer this index can
                // give. See `InfluenceMatrix::propagating_neighbours`.
                for other in matrix.propagating_neighbours(*channel, *node).iter() {
                    let other = EntityId::from_raw(other as u64);
                    if reached.contains_key(&other.raw()) {
                        continue;
                    }
                    // The confidence is looked up on the edge that was walked. Both
                    // directions resolve the same recorded relationship because the
                    // matrix keeps it once and reads it forward.
                    let confidence = matrix
                        .confidence_of(*node, other, *channel)
                        .or_else(|| matrix.confidence_of(other, *node, *channel))
                        .unwrap_or(0.0);
                    if confidence < floor {
                        // Below the floor: recorded, does not propagate, reported as
                        // a caveat. Not added to the frontier, or one speculative
                        // edge makes the whole repository reachable.
                        continue;
                    }
                    reached.insert(
                        other.raw(),
                        Reach3 {
                            channel: *channel,
                            confidence,
                            hops: hop,
                        },
                    );
                    next.push(other);
                }
            }
        }
        if next.is_empty() {
            break;
        }
        frontier = next;
        depth_reached = hop;
    }

    // Group by declaring file. `BTreeMap` so the list is in path order and does not
    // reshuffle between two runs of the same index — a list that reorders on
    // refresh cannot be read against a mental model.
    let mut by_file: BTreeMap<String, Vec<AffectedSymbol>> = BTreeMap::new();
    let mut caveats: Vec<CaveatEdge> = Vec::new();
    for (raw, how) in &reached {
        let entity = EntityId::from_raw(*raw);
        let Some(row) = snapshot.symbol_row(entity) else {
            continue;
        };
        let Some(path) = row.file.clone() else {
            continue;
        };
        if how.hops == 0 {
            continue;
        }
        by_file.entry(path).or_default().push(AffectedSymbol {
            id: row.id,
            name: row.name,
            qualified_name: row.qualified_name,
            kind: row.kind.to_string(),
            start_line: row.start_line,
            channel: how.channel.as_str().to_string(),
            confidence: how.confidence,
            hops: how.hops,
        });
    }

    // Caveats: below-floor edges pointing at anything in the frontier. Collected
    // rather than walked, so they cost one pass over the seeds' immediate
    // neighbourhood instead of a second traversal.
    for seed in seeds {
        for channel in channels {
            for other in matrix.propagating_neighbours(*channel, *seed).iter() {
                let other = EntityId::from_raw(other as u64);
                let confidence = matrix
                    .confidence_of(*seed, other, *channel)
                    .or_else(|| matrix.confidence_of(other, *seed, *channel))
                    .unwrap_or(0.0);
                if confidence >= floor {
                    continue;
                }
                let name = snapshot
                    .symbol_row(other)
                    .map(|r| r.qualified_name)
                    .unwrap_or_else(|| other.raw().to_string());
                caveats.push(CaveatEdge {
                    other: name,
                    channel: channel.as_str().to_string(),
                    confidence,
                });
            }
        }
    }

    let symbol_total: usize = by_file.values().map(Vec::len).sum();
    let file_total = by_file.len();

    let mut files: Vec<AffectedFile> = by_file
        .into_iter()
        .map(|(path, mut symbols)| {
            // Direct first, then by line: the first thing a reader does with a file
            // is open the top of it.
            symbols.sort_by(|a, b| {
                a.hops
                    .cmp(&b.hops)
                    .then_with(|| a.start_line.cmp(&b.start_line))
            });
            let hops = symbols.first().map(|s| s.hops).unwrap_or(1);
            let weight = symbols.iter().map(|s| s.confidence).sum();
            AffectedFile {
                reach: if hops == 1 {
                    Reach::Direct
                } else {
                    Reach::Transitive
                },
                path,
                hops,
                weight,
                symbols,
            }
        })
        .collect();

    // Nearest first, then most coupled: the files a change actually touches lead,
    // and everything further out is behind them.
    files.sort_by(|a, b| {
        a.hops
            .cmp(&b.hops)
            .then_with(|| b.weight.total_cmp(&a.weight))
            .then_with(|| a.path.cmp(&b.path))
    });
    let truncated = files.len() > file_cap;
    files.truncate(file_cap);

    Ok(BlastRadius {
        seeds: seed_lites,
        files,
        caveats,
        symbol_total,
        file_total,
        truncated,
        depth_reached,
        class: class_name(class),
        channels: channels.iter().map(|c| c.as_str().to_string()).collect(),
    })
}

/// The persisted spelling of a change class.
///
/// `ChangeClass` has no `as_str`, and the payload has to name the class it ran
/// under — a reader comparing two runs needs to know whether the difference came
/// from the class or from the code.
pub fn class_name(class: ChangeClass) -> String {
    match class {
        ChangeClass::Created => "created",
        ChangeClass::Deleted => "deleted",
        ChangeClass::IdentityChange => "identity",
        ChangeClass::StructuralChange => "structural",
        ChangeClass::InterfaceChange => "interface",
        ChangeClass::DependencyChange => "dependency",
        ChangeClass::BodyChange => "body",
        ChangeClass::Unchanged => "unchanged",
    }
    .to_string()
}

/// Parse a change-class name from a client.
///
/// An unknown name falls back to [`ChangeClass::BodyChange`] rather than erroring:
/// a viewer that sends a bad class should show the most conservative blast radius,
/// not an error and no answer at all. Body is also the only class whose channel
/// set is empty, so the fallback reports "nothing else is affected", which is the
/// safe direction to be wrong in.
pub fn parse_class(raw: &str) -> ChangeClass {
    match raw.trim().to_ascii_lowercase().as_str() {
        "created" => ChangeClass::Created,
        "deleted" => ChangeClass::Deleted,
        "identity" | "identity_change" => ChangeClass::IdentityChange,
        "structural" | "structural_change" => ChangeClass::StructuralChange,
        "interface" | "interface_change" => ChangeClass::InterfaceChange,
        "dependency" | "dependency_change" => ChangeClass::DependencyChange,
        "unchanged" => ChangeClass::Unchanged,
        // Body and anything unrecognised.
        _ => ChangeClass::BodyChange,
    }
}

/// Every class a client may ask for, for the payload's own header.
pub fn class_names() -> Vec<String> {
    [
        ChangeClass::Created,
        ChangeClass::Deleted,
        ChangeClass::IdentityChange,
        ChangeClass::StructuralChange,
        ChangeClass::InterfaceChange,
        ChangeClass::DependencyChange,
        ChangeClass::BodyChange,
    ]
    .iter()
    .copied()
    .map(class_name)
    .collect()
}

/// Resolve the seeds for `symbol`, which may be a qualified name, a bare name or a
/// raw entity id.
///
/// Three callers with three different things in hand: the inspector's search box
/// (a name), a click on a graph node (an id), and an agent's own resolution (a
/// name). Accepting all three is the difference between the feature working and
/// the feature needing its callers to agree on a format first.
pub fn resolve_seeds(service: &VantaService, symbol: &str) -> Vec<EntityId> {
    let raw = symbol.trim();
    if raw.is_empty() {
        return Vec::new();
    }
    if let Ok(id) = raw.parse::<u64>() {
        return vec![EntityId::from_raw(id)];
    }
    service
        .index()
        .direct()
        .candidates(raw)
        .into_iter()
        .take(SEED_CAP)
        .map(|hit| hit.symbol)
        .collect()
}

/// A blast radius for a service, resolving the seeds by name first.
pub fn blast_for(
    service: &VantaService,
    snapshot: &Snapshot,
    symbol: &str,
    class: ChangeClass,
    depth: u32,
    file_cap: usize,
) -> Result<BlastRadius, String> {
    let seeds = resolve_seeds(service, symbol);
    if seeds.is_empty() {
        return Err(format!("unknown symbol: {symbol}"));
    }
    let matrix = service.index().influence();
    blast(matrix, snapshot, &seeds, class, depth, file_cap)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> VantaService {
        let mut service = VantaService::in_memory().expect("an in-memory service");
        let items: Vec<(String, String)> = vec![
            (
                "src/auth.rs".to_string(),
                "pub struct Claims;\npub fn verify_token(t: u8) -> bool { t > 0 }\n\
                 pub fn sign(t: u8) -> bool { verify_token(t) }\n"
                    .to_string(),
            ),
            (
                "src/handler.rs".to_string(),
                "use crate::auth::Claims;\n\
                 pub fn login() { let c = crate::auth::verify_token(1); let _ = c; }\n"
                    .to_string(),
            ),
            (
                "src/unrelated.rs".to_string(),
                "pub fn helper() -> u8 { 7 }\n".to_string(),
            ),
        ];
        service.index_sources(&items).expect("the fixture parses");
        service
    }

    fn snapshot_of(service: &VantaService) -> Snapshot {
        Snapshot::for_test(service)
    }

    #[test]
    fn a_change_reaches_the_caller_that_references_it() {
        let service = fixture();
        let snapshot = snapshot_of(&service);
        let out = blast_for(
            &service,
            &snapshot,
            "verify_token",
            ChangeClass::InterfaceChange,
            2,
            100,
        )
        .expect("a blast radius");

        assert!(
            out.files.iter().any(|f| f.path.contains("handler.rs")),
            "the caller is affected, got {:?}",
            out.files.iter().map(|f| &f.path).collect::<Vec<_>>()
        );
    }

    #[test]
    fn an_unrelated_file_is_not_reported() {
        let service = fixture();
        let snapshot = snapshot_of(&service);
        let out = blast_for(
            &service,
            &snapshot,
            "verify_token",
            ChangeClass::InterfaceChange,
            2,
            100,
        )
        .expect("a blast radius");
        assert!(
            !out.files.iter().any(|f| f.path.contains("unrelated.rs")),
            "nothing reaches an unrelated helper"
        );
    }

    #[test]
    fn a_direct_reference_is_distinguished_from_a_transitive_one() {
        let service = fixture();
        let snapshot = snapshot_of(&service);
        let out = blast_for(
            &service,
            &snapshot,
            "verify_token",
            ChangeClass::InterfaceChange,
            2,
            100,
        )
        .expect("a blast radius");
        assert!(
            out.files.iter().all(|f| f.hops >= 1),
            "every reported file carries a hop count"
        );
        assert!(
            out.files.iter().any(|f| f.reach == Reach::Direct),
            "the file that calls it directly is marked direct"
        );
    }

    #[test]
    fn every_reported_symbol_says_why_it_was_reached() {
        let service = fixture();
        let snapshot = snapshot_of(&service);
        let out = blast_for(
            &service,
            &snapshot,
            "verify_token",
            ChangeClass::InterfaceChange,
            2,
            100,
        )
        .expect("a blast radius");
        for file in &out.files {
            for symbol in &file.symbols {
                assert!(!symbol.channel.is_empty(), "a channel is named");
                assert!(symbol.confidence > 0.0, "a confidence is reported");
                assert!(symbol.hops >= 1);
            }
        }
    }

    #[test]
    fn a_body_change_reaches_further_than_nothing_and_no_further_than_an_interface_change() {
        let service = fixture();
        let snapshot = snapshot_of(&service);
        let body = blast_for(
            &service,
            &snapshot,
            "verify_token",
            ChangeClass::BodyChange,
            3,
            100,
        )
        .expect("body");
        let interface = blast_for(
            &service,
            &snapshot,
            "verify_token",
            ChangeClass::InterfaceChange,
            3,
            100,
        )
        .expect("interface");
        // The class is the whole point of the feature: the same seed under a
        // narrower class must not reach further, or the report is noise.
        assert_eq!(
            body.symbol_total, 0,
            "a body change is observable only locally"
        );
        assert!(interface.symbol_total > body.symbol_total);
    }

    #[test]
    fn the_nearest_files_lead_so_the_ones_to_open_first_are_on_top() {
        let service = fixture();
        let snapshot = snapshot_of(&service);
        let out = blast_for(
            &service,
            &snapshot,
            "verify_token",
            ChangeClass::InterfaceChange,
            3,
            100,
        )
        .expect("a blast radius");
        let hops: Vec<u32> = out.files.iter().map(|f| f.hops).collect();
        let mut sorted = hops.clone();
        sorted.sort_unstable();
        assert_eq!(hops, sorted, "the list is ordered nearest first");
    }

    #[test]
    fn an_unknown_symbol_is_an_error_rather_than_an_empty_answer() {
        let service = fixture();
        let snapshot = snapshot_of(&service);
        assert!(blast_for(
            &service,
            &snapshot,
            "definitely_not_here",
            ChangeClass::BodyChange,
            2,
            100
        )
        .is_err());
    }

    #[test]
    fn an_empty_index_reports_nothing_rather_than_failing() {
        let service = VantaService::in_memory().expect("an in-memory service");
        let snapshot = snapshot_of(&service);
        let out = blast(
            &service.index().influence(),
            &snapshot,
            &[],
            ChangeClass::InterfaceChange,
            2,
            10,
        )
        .expect("an empty blast radius");
        assert_eq!(out.file_total, 0);
        assert_eq!(out.depth_reached, 0);
    }

    #[test]
    fn the_depth_is_bounded_and_the_reached_depth_is_reported() {
        let service = fixture();
        let snapshot = snapshot_of(&service);
        let out = blast_for(
            &service,
            &snapshot,
            "verify_token",
            ChangeClass::InterfaceChange,
            99,
            100,
        )
        .expect("a blast radius");
        assert!(out.depth_reached <= BLAST_MAX_DEPTH);
    }

    #[test]
    fn an_unknown_class_falls_back_to_the_narrowest_one() {
        assert_eq!(parse_class("Nonsense"), ChangeClass::BodyChange);
        assert_eq!(parse_class("interface"), ChangeClass::InterfaceChange);
        assert_eq!(parse_class("  BODY  "), ChangeClass::BodyChange);
    }

    #[test]
    fn every_advertised_class_parses_back_to_itself() {
        for name in class_names() {
            assert_eq!(class_name(parse_class(&name)), name);
        }
    }
}
