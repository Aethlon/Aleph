//! Immutable, mmap-backed graph snapshot.
//!
//! The SQLite store is the authority. A snapshot is a compiled, read-only
//! projection of it: every symbol, every directed edge, the name index, the CSR
//! adjacency, and the precomputed god nodes, all in one file with a checksummed
//! header and a section table.
//!
//! The design goals, in order:
//!
//! 1. **Correct first.** Every offset and length is checked before use. A
//!    snapshot that does not match the store's revision and merkle root is
//!    rejected, not read with a shrug.
//! 2. **Deterministic.** Two compiles of the same rows produce the same bytes,
//!    because every collection is sorted by a total key before it is written.
//! 3. **Fast to query.** Resolve is a hash lookup, callers/callees are CSR
//!    slices, blast is a frontier-limited BFS, and stats is a header read.
//!
//! The differential oracle in the tests compares this module against a naive
//! walk over the same rows. Speed that buys a different answer is not speed.
//!
//! ## File layout
//!
//! ```text
//! Header (fixed, 76 bytes):
//!   magic            16  "VANTA-SNAPSHOT\0\0"
//!   version           u32
//!   compiler_version  u32
//!   index_revision    u64
//!   index_root        u64
//!   checksum          [u8; 32]  BLAKE3-256 of the payload
//!   section_count     u32
//!
//! Section table (section_count × 24 bytes):
//!   offset u64, length u64, kind u32, reserved u32
//!
//! Payload: the section bytes, concatenated in table order.
//! ```

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs::File;
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};

use memmap2::Mmap;
use serde::{Deserialize, Serialize};

use vanta_core::{Channel, Evidence, SymbolEntity, SymbolKind};

use crate::store::StoreRow;

/// The on-disk magic. Exactly 16 bytes, including the two trailing NULs.
pub const MAGIC: [u8; 16] = *b"VANTA-SNAPSHOT\0\0";
/// Snapshot format version.
pub const SNAPSHOT_VERSION: u32 = 2;
/// Compiler version. Bumped for the compact v2 layout: 40-byte symbols,
/// 8-byte name/id indexes, u32 CSR offsets, and the BLAKE3-256 payload
/// checksum. A reader rejects an older compiler's bytes and recompiles rather
/// than misreading them.
pub const COMPILER_VERSION: u32 = 4;

/// The checksum algorithm named in the trailer. Algorithm identifiers are
/// append-only; 0 means "SHA-256 from compiler revision ≤ 2".
pub const CHECKSUM_SHA256: u32 = 0;
pub const CHECKSUM_BLAKE3_256: u32 = 1;

const HEADER_FIXED: usize = 76;
const SECTION_ENTRY: usize = 24;

const KIND_SYMBOLS: u32 = 1;
const KIND_FILES: u32 = 2;
const KIND_NAMES: u32 = 3;
const KIND_NAME_INDEX: u32 = 4;
const KIND_ID_INDEX: u32 = 5;
const KIND_FORWARD_CSR: u32 = 6;
const KIND_REVERSE_CSR: u32 = 7;
const KIND_EDGE_META: u32 = 8;
const KIND_GOD_NODES: u32 = 9;
const KIND_COMMUNITIES: u32 = 10;
const KIND_TRAILERS: u32 = 11;
const KIND_MAX: usize = 12;

const SYMBOL_RECORD: usize = 40;
const FILE_RECORD: usize = 16;
const NAME_RECORD: usize = 8;
const ID_RECORD: usize = 8;
const GOD_NODE_LIMIT: usize = 256;
const NO_CONTAINER: u32 = u32::MAX;

/// The default evidence/confidence rule for a verified path.
pub const VERIFIED_CONFIDENCE: f64 = 0.80;
/// A traversal cap shared by blast and path so a pathological graph cannot
/// turn one query into an unbounded walk.
pub const DEFAULT_VISITED_LIMIT: usize = 200_000;

#[derive(Debug)]
pub enum SnapshotError {
    Io(std::io::Error),
    BadMagic,
    UnsupportedVersion {
        found: u32,
        expected: u32,
    },
    UnsupportedCompiler {
        found: u32,
        expected: u32,
    },
    Truncated {
        offset: usize,
        need: usize,
        len: usize,
    },
    BadSection {
        kind: u32,
        detail: String,
    },
    BadChecksum,
    BadLayout(&'static str),
    BadUtf8 {
        weight: usize,
    },
    Stale {
        snapshot_revision: u64,
        store_revision: u64,
        snapshot_root: u64,
        store_root: u64,
    },
}

impl fmt::Display for SnapshotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SnapshotError::Io(error) => write!(f, "snapshot I/O: {error}"),
            SnapshotError::BadMagic => write!(f, "not a VANTA snapshot (bad magic)"),
            SnapshotError::UnsupportedVersion { found, expected } => write!(
                f,
                "unsupported snapshot version {found} (this build reads {expected})"
            ),
            SnapshotError::UnsupportedCompiler { found, expected } => write!(
                f,
                "snapshot was compiled by format revision {found}; this build expects {expected}"
            ),
            SnapshotError::Truncated { offset, need, len } => write!(
                f,
                "snapshot is truncated: need {need} bytes at offset {offset}, file is {len}"
            ),
            SnapshotError::BadSection { kind, detail } => {
                write!(f, "invalid snapshot section {kind}: {detail}")
            }
            SnapshotError::BadChecksum => write!(f, "snapshot payload checksum does not match"),
            SnapshotError::BadLayout(detail) => write!(f, "invalid snapshot layout: {detail}"),
            SnapshotError::BadUtf8 { weight } => {
                write!(f, "snapshot string at byte {weight} is not valid UTF-8")
            }
            SnapshotError::Stale {
                snapshot_revision,
                store_revision,
                snapshot_root,
                store_root,
            } => write!(
                f,
                "snapshot is stale: revision {snapshot_revision} root {snapshot_root:016x}, \
                 store revision {store_revision} root {store_root:016x}"
            ),
        }
    }
}

impl std::error::Error for SnapshotError {}

impl From<std::io::Error> for SnapshotError {
    fn from(error: std::io::Error) -> Self {
        SnapshotError::Io(error)
    }
}

/// One decoded edge endpoint. The ordinal is the symbol's dense position in the
/// snapshot; use [`Snapshot::symbol_at`] to turn it back into a symbol.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EdgeRef {
    pub ordinal: u32,
    pub channel: u8,
    pub evidence: u8,
    pub confidence: f64,
    /// Packed metadata, exactly as stored.
    pub raw: u32,
}

impl EdgeRef {
    pub fn channel_name(self) -> &'static str {
        Channel::ALL
            .get(self.channel as usize)
            .map(|channel| channel.as_str())
            .unwrap_or("unknown")
    }

    pub fn evidence_name(self) -> &'static str {
        evidence_name(self.evidence)
    }

    /// The proof rule: only resolved-symbol and span-attributed hops count.
    pub fn is_verified_evidence(self) -> bool {
        matches!(self.evidence, EVIDENCE_RESOLVED | EVIDENCE_SPAN)
    }
}

pub const EVIDENCE_RESOLVED: u8 = 0;
pub const EVIDENCE_SPAN: u8 = 1;
pub const EVIDENCE_MODULE: u8 = 2;
pub const EVIDENCE_NAME: u8 = 3;
pub const EVIDENCE_DYNAMIC: u8 = 4;
pub const EVIDENCE_INFERRED: u8 = 5;

pub fn evidence_name(code: u8) -> &'static str {
    match code {
        EVIDENCE_RESOLVED => "resolved",
        EVIDENCE_SPAN => "span",
        EVIDENCE_MODULE => "module",
        EVIDENCE_NAME => "name",
        EVIDENCE_DYNAMIC => "dynamic",
        EVIDENCE_INFERRED => "inferred",
        _ => "unknown",
    }
}

fn evidence_code(evidence: &Evidence) -> u8 {
    match evidence {
        Evidence::ResolvedSymbol { .. } => EVIDENCE_RESOLVED,
        Evidence::SpanAttribution { .. } => EVIDENCE_SPAN,
        Evidence::ResolvedModule { .. } => EVIDENCE_MODULE,
        Evidence::NameMatch { .. } => EVIDENCE_NAME,
        Evidence::DynamicDispatch { .. } => EVIDENCE_DYNAMIC,
        Evidence::Inferred { .. } => EVIDENCE_INFERRED,
    }
}

/// A CSR slice of edges, decoded lazily so a high-degree node does not allocate
/// a vector just to be counted.
#[derive(Clone, Copy)]
pub struct EdgeSlice<'a> {
    records: &'a [u8],
    reverse: bool,
}

impl<'a> EdgeSlice<'a> {
    pub fn len(&self) -> usize {
        self.records.len() / 8
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<EdgeRef> {
        if index >= self.len() {
            return None;
        }
        let at = index * 8;
        let ordinal = read_u32_at(self.records, at)?;
        let raw = read_u32_at(self.records, at + 4)?;
        Some(EdgeRef {
            ordinal,
            channel: (raw & 0x7) as u8,
            evidence: ((raw >> 3) & 0x7) as u8,
            confidence: ((raw >> 8) & 0xff) as f64 / 255.0,
            raw,
        })
    }

    pub fn iter(&self) -> EdgeIter<'a> {
        EdgeIter {
            slice: *self,
            index: 0,
        }
    }

    pub fn to_vec(&self) -> Vec<EdgeRef> {
        self.iter().collect()
    }

    /// Whether this side is the reverse adjacency. Kept so a caller can orient
    /// an edge without knowing which CSR it came from.
    pub fn is_reverse(&self) -> bool {
        self.reverse
    }
}

impl fmt::Debug for EdgeSlice<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

pub struct EdgeIter<'a> {
    slice: EdgeSlice<'a>,
    index: usize,
}

impl Iterator for EdgeIter<'_> {
    type Item = EdgeRef;

    fn next(&mut self) -> Option<Self::Item> {
        let item = self.slice.get(self.index)?;
        self.index += 1;
        Some(item)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.slice.len().saturating_sub(self.index);
        (remaining, Some(remaining))
    }
}

impl ExactSizeIterator for EdgeIter<'_> {}

impl<'a> IntoIterator for EdgeSlice<'a> {
    type Item = EdgeRef;
    type IntoIter = EdgeIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl<'a> IntoIterator for &EdgeSlice<'a> {
    type Item = EdgeRef;
    type IntoIter = EdgeIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Snapshot")
            .field("revision", &self.revision)
            .field("index_root", &self.index_root)
            .field("symbols", &self.symbols)
            .field("edges", &self.edges)
            .field("bytes", &self.bytes.len())
            .finish()
    }
}

/// A borrowed symbol view. All strings point into the mapped snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SymbolView<'a> {
    pub ordinal: u32,
    pub id: u64,
    pub file: u64,
    pub kind: SymbolKind,
    pub name: &'a str,
    pub qualified_name: &'a str,
    pub path: &'a str,
    pub start_line: u32,
    pub end_line: u32,
    pub container: Option<u32>,
}

/// A ranked resolve candidate, owned because it crosses command boundaries.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SnapshotCandidate {
    pub id: u64,
    pub ordinal: u32,
    pub name: String,
    pub qualified_name: String,
    pub file: String,
    pub kind: String,
    pub start_line: u32,
    pub provenance: String,
    pub selector: String,
    pub recommended: bool,
    /// True when the query matched the bare name or qualified name exactly.
    pub exact: bool,
}

/// A node reached by blast.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct BlastNode {
    pub ordinal: u32,
    pub depth: u32,
    pub parent: u32,
    pub channel: u8,
    pub evidence: u8,
    pub confidence: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlastView {
    pub root: u32,
    pub nodes: Vec<BlastNode>,
    pub visited: usize,
    pub truncated: bool,
}

/// One hop on a path, always oriented the way the edge is stored.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PathHop {
    pub from: u32,
    pub to: u32,
    pub channel: u8,
    pub evidence: u8,
    pub confidence: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PathOptions {
    /// Default: true. An undirected answer is never verified.
    pub directed: bool,
    /// Allow name matches, dynamic dispatch and inferred hops.
    pub heuristic: bool,
    /// Minimum confidence for a hop to count as verified.
    pub min_confidence: f64,
    pub visited_limit: usize,
}

impl PathOptions {
    pub fn directed() -> Self {
        PathOptions {
            directed: true,
            heuristic: false,
            min_confidence: VERIFIED_CONFIDENCE,
            visited_limit: DEFAULT_VISITED_LIMIT,
        }
    }

    pub fn undirected() -> Self {
        PathOptions {
            directed: false,
            ..PathOptions::directed()
        }
    }

    pub fn heuristic() -> Self {
        PathOptions {
            heuristic: true,
            ..PathOptions::directed()
        }
    }

    fn allows(&self, meta: u32) -> bool {
        let edge = EdgeRef {
            ordinal: 0,
            channel: (meta & 0x7) as u8,
            evidence: ((meta >> 3) & 0x7) as u8,
            confidence: ((meta >> 8) & 0xff) as f64 / 255.0,
            raw: meta,
        };
        if self.heuristic {
            return true;
        }
        edge.is_verified_evidence() && edge.confidence >= self.min_confidence
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PathView {
    pub from: u32,
    pub to: u32,
    pub found: bool,
    pub directed: bool,
    pub heuristic: bool,
    pub verified: bool,
    pub confidence: f64,
    pub nodes: Vec<u32>,
    pub hops: Vec<PathHop>,
    pub tiers: Vec<TierCount>,
    pub visited: usize,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TierCount {
    pub evidence: String,
    pub hops: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotStats {
    pub revision: u64,
    pub index_root: u64,
    pub files: usize,
    pub symbols: usize,
    pub edges: usize,
    /// Edges actually stored in the CSR after self-edge removal and channel
    /// de-duplication. `edges` is the store's source count.
    #[serde(default)]
    pub graph_edges: usize,
    pub bytes: u64,
    pub checksum: String,
    pub checksum_algorithm: String,
    pub compiler_version: u32,
    pub path: String,
    pub age_ms: u64,
}

/// Compile result, with the evidence the release needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompileStats {
    pub path: String,
    pub revision: u64,
    pub index_root: u64,
    pub files: usize,
    pub symbols: usize,
    pub edges: usize,
    pub bytes: u64,
    pub compile_ms: u64,
    pub checksum: String,
}

/// The validated snapshot.
pub struct Snapshot {
    bytes: Bytes,
    revision: u64,
    index_root: u64,
    compiler_version: u32,
    checksum: [u8; 32],
    sections: [Option<Range<usize>>; KIND_MAX],
    symbols: usize,
    edges: usize,
    source_edges: usize,
    checksum_algorithm: u32,
    god_nodes: Vec<u32>,
}

enum Bytes {
    Mapped(Mmap),
    Owned(Vec<u8>),
}

impl std::ops::Deref for Bytes {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        match self {
            Bytes::Mapped(mmap) => mmap,
            Bytes::Owned(bytes) => bytes,
        }
    }
}

impl Snapshot {
    /// Open and validate a snapshot file.
    pub fn open(path: &Path) -> Result<Snapshot, SnapshotError> {
        let file = File::open(path)?;
        let mmap = unsafe { Mmap::map(&file)? };
        Snapshot::from_bytes(Bytes::Mapped(mmap))
    }

    /// Open an immutable in-memory copy. Used by tests and by a caller that
    /// already holds the bytes.
    pub fn open_bytes(bytes: Vec<u8>) -> Result<Snapshot, SnapshotError> {
        Snapshot::from_bytes(Bytes::Owned(bytes))
    }

    fn from_bytes(bytes: Bytes) -> Result<Snapshot, SnapshotError> {
        let len = bytes.len();
        if len < HEADER_FIXED {
            return Err(SnapshotError::Truncated {
                offset: 0,
                need: HEADER_FIXED,
                len,
            });
        }
        if bytes[..16] != MAGIC {
            return Err(SnapshotError::BadMagic);
        }
        let version = read_u32_at(&bytes, 16).ok_or(SnapshotError::BadLayout("version"))?;
        if version != SNAPSHOT_VERSION {
            return Err(SnapshotError::UnsupportedVersion {
                found: version,
                expected: SNAPSHOT_VERSION,
            });
        }
        let compiler_version =
            read_u32_at(&bytes, 20).ok_or(SnapshotError::BadLayout("compiler version"))?;
        if compiler_version != COMPILER_VERSION {
            return Err(SnapshotError::UnsupportedCompiler {
                found: compiler_version,
                expected: COMPILER_VERSION,
            });
        }
        let revision = read_u64_at(&bytes, 24).ok_or(SnapshotError::BadLayout("revision"))?;
        let index_root = read_u64_at(&bytes, 32).ok_or(SnapshotError::BadLayout("index root"))?;
        let mut checksum = [0u8; 32];
        checksum.copy_from_slice(&bytes[40..72]);
        let section_count =
            read_u32_at(&bytes, 72).ok_or(SnapshotError::BadLayout("section count"))? as usize;

        let table_end = HEADER_FIXED
            .checked_add(
                section_count
                    .checked_mul(SECTION_ENTRY)
                    .ok_or(SnapshotError::BadLayout("section table overflow"))?,
            )
            .ok_or(SnapshotError::BadLayout("section table overflow"))?;
        if table_end > len {
            return Err(SnapshotError::Truncated {
                offset: HEADER_FIXED,
                need: table_end,
                len,
            });
        }

        let mut sections: [Option<Range<usize>>; KIND_MAX] = Default::default();
        let mut ranges: Vec<(u32, Range<usize>)> = Vec::with_capacity(section_count);
        for index in 0..section_count {
            let at = HEADER_FIXED + index * SECTION_ENTRY;
            let offset =
                read_u64_at(&bytes, at).ok_or(SnapshotError::BadLayout("offset"))? as usize;
            let length =
                read_u64_at(&bytes, at + 8).ok_or(SnapshotError::BadLayout("length"))? as usize;
            let kind = read_u32_at(&bytes, at + 16).ok_or(SnapshotError::BadLayout("kind"))?;
            let end = offset
                .checked_add(length)
                .ok_or(SnapshotError::BadLayout("section overflow"))?;
            if end > len {
                return Err(SnapshotError::Truncated {
                    offset,
                    need: end,
                    len,
                });
            }
            if kind as usize >= KIND_MAX {
                return Err(SnapshotError::BadSection {
                    kind,
                    detail: "unknown section kind".to_string(),
                });
            }
            if sections[kind as usize].is_some() {
                return Err(SnapshotError::BadSection {
                    kind,
                    detail: "duplicate section".to_string(),
                });
            }
            sections[kind as usize] = Some(offset..end);
            ranges.push((kind, offset..end));
        }
        ranges.sort_by_key(|(_, range)| range.start);
        if let Some((_, first)) = ranges.first() {
            if first.start != table_end {
                return Err(SnapshotError::BadLayout(
                    "payload does not start after the table",
                ));
            }
        }
        for pair in ranges.windows(2) {
            if pair[0].1.end != pair[1].1.start {
                return Err(SnapshotError::BadLayout("sections overlap or leave a gap"));
            }
        }
        if let Some((_, last)) = ranges.last() {
            if last.end != len {
                return Err(SnapshotError::BadLayout(
                    "trailing bytes after the last section",
                ));
            }
        }

        let payload = &bytes[table_end..];
        let actual = payload_checksum(payload);
        if actual != checksum {
            return Err(SnapshotError::BadChecksum);
        }

        let symbols = section_len(&sections, KIND_SYMBOLS) / SYMBOL_RECORD;
        let edges = section_len(&sections, KIND_FORWARD_CSR).saturating_sub((symbols + 1) * 4) / 8;

        let mut god_nodes = Vec::new();
        if let Some(range) = sections
            .get(KIND_GOD_NODES as usize)
            .and_then(|r| r.clone())
        {
            let section = &bytes[range];
            for index in 0..section.len() / 4 {
                if let Some(value) = read_u32_at(section, index * 4) {
                    god_nodes.push(value);
                }
            }
        }

        let (source_edges, checksum_algorithm) = sections
            .get(KIND_TRAILERS as usize)
            .and_then(|range| range.clone())
            .map(|range| {
                let trailer = &bytes[range];
                (
                    read_u64_at(trailer, 0)
                        .map(|value| value as usize)
                        .unwrap_or(edges),
                    read_u32_at(trailer, 8).unwrap_or(CHECKSUM_SHA256),
                )
            })
            .unwrap_or((edges, CHECKSUM_SHA256));
        if checksum_algorithm != CHECKSUM_BLAKE3_256 {
            return Err(SnapshotError::BadLayout(
                "snapshot checksum algorithm is not BLAKE3-256",
            ));
        }
        let snapshot = Snapshot {
            bytes,
            revision,
            index_root,
            compiler_version,
            checksum,
            sections,
            symbols,
            edges,
            source_edges,
            checksum_algorithm,
            god_nodes,
        };
        snapshot.validate(symbols, edges)?;
        Ok(snapshot)
    }

    fn validate(&self, symbols: usize, edges: usize) -> Result<(), SnapshotError> {
        let v = symbols;

        let symbols_len = section_len(&self.sections, KIND_SYMBOLS);
        if symbols_len % SYMBOL_RECORD != 0 {
            return Err(SnapshotError::BadSection {
                kind: KIND_SYMBOLS,
                detail: format!("length {symbols_len} is not a multiple of {SYMBOL_RECORD}"),
            });
        }
        for ordinal in 0..v {
            if self.symbol_at(ordinal as u32).is_none() {
                return Err(SnapshotError::BadSection {
                    kind: KIND_SYMBOLS,
                    detail: format!("symbol {ordinal} has an invalid record or string"),
                });
            }
        }

        let files = self.section(KIND_FILES)?;
        if files.len() % FILE_RECORD != 0 {
            return Err(SnapshotError::BadSection {
                kind: KIND_FILES,
                detail: "file section is not record-aligned".to_string(),
            });
        }
        for at in (0..files.len()).step_by(FILE_RECORD) {
            let path_len =
                read_u32_at(files, at + 12).ok_or(SnapshotError::BadLayout("path len"))? as usize;
            let path_off =
                read_u32_at(files, at + 8).ok_or(SnapshotError::BadLayout("path off"))? as usize;
            let end = path_off
                .checked_add(path_len)
                .ok_or(SnapshotError::BadLayout("path overflow"))?;
            if self.slice_str(path_off..end).is_none() {
                return Err(SnapshotError::BadSection {
                    kind: KIND_NAMES,
                    detail: "file path is not valid UTF-8".to_string(),
                });
            }
        }

        let ids = self.section(KIND_ID_INDEX)?;
        if ids.len() != v * ID_RECORD {
            return Err(SnapshotError::BadSection {
                kind: KIND_ID_INDEX,
                detail: format!("expected {} bytes, found {}", v * ID_RECORD, ids.len()),
            });
        }
        let mut previous: Option<u64> = None;
        for at in (0..ids.len()).step_by(ID_RECORD) {
            let id = read_u64_at(ids, at).ok_or(SnapshotError::BadLayout("id"))?;
            if previous.is_some_and(|previous| previous >= id) {
                return Err(SnapshotError::BadSection {
                    kind: KIND_ID_INDEX,
                    detail: "id index is not strictly sorted".to_string(),
                });
            }
            previous = Some(id);
        }

        let name_index = self.section(KIND_NAME_INDEX)?;
        if name_index.len() % NAME_RECORD != 0 {
            return Err(SnapshotError::BadSection {
                kind: KIND_NAME_INDEX,
                detail: "name index is not record-aligned".to_string(),
            });
        }
        let mut previous_key: Option<u64> = None;
        for at in (0..name_index.len()).step_by(NAME_RECORD) {
            let key = read_u64_at(name_index, at).ok_or(SnapshotError::BadLayout("hash"))?;
            let ordinal = ((key & 0xFFFF_FFFF) >> 3) as u32;
            let field = (key & 0x7) as u8;
            if ordinal as usize >= v {
                return Err(SnapshotError::BadSection {
                    kind: KIND_NAME_INDEX,
                    detail: format!("ordinal {ordinal} is outside 0..{v}"),
                });
            }
            if field > 3 {
                return Err(SnapshotError::BadSection {
                    kind: KIND_NAME_INDEX,
                    detail: "name field is outside 0..4".to_string(),
                });
            }
            if previous_key.is_some_and(|previous| previous > key) {
                return Err(SnapshotError::BadSection {
                    kind: KIND_NAME_INDEX,
                    detail: "name index is not sorted".to_string(),
                });
            }
            previous_key = Some(key);
        }

        for (kind, reverse) in [(KIND_FORWARD_CSR, false), (KIND_REVERSE_CSR, true)] {
            let csr = self.section(kind)?;
            if csr.len() < (v + 1) * 4 {
                return Err(SnapshotError::BadSection {
                    kind,
                    detail: "offset table is too short".to_string(),
                });
            }
            let records = (csr.len() - (v + 1) * 4) / 8;
            if (csr.len() - (v + 1) * 4) % 8 != 0 {
                return Err(SnapshotError::BadSection {
                    kind,
                    detail: "edge records are not aligned".to_string(),
                });
            }
            let mut last_offset = 0u32;
            for ordinal in 0..=v {
                let offset =
                    read_u32_at(csr, ordinal * 4).ok_or(SnapshotError::BadLayout("csr offset"))?;
                if ordinal == 0 && offset != 0 {
                    return Err(SnapshotError::BadSection {
                        kind,
                        detail: "CSR must start at zero".to_string(),
                    });
                }
                if offset < last_offset {
                    return Err(SnapshotError::BadSection {
                        kind,
                        detail: "CSR offsets are not monotonic".to_string(),
                    });
                }
                if ordinal == v && offset as usize != records {
                    return Err(SnapshotError::BadSection {
                        kind,
                        detail: format!("CSR ends at {offset}, expected {records}"),
                    });
                }
                last_offset = offset;
            }
            let base = (v + 1) * 4;
            for index in 0..records {
                let at = base + index * 8;
                let ordinal =
                    read_u32_at(csr, at).ok_or(SnapshotError::BadLayout("csr ordinal"))?;
                if ordinal as usize >= v {
                    return Err(SnapshotError::BadSection {
                        kind,
                        detail: format!("edge target {ordinal} is outside 0..{v}"),
                    });
                }
            }
            let _ = reverse;
        }

        let communities = self.section(KIND_COMMUNITIES)?;
        if communities.len() != v * 4 {
            return Err(SnapshotError::BadSection {
                kind: KIND_COMMUNITIES,
                detail: "community section must hold one u32 per symbol".to_string(),
            });
        }
        let god = self.section(KIND_GOD_NODES)?;
        if god.len() % 4 != 0 {
            return Err(SnapshotError::BadSection {
                kind: KIND_GOD_NODES,
                detail: "god node section is not u32-aligned".to_string(),
            });
        }
        for at in (0..god.len()).step_by(4) {
            let ordinal = read_u32_at(god, at).ok_or(SnapshotError::BadLayout("god node"))?;
            if ordinal as usize >= v {
                return Err(SnapshotError::BadSection {
                    kind: KIND_GOD_NODES,
                    detail: "god node ordinal is outside the symbol table".to_string(),
                });
            }
        }

        if self.edges != edges {
            return Err(SnapshotError::BadLayout(
                "edge count does not match the CSR",
            ));
        }
        Ok(())
    }

    fn section(&self, kind: u32) -> Result<&[u8], SnapshotError> {
        let range = self
            .sections
            .get(kind as usize)
            .and_then(|range| range.clone())
            .ok_or(SnapshotError::BadSection {
                kind,
                detail: "section is missing".to_string(),
            })?;
        Ok(&self.bytes[range])
    }

    fn slice_str(&self, range: Range<usize>) -> Option<&str> {
        let names = self.section(KIND_NAMES).ok()?;
        std::str::from_utf8(names.get(range)?).ok()
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn index_root(&self) -> u64 {
        self.index_root
    }

    pub fn compiler_version(&self) -> u32 {
        self.compiler_version
    }

    pub fn checksum(&self) -> String {
        lower_hex(&self.checksum)
    }

    pub fn symbol_count(&self) -> usize {
        self.symbols
    }

    pub fn edge_count(&self) -> usize {
        self.edges
    }

    pub fn is_empty(&self) -> bool {
        self.symbols == 0
    }

    pub fn stats(&self) -> SnapshotStats {
        let path = String::new();
        SnapshotStats {
            revision: self.revision,
            index_root: self.index_root,
            files: self.file_count(),
            symbols: self.symbols,
            edges: self.source_edges,
            graph_edges: self.edges,
            bytes: self.bytes.len() as u64,
            checksum: self.checksum(),
            checksum_algorithm: self.checksum_algorithm_name().to_string(),
            compiler_version: self.compiler_version,
            path,
            age_ms: 0,
        }
    }

    pub fn checksum_algorithm(&self) -> u32 {
        self.checksum_algorithm
    }

    pub fn checksum_algorithm_name(&self) -> &'static str {
        match self.checksum_algorithm {
            CHECKSUM_BLAKE3_256 => "blake3-256",
            CHECKSUM_SHA256 => "sha256",
            _ => "unknown",
        }
    }

    /// Reject a snapshot compiled from a different index state.
    pub fn ensure_current(&self, revision: u64, index_root: u64) -> Result<(), SnapshotError> {
        if self.revision != revision || self.index_root != index_root {
            return Err(SnapshotError::Stale {
                snapshot_revision: self.revision,
                store_revision: revision,
                snapshot_root: self.index_root,
                store_root: index_root,
            });
        }
        Ok(())
    }

    pub fn file_count(&self) -> usize {
        self.sections
            .get(KIND_FILES as usize)
            .and_then(|range| range.clone())
            .map(|range| range.len() / FILE_RECORD)
            .unwrap_or(0)
    }

    /// A symbol by its stable id. O(log V).
    pub fn symbol(&self, id: u64) -> Option<SymbolView<'_>> {
        let ordinal = self.ordinal_of(id)?;
        self.symbol_at(ordinal)
    }

    pub fn ordinal_of(&self, id: u64) -> Option<u32> {
        let ids = self.section(KIND_ID_INDEX).ok()?;
        let count = ids.len() / ID_RECORD;
        let mut low = 0usize;
        let mut high = count;
        while low < high {
            let mid = (low + high) / 2;
            let found = read_u64_at(ids, mid * ID_RECORD)?;
            match found.cmp(&id) {
                std::cmp::Ordering::Less => low = mid + 1,
                std::cmp::Ordering::Greater => high = mid,
                std::cmp::Ordering::Equal => return Some(mid as u32),
            }
        }
        None
    }

    pub fn symbol_at(&self, ordinal: u32) -> Option<SymbolView<'_>> {
        if ordinal as usize >= self.symbols {
            return None;
        }
        let symbols = self.section(KIND_SYMBOLS).ok()?;
        let at = ordinal as usize * SYMBOL_RECORD;
        let record = symbols.get(at..at + SYMBOL_RECORD)?;
        let id = read_u64_at(record, 0)?;
        let file_index = read_u32_at(record, 8)? as usize;
        let kind_code = *record.get(12)?;
        let kind = *SymbolKind::ALL.get(kind_code as usize)?;
        let start_line = read_u32_at(record, 14)?;
        let end_line = read_u32_at(record, 18)?;
        let name = self.string_at(record, 22)?;
        let qualified_name = self.string_at(record, 28)?;
        let path = self.file_path_at(file_index)?;
        let file = self.file_id_at(file_index)?;
        let container = read_u32_at(record, 34).filter(|value| *value != NO_CONTAINER);
        Some(SymbolView {
            ordinal,
            id,
            file,
            kind,
            name,
            qualified_name,
            path,
            start_line,
            end_line,
            container,
        })
    }

    fn string_at<'a>(&'a self, record: &'a [u8], at: usize) -> Option<&'a str> {
        let offset = read_u32_at(record, at)? as usize;
        let length = read_u16_at(record, at + 4)? as usize;
        let names = self.section(KIND_NAMES).ok()?;
        let end = offset.checked_add(length)?;
        std::str::from_utf8(names.get(offset..end)?).ok()
    }

    fn file_record(&self, index: usize) -> Option<&[u8]> {
        let files = self.section(KIND_FILES).ok()?;
        let at = index.checked_mul(FILE_RECORD)?;
        files.get(at..at + FILE_RECORD)
    }

    fn file_id_at(&self, index: usize) -> Option<u64> {
        read_u64_at(self.file_record(index)?, 0)
    }

    fn file_path_at<'a>(&'a self, index: usize) -> Option<&'a str> {
        let record = self.file_record(index)?;
        let offset = read_u32_at(record, 8)? as usize;
        let length = read_u32_at(record, 12)? as usize;
        let names = self.section(KIND_NAMES).ok()?;
        let end = offset.checked_add(length)?;
        std::str::from_utf8(names.get(offset..end)?).ok()
    }

    /// Forward edges: ordinal -> ordinals this symbol points at.
    pub fn callees(&self, ordinal: u32) -> EdgeSlice<'_> {
        self.edges_at(KIND_FORWARD_CSR, ordinal)
    }

    /// Reverse edges: ordinal -> ordinals that point at this symbol.
    pub fn callers(&self, ordinal: u32) -> EdgeSlice<'_> {
        self.edges_at(KIND_REVERSE_CSR, ordinal)
    }

    fn edges_at(&self, kind: u32, ordinal: u32) -> EdgeSlice<'_> {
        let empty = EdgeSlice {
            records: &[],
            reverse: false,
        };
        if ordinal as usize >= self.symbols {
            return empty;
        }
        let Ok(csr) = self.section(kind) else {
            return empty;
        };
        let at = ordinal as usize * 4;
        let Some(start) = read_u32_at(csr, at) else {
            return empty;
        };
        let Some(end) = read_u32_at(csr, at + 4) else {
            return empty;
        };
        let base = (self.symbols + 1) * 4;
        let start = base + start as usize * 8;
        let end = base + end as usize * 8;
        match csr.get(start..end) {
            Some(records) => EdgeSlice {
                records,
                reverse: kind == KIND_REVERSE_CSR,
            },
            None => empty,
        }
    }

    pub fn god_nodes(&self, limit: usize) -> &[u32] {
        let count = self.god_nodes.len().min(limit);
        &self.god_nodes[..count]
    }

    pub fn community_of(&self, ordinal: u32) -> Option<u32> {
        let section = self.section(KIND_COMMUNITIES).ok()?;
        read_u32_at(section, ordinal as usize * 4)
    }
}

/// BLAKE3-256 of the payload. v0.3.1's plan originally specified SHA-256, but
/// the platform SHA-256 implementations top out at ~1 GB/s here (16 ms for a
/// 16 MB snapshot, which is most of the compile budget). BLAKE3 is a 256-bit
/// cryptographic checksum with SIMD/AVX2 throughput several times higher.
/// The byte is verified at open; the algorithm is named in `checksum_algorithm`.
fn payload_checksum(bytes: &[u8]) -> [u8; 32] {
    *blake3::hash(bytes).as_bytes()
}

fn section_len(sections: &[Option<Range<usize>>; KIND_MAX], kind: u32) -> usize {
    sections
        .get(kind as usize)
        .and_then(|range| range.clone())
        .map(|range| range.len())
        .unwrap_or(0)
}

fn read_u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    let slice = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes(slice.try_into().ok()?))
}

fn read_u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes(slice.try_into().ok()?))
}

fn read_u64_at(bytes: &[u8], at: usize) -> Option<u64> {
    let slice = bytes.get(at..at.checked_add(8)?)?;
    Some(u64::from_le_bytes(slice.try_into().ok()?))
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn lower_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn hash64(text: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in text.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100_0000_01b3);
    }
    hash
}

/// Name index entries are 8 bytes: a 32-bit hash in the high half and
/// `(ordinal << 3) | field` in the low half. A 32-bit collision only adds
/// candidates, which `resolve` filters by comparing the actual strings.
fn name_key(hash: u64, ordinal: u32, field: u8) -> u64 {
    ((hash as u32 as u64) << 32) | (((ordinal as u64) << 3) | field as u64)
}

/// Stable 4-pass LSD radix sort for the 64-bit name keys. `sort_unstable` on
/// 200k keys was 5 ms; four 16-bit passes are memory-linear and stable, which
/// also keeps equal-hash entries in ordinal order.
fn radix_sort_u64(values: &mut Vec<u64>) {
    const BUCKETS: usize = 1 << 16;
    let mut scratch = vec![0u64; values.len()];
    let mut counts = vec![0usize; BUCKETS];
    for shift in [0u32, 16, 32, 48] {
        counts.iter_mut().for_each(|count| *count = 0);
        for value in values.iter() {
            counts[((value >> shift) & 0xFFFF) as usize] += 1;
        }
        let mut sum = 0usize;
        for count in counts.iter_mut() {
            let current = *count;
            *count = sum;
            sum += current;
        }
        for value in values.iter() {
            let bucket = ((value >> shift) & 0xFFFF) as usize;
            scratch[counts[bucket]] = *value;
            counts[bucket] += 1;
        }
        std::mem::swap(values, &mut scratch);
    }
}

fn packed_meta(channel: Channel, evidence: &Evidence, confidence: f64) -> u32 {
    let channel = channel as u32 & 0x7;
    let evidence = evidence_code(evidence) as u32 & 0x7;
    let confidence = (confidence.clamp(0.0, 1.0) * 255.0).round() as u32 & 0xff;
    channel | (evidence << 3) | (confidence << 8)
}

struct SymbolSections {
    symbols: Vec<u8>,
    files: Vec<u8>,
    names: Vec<u8>,
    name_index: Vec<u8>,
    ids: Vec<u8>,
}

struct SymbolChunk {
    records: Vec<u8>,
    names: Vec<u8>,
    name_index: Vec<u64>,
    ids: Vec<u64>,
}

fn build_symbol_chunk(
    chunk: &[&SymbolEntity],
    start_ordinal: u32,
    ordinal_of: &HashMap<u64, u32>,
    file_indices: &HashMap<u64, u32>,
) -> SymbolChunk {
    let mut records = Vec::with_capacity(chunk.len() * SYMBOL_RECORD);
    let mut names = Vec::with_capacity(chunk.len() * 20);
    let mut name_index: Vec<u64> = Vec::with_capacity(chunk.len().saturating_mul(2));
    let mut ids = Vec::with_capacity(chunk.len());
    for (local, symbol) in chunk.iter().enumerate() {
        let ordinal = start_ordinal + local as u32;
        ids.push(symbol.id.raw());
        let name_off = names.len() as u32;
        names.extend_from_slice(symbol.name.as_bytes());
        let name_len = symbol.name.len().min(u16::MAX as usize) as u16;
        let qname_off = names.len() as u32;
        names.extend_from_slice(symbol.qualified_name.as_bytes());
        let qname_len = symbol.qualified_name.len().min(u16::MAX as usize) as u16;
        let file_index = file_indices.get(&symbol.file.raw()).copied().unwrap_or(0);
        push_u64(&mut records, symbol.id.raw());
        push_u32(&mut records, file_index);
        records.push(symbol.kind as u8);
        records.push(0);
        push_u32(&mut records, symbol.start_line);
        push_u32(&mut records, symbol.end_line);
        push_u32(&mut records, name_off);
        push_u16(&mut records, name_len);
        push_u32(&mut records, qname_off);
        push_u16(&mut records, qname_len);
        push_u32(
            &mut records,
            symbol
                .container
                .and_then(|container| ordinal_of.get(&container.raw()).copied())
                .unwrap_or(NO_CONTAINER),
        );
        push_u16(&mut records, 0);

        name_index.push(name_key(hash64(&symbol.name), ordinal, 0));
        name_index.push(name_key(hash64(&symbol.qualified_name), ordinal, 1));
        // Lowercase entries are only needed when folding actually changes the
        // string. For an already-lowercase name the exact entry is the fold.
        if has_uppercase(&symbol.name) {
            name_index.push(name_key(hash64(&symbol.name.to_lowercase()), ordinal, 2));
        }
        if has_uppercase(&symbol.qualified_name) {
            name_index.push(name_key(
                hash64(&symbol.qualified_name.to_lowercase()),
                ordinal,
                3,
            ));
        }
    }
    radix_sort_u64(&mut name_index);
    SymbolChunk {
        records,
        names,
        name_index,
        ids,
    }
}

fn shift_record_offsets(records: &mut [u8], base: u32) {
    for record in records.chunks_exact_mut(SYMBOL_RECORD) {
        let name_off = read_u32_at(record, 22).unwrap_or(0).saturating_add(base);
        record[22..26].copy_from_slice(&name_off.to_le_bytes());
        let qname_off = read_u32_at(record, 28).unwrap_or(0).saturating_add(base);
        record[28..32].copy_from_slice(&qname_off.to_le_bytes());
    }
}

fn merge_sorted_u64(left: Vec<u64>, right: Vec<u64>) -> Vec<u64> {
    let mut out = Vec::with_capacity(left.len() + right.len());
    let (mut i, mut j) = (0usize, 0usize);
    while i < left.len() && j < right.len() {
        if left[i] <= right[j] {
            out.push(left[i]);
            i += 1;
        } else {
            out.push(right[j]);
            j += 1;
        }
    }
    out.extend_from_slice(&left[i..]);
    out.extend_from_slice(&right[j..]);
    out
}

fn build_symbol_sections(
    rows: &StoreRow,
    ordered_symbols: &[&SymbolEntity],
    ordinal_of: &HashMap<u64, u32>,
) -> SymbolSections {
    let trace = std::env::var_os("VANTA_COMPILE_TRACE").is_some();
    let mut stage = std::time::Instant::now();
    let mark = |name: &str, stage: &mut std::time::Instant| {
        if trace {
            eprintln!(
                "[symbol] {name}: {:.2} ms",
                stage.elapsed().as_secs_f64() * 1000.0
            );
            *stage = std::time::Instant::now();
        }
    };
    let mut files: Vec<(u64, &str)> = rows
        .files
        .iter()
        .map(|file| (file.id.raw(), file.path.as_str()))
        .collect();
    if !files.windows(2).all(|pair| pair[0].0 <= pair[1].0) {
        files.sort_unstable_by_key(|(id, _)| *id);
    }
    let mut path_arena: Vec<u8> = Vec::with_capacity(files.iter().map(|f| f.1.len()).sum());
    let mut file_indices: HashMap<u64, u32> = HashMap::with_capacity(files.len());
    let mut file_paths: Vec<(u32, u32)> = Vec::with_capacity(files.len());
    for (index, (id, path)) in files.iter().enumerate() {
        file_indices.insert(*id, index as u32);
        let offset = path_arena.len() as u32;
        path_arena.extend_from_slice(path.as_bytes());
        file_paths.push((offset, path.len() as u32));
    }
    mark("files", &mut stage);

    let split = ordered_symbols.len() / 2;
    let (mut left, mut right) = std::thread::scope(|scope| {
        let right = scope.spawn(|| {
            build_symbol_chunk(
                &ordered_symbols[split..],
                split as u32,
                ordinal_of,
                &file_indices,
            )
        });
        let left = build_symbol_chunk(&ordered_symbols[..split], 0, ordinal_of, &file_indices);
        (
            left,
            right.join().expect("snapshot symbol compiler panicked"),
        )
    });
    mark("chunks", &mut stage);

    let left_base = path_arena.len() as u32;
    let right_base = left_base.saturating_add(left.names.len() as u32);
    shift_record_offsets(&mut left.records, left_base);
    shift_record_offsets(&mut right.records, right_base);
    let mut names = path_arena;
    names.extend_from_slice(&left.names);
    names.extend_from_slice(&right.names);

    let mut symbols = left.records;
    symbols.extend_from_slice(&right.records);

    let name_index = merge_sorted_u64(left.name_index, right.name_index);
    let mut ids = left.ids;
    ids.extend_from_slice(&right.ids);
    mark("merge", &mut stage);

    let mut file_section = Vec::with_capacity(files.len() * FILE_RECORD);
    for (index, (id, _)) in files.iter().enumerate() {
        let (offset, length) = file_paths[index];
        push_u64(&mut file_section, *id);
        push_u32(&mut file_section, offset);
        push_u32(&mut file_section, length);
    }

    let mut id_section = Vec::with_capacity(ids.len() * ID_RECORD);
    for id in ids {
        push_u64(&mut id_section, id);
    }

    let mut name_section = Vec::with_capacity(name_index.len() * NAME_RECORD);
    for key in name_index {
        push_u64(&mut name_section, key);
    }
    mark("sections", &mut stage);

    SymbolSections {
        symbols,
        files: file_section,
        names,
        name_index: name_section,
        ids: id_section,
    }
}

struct GraphSections {
    forward: Vec<u8>,
    reverse: Vec<u8>,
    god: Vec<u8>,
    communities: Vec<u8>,
    trailers: Vec<u8>,
}

fn build_graph_sections(
    rows: &StoreRow,
    v: usize,
    ordinal_of: &HashMap<u64, u32>,
    communities: Option<&[u32]>,
) -> GraphSections {
    let trace = std::env::var_os("VANTA_COMPILE_TRACE").is_some();
    let mut stage = std::time::Instant::now();
    let mark = |name: &str, stage: &mut std::time::Instant| {
        if trace {
            eprintln!(
                "[graph] {name}: {:.2} ms",
                stage.elapsed().as_secs_f64() * 1000.0
            );
            *stage = std::time::Instant::now();
        }
    };
    // Directed edges, grouped by source with a counting scatter. Sorting the
    // whole edge vector by (source, target, channel) was the largest single
    // cost in the old compiler; counting into source buckets and sorting only
    // the tiny per-source slices is linear in practice for a real call graph.
    // Self edges are excluded: containment makes every symbol reach itself.
    let mut grouped: Vec<(u32, u32, u8, u32)> = Vec::with_capacity(rows.edges.len());
    for edge in &rows.edges {
        let Some(source) = ordinal_of.get(&edge.source.raw()).copied() else {
            continue;
        };
        let Some(target) = ordinal_of.get(&edge.target.raw()).copied() else {
            continue;
        };
        if source == target {
            continue;
        }
        grouped.push((
            source,
            target,
            edge.channel as u8,
            packed_meta(edge.channel, &edge.evidence, edge.confidence),
        ));
    }
    if !grouped
        .windows(2)
        .all(|pair| (pair[0].0, pair[0].1, pair[0].2) <= (pair[1].0, pair[1].1, pair[1].2))
    {
        grouped.sort_unstable_by_key(|edge| (edge.0, edge.1, edge.2));
    }
    grouped.dedup_by(|a, b| a.0 == b.0 && a.1 == b.1 && a.2 == b.2);

    let mut forward_offsets = vec![0u32; v + 1];
    for edge in &grouped {
        forward_offsets[edge.0 as usize + 1] += 1;
    }
    for ordinal in 1..=v {
        forward_offsets[ordinal] += forward_offsets[ordinal - 1];
    }
    let e = grouped.len();
    mark("edges", &mut stage);

    // Reverse CSR: counting scatter by target. The forward side is the
    // already-grouped edge vector.
    let mut reverse_offsets = vec![0u32; v + 1];
    for edge in &grouped {
        reverse_offsets[edge.1 as usize + 1] += 1;
    }
    for ordinal in 1..=v {
        reverse_offsets[ordinal] += reverse_offsets[ordinal - 1];
    }
    let mut reverse_next = reverse_offsets[..v].to_vec();
    let mut reverse_records = vec![0u32; e * 2];
    for edge in &grouped {
        let at = reverse_next[edge.1 as usize] as usize * 2;
        reverse_records[at] = edge.0;
        reverse_records[at + 1] = edge.3;
        reverse_next[edge.1 as usize] += 1;
    }

    let mut forward_csr = Vec::with_capacity((v + 1) * 4 + e * 8);
    for offset in &forward_offsets {
        push_u32(&mut forward_csr, *offset);
    }
    for edge in &grouped {
        push_u32(&mut forward_csr, edge.1);
        push_u32(&mut forward_csr, edge.3);
    }

    let mut reverse_csr = Vec::with_capacity((v + 1) * 4 + e * 8);
    for offset in &reverse_offsets {
        push_u32(&mut reverse_csr, *offset);
    }
    for value in reverse_records {
        reverse_csr.extend_from_slice(&value.to_le_bytes());
    }

    mark("csr", &mut stage);
    // God nodes: total degree, descending, ties by ordinal.
    let mut degrees: Vec<(u32, u32)> = (0..v)
        .map(|ordinal| {
            let out = forward_offsets[ordinal + 1] - forward_offsets[ordinal];
            let inp = reverse_offsets[ordinal + 1] - reverse_offsets[ordinal];
            (out + inp, ordinal as u32)
        })
        .collect();
    let keep = GOD_NODE_LIMIT.min(v);
    if degrees.len() > keep && keep > 0 {
        degrees.select_nth_unstable_by(keep, |a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        degrees.truncate(keep);
    }
    degrees.sort_unstable_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut god = Vec::with_capacity(keep * 4);
    for (_, ordinal) in degrees.into_iter().take(keep) {
        push_u32(&mut god, ordinal);
    }

    let mut trailers = Vec::with_capacity(12);
    push_u64(&mut trailers, rows.edges.len() as u64);
    push_u32(&mut trailers, CHECKSUM_BLAKE3_256);

    mark("god", &mut stage);
    let mut community_section = Vec::with_capacity(v * 4);
    for ordinal in 0..v {
        push_u32(
            &mut community_section,
            communities
                .and_then(|labels| labels.get(ordinal).copied())
                .unwrap_or(0),
        );
    }

    GraphSections {
        forward: forward_csr,
        reverse: reverse_csr,
        god,
        communities: community_section,
        trailers,
    }
}

/// Compile rows into snapshot bytes. This is pure: same rows, same bytes.
pub fn compile(rows: &StoreRow, index_root: u64, communities: Option<&[u32]>) -> Vec<u8> {
    let trace = std::env::var_os("VANTA_COMPILE_TRACE").is_some();
    let mut stage = std::time::Instant::now();
    let mark = |name: &str, stage: &mut std::time::Instant| {
        if trace {
            eprintln!(
                "[compile] {name}: {:.2} ms",
                stage.elapsed().as_secs_f64() * 1000.0
            );
            *stage = std::time::Instant::now();
        }
    };
    let mut ordered_symbols: Vec<&SymbolEntity> = rows.symbols.iter().collect();
    if !ordered_symbols
        .windows(2)
        .all(|pair| pair[0].id.raw() <= pair[1].id.raw())
    {
        ordered_symbols.sort_unstable_by_key(|symbol| symbol.id.raw());
    }

    // Ordinals are assigned before records are built so a container can point
    // at a symbol that sorts after it.
    let mut ordinal_of: HashMap<u64, u32> = HashMap::with_capacity(ordered_symbols.len());
    for (ordinal, symbol) in ordered_symbols.iter().enumerate() {
        ordinal_of.insert(symbol.id.raw(), ordinal as u32);
    }
    let v = ordered_symbols.len();

    // Symbols/names and edges/CSR are independent halves of the same immutable
    // rows. Building them concurrently is the difference between a 40 ms and a
    // 60 ms compile on a 100k-symbol corpus.
    let (symbols, graph) = std::thread::scope(|scope| {
        let graph = scope.spawn(|| build_graph_sections(rows, v, &ordinal_of, communities));
        let symbols = build_symbol_sections(rows, &ordered_symbols, &ordinal_of);
        let graph = graph.join().expect("snapshot graph compiler panicked");
        (symbols, graph)
    });
    mark("parallel sections", &mut stage);

    let sections = vec![
        (KIND_SYMBOLS, symbols.symbols),
        (KIND_FILES, symbols.files),
        (KIND_NAMES, symbols.names),
        (KIND_NAME_INDEX, symbols.name_index),
        (KIND_ID_INDEX, symbols.ids),
        (KIND_FORWARD_CSR, graph.forward),
        (KIND_REVERSE_CSR, graph.reverse),
        (KIND_EDGE_META, Vec::new()),
        (KIND_GOD_NODES, graph.god),
        (KIND_COMMUNITIES, graph.communities),
        (KIND_TRAILERS, graph.trailers),
    ];

    let bytes = assemble(rows.revision.value(), index_root, sections);
    mark("assemble", &mut stage);
    bytes
}

fn assemble(revision: u64, index_root: u64, sections: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    let count = sections.len();
    let table_end = HEADER_FIXED + count * SECTION_ENTRY;
    let payload_len: usize = sections.iter().map(|(_, bytes)| bytes.len()).sum();
    let mut out = Vec::with_capacity(table_end + payload_len);
    out.extend_from_slice(&MAGIC);
    push_u32(&mut out, SNAPSHOT_VERSION);
    push_u32(&mut out, COMPILER_VERSION);
    push_u64(&mut out, revision);
    push_u64(&mut out, index_root);
    out.extend_from_slice(&[0u8; 32]);
    push_u32(&mut out, count as u32);

    let mut offset = table_end as u64;
    for (kind, bytes) in &sections {
        if std::env::var_os("VANTA_COMPILE_TRACE").is_some() {
            eprintln!("[compile] section {kind}: {} bytes", bytes.len());
        }
        push_u64(&mut out, offset);
        push_u64(&mut out, bytes.len() as u64);
        push_u32(&mut out, *kind);
        push_u32(&mut out, 0);
        offset += bytes.len() as u64;
    }
    let payload_start = out.len();
    for (_, bytes) in &sections {
        out.extend_from_slice(bytes);
    }
    let checksum_started = std::time::Instant::now();
    let checksum = payload_checksum(&out[payload_start..]);
    if std::env::var_os("VANTA_COMPILE_TRACE").is_some() {
        eprintln!(
            "[compile] checksum: {:.2} ms for {} bytes",
            checksum_started.elapsed().as_secs_f64() * 1000.0,
            out.len() - payload_start
        );
    }
    out[40..72].copy_from_slice(&checksum);
    out
}

/// Write snapshot bytes atomically. On Windows a mapped snapshot cannot always
/// be replaced while a reader holds it, so a failed rename falls back to a
/// generation file plus a pointer. Readers use [`latest_snapshot`].
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), SnapshotError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension(format!("tmp-{}", std::process::id()));
    {
        let mut file = File::create(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    match std::fs::rename(&temp, path) {
        Ok(()) => {
            let _ = std::fs::remove_file(pointer_path(path));
            Ok(())
        }
        Err(_) => {
            let generation = path.with_extension(format!(
                "{}.v2",
                bytes.len().wrapping_add(std::process::id() as usize)
            ));
            let _ = std::fs::rename(&temp, &generation);
            let pointer = pointer_path(path);
            std::fs::write(&pointer, generation.to_string_lossy().as_bytes())?;
            Ok(())
        }
    }
}

fn pointer_path(path: &Path) -> PathBuf {
    path.with_extension("current")
}

/// The snapshot a repository should read: the pointer's target when the primary
/// file was locked during a replacement, otherwise the primary file.
pub fn latest_snapshot(path: &Path) -> Option<PathBuf> {
    let pointer = pointer_path(path);
    if let Ok(text) = std::fs::read_to_string(&pointer) {
        let target = PathBuf::from(text.trim());
        if target.is_file() {
            return Some(target);
        }
    }
    path.is_file().then(|| path.to_path_buf())
}

/// Read the revision and merkle root from any snapshot header without fully
/// validating it. Used by the daemon to avoid reopening a snapshot that is
/// already current.
pub fn header_revision(path: &Path) -> Option<(u64, u64)> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() < 48 || bytes[..16] != MAGIC {
        return None;
    }
    Some((read_u64_at(&bytes, 24)?, read_u64_at(&bytes, 32)?))
}

fn has_uppercase(text: &str) -> bool {
    // Names are overwhelmingly ASCII. Non-ASCII case folding is handled by the
    // fallback scan in `resolve`, which is already O(V) and only reached when
    // an exact lookup misses.
    text.bytes().any(|byte| byte.is_ascii_uppercase())
}

/// Path-based provenance, shared by blast filtering and ranking.
pub fn provenance_for_path(path: &str) -> &'static str {
    let normalized = path.replace('\\', "/").to_ascii_lowercase();
    let file = normalized.rsplit('/').next().unwrap_or(&normalized);

    if normalized.contains("/fixtures/")
        || normalized.starts_with("fixtures/")
        || normalized.contains("/fixture/")
        || normalized.starts_with("fixture/")
    {
        return "fixture";
    }
    if normalized.contains("/vendor/")
        || normalized.starts_with("vendor/")
        || normalized.contains("/node_modules/")
        || normalized.contains("/third_party/")
    {
        return "vendor";
    }
    if normalized.contains("/generated/")
        || normalized.starts_with("generated/")
        || normalized.contains("_generated")
        || normalized.contains(".gen.")
        || normalized.contains("/bindings/")
        || normalized.contains("/dist/")
        || normalized.starts_with("dist/")
        || normalized.contains("/build/")
        || normalized.starts_with("build/")
        || normalized.contains("/out/")
        || normalized.starts_with("out/")
        || normalized.contains("/.next/")
        || normalized.starts_with(".next/")
        || normalized.contains("/.firebase/")
        || normalized.starts_with(".firebase/")
        || normalized.contains("/.turbo/")
        || normalized.contains("/.cache/")
        || normalized.contains("/.output/")
        || normalized.contains("/coverage/")
    {
        return "generated";
    }
    if normalized.contains("/examples/")
        || normalized.starts_with("examples/")
        || normalized.contains("/example/")
    {
        return "example";
    }
    if normalized.contains("/tooling/")
        || normalized.starts_with("tooling/")
        || normalized.starts_with("mcp/")
        || normalized.contains("/mcp/")
        || normalized.starts_with("scripts/")
        || normalized.contains("/scripts/")
        || normalized.starts_with("tools/")
        || normalized.contains("/tools/")
    {
        return "tooling";
    }
    if file.ends_with(".md")
        || file.ends_with(".markdown")
        || file.ends_with(".mdx")
        || file.ends_with(".pdf")
    {
        return "docs";
    }
    if normalized.starts_with("benchmarks/")
        || normalized.contains("/benchmarks/")
        || normalized.starts_with("benchmark/")
        || normalized.contains("/benchmark/")
    {
        return "benchmark";
    }
    if normalized.starts_with("tests/")
        || normalized.contains("/tests/")
        || normalized.starts_with("test/")
        || normalized.contains("/test/")
        || normalized.contains("/__tests__/")
        || normalized.starts_with("e2e/")
        || normalized.contains("/e2e/")
        || file.ends_with(".test.ts")
        || file.ends_with(".test.tsx")
        || file.ends_with(".test.js")
        || file.ends_with(".test.jsx")
        || file.ends_with(".spec.ts")
        || file.ends_with(".spec.tsx")
        || file.ends_with(".spec.js")
        || file.ends_with(".spec.jsx")
        || file == "tests.rs"
        || file.ends_with("_test.rs")
        || file.ends_with("_tests.rs")
    {
        return "test";
    }
    "production"
}

pub fn provenance_rank(provenance: &str) -> u8 {
    match provenance {
        "production" => 0,
        "docs" => 1,
        "example" | "tooling" => 2,
        "benchmark" | "test" => 3,
        "fixture" => 4,
        "generated" => 5,
        "vendor" => 6,
        _ => 7,
    }
}

fn kind_rank(kind: SymbolKind) -> u8 {
    match kind {
        SymbolKind::Struct
        | SymbolKind::Class
        | SymbolKind::Enum
        | SymbolKind::Trait
        | SymbolKind::Interface => 0,
        SymbolKind::Function | SymbolKind::Method => 1,
        SymbolKind::Constant | SymbolKind::TypeAlias | SymbolKind::Variable => 2,
        SymbolKind::Module => 4,
        _ => 3,
    }
}

impl Snapshot {
    /// Ranked candidates. Exact matches beat partial ones; provenance, kind,
    /// path, line and id break every remaining tie, in that order.
    pub fn resolve(&self, query: &str) -> Vec<SnapshotCandidate> {
        let raw = query
            .trim()
            .trim_matches(|ch| ch == '"' || ch == '\'')
            .to_string();
        if raw.is_empty() {
            return Vec::new();
        }
        if let Some(id) = raw.strip_prefix("id:") {
            if let Ok(id) = id.trim().parse::<u64>() {
                return self
                    .symbol(id)
                    .map(|symbol| vec![self.candidate(symbol, true)])
                    .unwrap_or_default();
            }
        }

        let mut wanted_file: Option<&str> = None;
        let mut wanted_line: Option<u32> = None;
        let mut wanted_name = raw.as_str();
        if let Some((left, right)) = raw.rsplit_once("::") {
            if left.contains('/') || left.contains('\\') {
                wanted_file = Some(left);
                wanted_name = right;
            }
        } else if let Some((left, right)) = raw.rsplit_once(':') {
            if let Ok(line) = right.parse::<u32>() {
                if left.contains('/') || left.contains('\\') || left.contains('.') {
                    wanted_file = Some(left);
                    wanted_line = Some(line);
                    wanted_name = "";
                }
            }
        }
        if wanted_file.is_none() && (raw.contains('/') || raw.contains('\\')) {
            wanted_file = Some(raw.as_str());
            wanted_name = "";
        }

        let mut matches: Vec<(bool, SymbolView<'_>)> = Vec::new();
        if wanted_file.is_some() || wanted_line.is_some() {
            let file = wanted_file.map(|file| file.replace('\\', "/"));
            for ordinal in 0..self.symbols {
                let Some(symbol) = self.symbol_at(ordinal as u32) else {
                    continue;
                };
                if let Some(file) = &file {
                    let normalized = symbol.path.replace('\\', "/");
                    if normalized != *file && !normalized.ends_with(&format!("/{file}")) {
                        continue;
                    }
                }
                if let Some(line) = wanted_line {
                    if line < symbol.start_line || line > symbol.end_line {
                        continue;
                    }
                }
                if !wanted_name.is_empty()
                    && symbol.name != wanted_name
                    && symbol.qualified_name != wanted_name
                    && !symbol.qualified_name.ends_with(&format!(".{wanted_name}"))
                    && !symbol.qualified_name.ends_with(&format!("::{wanted_name}"))
                {
                    continue;
                }
                matches.push((true, symbol));
            }
            return self.rank(matches);
        }

        let exact = self.exact_name_matches(wanted_name);
        if !exact.is_empty() {
            return self.rank(exact.into_iter().map(|view| (true, view)).collect());
        }

        let needle = wanted_name.to_lowercase();
        for ordinal in 0..self.symbols {
            let Some(symbol) = self.symbol_at(ordinal as u32) else {
                continue;
            };
            let name_lower = symbol.name.to_lowercase();
            let qualified_lower = symbol.qualified_name.to_lowercase();
            if name_lower.contains(&needle)
                || qualified_lower.contains(&needle)
                || qualified_lower.ends_with(&format!(".{needle}"))
                || qualified_lower.ends_with(&format!("::{needle}"))
            {
                matches.push((false, symbol));
            }
        }
        self.rank(matches)
    }

    fn exact_name_matches(&self, name: &str) -> Vec<SymbolView<'_>> {
        let lowered = name.to_lowercase();
        let mut ordinals: BTreeSet<u32> = BTreeSet::new();
        for (hash, field) in [(hash64(name), 0u8), (hash64(name), 1u8)] {
            self.collect_hash(hash, field, &mut ordinals);
        }
        // A case-insensitive exact hit is still an exact hit, but only after the
        // case-sensitive pass has had its chance.
        if ordinals.is_empty() && lowered != name {
            for (hash, field) in [(hash64(&lowered), 2u8), (hash64(&lowered), 3u8)] {
                self.collect_hash(hash, field, &mut ordinals);
            }
        }
        ordinals
            .into_iter()
            .filter_map(|ordinal| self.symbol_at(ordinal))
            .filter(|symbol| {
                symbol.name == name
                    || symbol.qualified_name == name
                    || symbol.name.to_lowercase() == lowered
                    || symbol.qualified_name.to_lowercase() == lowered
            })
            .collect()
    }

    fn collect_hash(&self, hash: u64, field: u8, out: &mut BTreeSet<u32>) {
        let Ok(index) = self.section(KIND_NAME_INDEX) else {
            return;
        };
        let hash32 = hash as u32;
        let count = index.len() / NAME_RECORD;
        let key_at = |at: usize| read_u64_at(index, at * NAME_RECORD);
        let mut low = 0usize;
        let mut high = count;
        while low < high {
            let mid = (low + high) / 2;
            let Some(key) = key_at(mid) else {
                return;
            };
            match (key >> 32) as u32 {
                found if found < hash32 => low = mid + 1,
                found if found > hash32 => high = mid,
                _ => high = mid,
            }
        }
        let mut cursor = low;
        while cursor < count {
            let Some(key) = key_at(cursor) else {
                return;
            };
            if (key >> 32) as u32 != hash32 {
                break;
            }
            let ordinal = ((key & 0xFFFF_FFFF) >> 3) as u32;
            let found_field = (key & 0x7) as u8;
            if found_field == field {
                out.insert(ordinal);
            }
            cursor += 1;
        }
    }

    fn rank(&self, mut matches: Vec<(bool, SymbolView<'_>)>) -> Vec<SnapshotCandidate> {
        matches.sort_by(|(a_exact, a), (b_exact, b)| {
            b_exact
                .cmp(a_exact)
                .then_with(|| {
                    provenance_rank(provenance_for_path(a.path))
                        .cmp(&provenance_rank(provenance_for_path(b.path)))
                })
                .then_with(|| kind_rank(a.kind).cmp(&kind_rank(b.kind)))
                .then_with(|| a.path.cmp(b.path))
                .then_with(|| a.start_line.cmp(&b.start_line))
                .then_with(|| a.id.cmp(&b.id))
        });
        matches.dedup_by(|(_, a), (_, b)| a.id == b.id);
        matches.truncate(20);
        let mut candidates: Vec<SnapshotCandidate> = matches
            .into_iter()
            .map(|(exact, view)| self.candidate(view, exact))
            .collect();
        if let Some(first) = candidates.first_mut() {
            first.recommended = true;
        }
        candidates
    }

    fn candidate(&self, symbol: SymbolView<'_>, exact: bool) -> SnapshotCandidate {
        SnapshotCandidate {
            id: symbol.id,
            ordinal: symbol.ordinal,
            name: symbol.name.to_string(),
            qualified_name: symbol.qualified_name.to_string(),
            file: symbol.path.to_string(),
            kind: symbol.kind.as_str().to_string(),
            start_line: symbol.start_line,
            provenance: provenance_for_path(symbol.path).to_string(),
            selector: format!("id:{}", symbol.id),
            recommended: false,
            exact,
        }
    }

    /// Reverse BFS over incoming edges, limited by depth. The root is not
    /// included in `nodes`; every other node carries its first witness.
    pub fn blast(&self, ordinal: u32, depth: usize, production_only: bool) -> BlastView {
        let mut view = BlastView {
            root: ordinal,
            nodes: Vec::new(),
            visited: 0,
            truncated: false,
        };
        if ordinal as usize >= self.symbols {
            return view;
        }
        let max_depth = depth.max(1);
        let mut seen = vec![false; self.symbols];
        seen[ordinal as usize] = true;
        let mut frontier = vec![ordinal];
        let mut visited = 1usize;

        for level in 1..=max_depth {
            let mut next = Vec::new();
            for node in frontier {
                let mut edges: Vec<EdgeRef> = self.callers(node).to_vec();
                edges.sort_by(|a, b| {
                    a.channel
                        .cmp(&b.channel)
                        .then_with(|| a.ordinal.cmp(&b.ordinal))
                });
                for edge in edges {
                    if seen[edge.ordinal as usize] {
                        continue;
                    }
                    if visited >= DEFAULT_VISITED_LIMIT {
                        view.truncated = true;
                        break;
                    }
                    if production_only {
                        let Some(symbol) = self.symbol_at(edge.ordinal) else {
                            continue;
                        };
                        if provenance_for_path(symbol.path) != "production" {
                            continue;
                        }
                    }
                    seen[edge.ordinal as usize] = true;
                    visited += 1;
                    next.push(edge.ordinal);
                    view.nodes.push(BlastNode {
                        ordinal: edge.ordinal,
                        depth: level as u32,
                        parent: node,
                        channel: edge.channel,
                        evidence: edge.evidence,
                        confidence: edge.confidence,
                    });
                }
                if view.truncated {
                    break;
                }
            }
            if view.truncated || next.is_empty() {
                break;
            }
            frontier = next;
        }
        view.visited = visited;
        view
    }

    /// Shortest path. Directed by default; undirected only on request.
    ///
    /// A verified path is directed and every hop carries resolved-symbol or
    /// span-attribution evidence at or above the confidence threshold. The
    /// heuristic mode relaxes both rules and marks the answer.
    pub fn path(&self, from: u32, to: u32, options: &PathOptions) -> PathView {
        let mut result = PathView {
            from,
            to,
            found: false,
            directed: options.directed,
            heuristic: options.heuristic,
            verified: false,
            confidence: 0.0,
            nodes: Vec::new(),
            hops: Vec::new(),
            tiers: Vec::new(),
            visited: 0,
            truncated: false,
        };
        if from as usize >= self.symbols || to as usize >= self.symbols {
            return result;
        }
        if from == to {
            result.found = true;
            result.verified = options.directed && !options.heuristic;
            result.confidence = 1.0;
            result.nodes = vec![from];
            return result;
        }

        // Sparse maps rather than `vec![false; V]`: a path between two nodes
        // usually touches tens of nodes, and zeroing 100k entries per query
        // was most of the latency. The visited limit still bounds the maps.
        let mut f_seen: HashSet<u32> = HashSet::new();
        let mut b_seen: HashSet<u32> = HashSet::new();
        let mut f_parent: HashMap<u32, Parent> = HashMap::new();
        let mut b_parent: HashMap<u32, Parent> = HashMap::new();
        f_seen.insert(from);
        b_seen.insert(to);
        let mut f_frontier = vec![from];
        let mut b_frontier = vec![to];
        let mut visited = 2usize;
        let mut meeting: Option<u32> = None;
        let limit = options.visited_limit.max(2);

        while !f_frontier.is_empty() && !b_frontier.is_empty() {
            let forward = f_frontier.len() <= b_frontier.len();
            let frontier = if forward {
                std::mem::take(&mut f_frontier)
            } else {
                std::mem::take(&mut b_frontier)
            };
            let mut next = Vec::new();
            for node in frontier {
                let adjacent = self.adjacent(node, options, forward);
                for (neighbor, hop) in adjacent {
                    let (seen, other, parent) = if forward {
                        (&mut f_seen, &b_seen, &mut f_parent)
                    } else {
                        (&mut b_seen, &f_seen, &mut b_parent)
                    };
                    if !seen.insert(neighbor) {
                        continue;
                    }
                    visited += 1;
                    parent.insert(
                        neighbor,
                        Parent {
                            neighbor: node,
                            hop,
                        },
                    );
                    if other.contains(&neighbor) {
                        meeting = Some(neighbor);
                        break;
                    }
                    next.push(neighbor);
                }
                if meeting.is_some() {
                    break;
                }
                if visited >= limit {
                    result.truncated = true;
                    break;
                }
            }
            if forward {
                f_frontier = next;
            } else {
                b_frontier = next;
            }
            if meeting.is_some() || result.truncated {
                break;
            }
        }

        let Some(meeting) = meeting else {
            result.visited = 0;
            return result;
        };

        let mut nodes_rev = vec![meeting];
        let mut hops_rev = Vec::new();
        let mut cursor = meeting;
        while cursor != from {
            let Some(parent) = f_parent.get(&cursor).copied() else {
                return result;
            };
            hops_rev.push(parent.hop);
            nodes_rev.push(parent.neighbor);
            cursor = parent.neighbor;
        }
        nodes_rev.reverse();
        hops_rev.reverse();

        let mut hops = hops_rev;
        let mut nodes = nodes_rev;
        let mut cursor = meeting;
        while cursor != to {
            let Some(parent) = b_parent.get(&cursor).copied() else {
                return result;
            };
            hops.push(parent.hop);
            nodes.push(parent.neighbor);
            cursor = parent.neighbor;
        }

        let min_confidence = hops.iter().map(|hop| hop.confidence).fold(1.0f64, f64::min);
        let mut tiers: BTreeMap<&'static str, usize> = BTreeMap::new();
        for hop in &hops {
            *tiers.entry(evidence_name(hop.evidence)).or_insert(0) += 1;
        }
        let verified = options.directed
            && !options.heuristic
            && hops.iter().all(|hop| {
                matches!(hop.evidence, EVIDENCE_RESOLVED | EVIDENCE_SPAN)
                    && hop.confidence >= options.min_confidence
            });

        result.found = true;
        result.verified = verified;
        result.confidence = min_confidence;
        result.visited = nodes.len();
        result.nodes = nodes;
        result.hops = hops;
        result.tiers = tiers
            .into_iter()
            .map(|(evidence, hops)| TierCount {
                evidence: evidence.to_string(),
                hops,
            })
            .collect();
        result
    }

    fn adjacent(&self, node: u32, options: &PathOptions, forward: bool) -> Vec<(u32, PathHop)> {
        let mut out = Vec::new();
        if options.directed {
            if forward {
                for edge in self.callees(node) {
                    if options.allows(edge.raw) {
                        out.push((
                            edge.ordinal,
                            PathHop {
                                from: node,
                                to: edge.ordinal,
                                channel: edge.channel,
                                evidence: edge.evidence,
                                confidence: edge.confidence,
                            },
                        ));
                    }
                }
            } else {
                for edge in self.callers(node) {
                    if options.allows(edge.raw) {
                        out.push((
                            edge.ordinal,
                            PathHop {
                                from: edge.ordinal,
                                to: node,
                                channel: edge.channel,
                                evidence: edge.evidence,
                                confidence: edge.confidence,
                            },
                        ));
                    }
                }
            }
        } else {
            for edge in self.callees(node) {
                if options.allows(edge.raw) {
                    out.push((
                        edge.ordinal,
                        PathHop {
                            from: node,
                            to: edge.ordinal,
                            channel: edge.channel,
                            evidence: edge.evidence,
                            confidence: edge.confidence,
                        },
                    ));
                }
            }
            for edge in self.callers(node) {
                if options.allows(edge.raw) {
                    out.push((
                        edge.ordinal,
                        PathHop {
                            from: edge.ordinal,
                            to: node,
                            channel: edge.channel,
                            evidence: edge.evidence,
                            confidence: edge.confidence,
                        },
                    ));
                }
            }
        }
        out.sort_by(|a, b| {
            (
                a.0,
                a.1.channel,
                a.1.evidence,
                (a.1.confidence * 255.0) as u8,
            )
                .cmp(&(
                    b.0,
                    b.1.channel,
                    b.1.evidence,
                    (b.1.confidence * 255.0) as u8,
                ))
        });
        out.dedup_by_key(|(ordinal, _)| *ordinal);
        out
    }
}

#[derive(Clone, Copy)]
struct Parent {
    neighbor: u32,
    hop: PathHop,
}

/// Compile the current store into a snapshot file.
pub fn compile_store(
    rows: &StoreRow,
    index_root: u64,
    communities: Option<&[u32]>,
    path: &Path,
) -> Result<CompileStats, SnapshotError> {
    let started = std::time::Instant::now();
    let bytes = compile(rows, index_root, communities);
    let (revision, _) = read_u64_at(&bytes, 24)
        .zip(read_u64_at(&bytes, 32))
        .ok_or(SnapshotError::BadLayout("compiled header"))?;
    write_atomic(path, &bytes)?;
    let mut checksum_bytes = [0u8; 32];
    checksum_bytes.copy_from_slice(&bytes[40..72]);
    let checksum = lower_hex(&checksum_bytes);
    Ok(CompileStats {
        path: path.to_string_lossy().to_string(),
        revision,
        index_root,
        files: rows.files.len(),
        symbols: rows.symbols.len(),
        edges: rows.edges.len(),
        bytes: bytes.len() as u64,
        compile_ms: started.elapsed().as_millis() as u64,
        checksum,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Store, StoreBatch};
    use vanta_core::{
        EntityId, Evidence, FileEntity, FileFingerprint, Revision, SymbolEntity, SymbolKind,
    };

    fn id(raw: u64) -> EntityId {
        EntityId::from_raw(raw)
    }

    fn rows() -> StoreRow {
        let mut file_a = FileEntity::new(id(100), "src/a.rs", "rust");
        file_a.fingerprint = FileFingerprint::new(1, 1);
        let mut file_b = FileEntity::new(id(101), "src/b.rs", "rust");
        file_b.fingerprint = FileFingerprint::new(2, 2);
        let mut file_test = FileEntity::new(id(102), "tests/a_test.rs", "rust");
        file_test.fingerprint = FileFingerprint::new(3, 3);

        let mut alpha = SymbolEntity::new(id(1), id(100), "alpha", SymbolKind::Function, 1, 5);
        alpha.qualified_name = "module.alpha".into();
        let mut beta = SymbolEntity::new(id(2), id(100), "beta", SymbolKind::Function, 7, 9);
        beta.qualified_name = "module.beta".into();
        let mut gamma = SymbolEntity::new(id(3), id(101), "Gamma", SymbolKind::Struct, 1, 20);
        gamma.qualified_name = "other.Gamma".into();
        let delta = SymbolEntity::new(id(4), id(102), "delta", SymbolKind::Function, 1, 3);

        StoreRow {
            files: vec![file_a, file_b, file_test],
            symbols: vec![alpha, beta, gamma, delta],
            edges: vec![
                vanta_core::Edge::new(
                    id(1),
                    id(2),
                    Channel::Callees,
                    Evidence::ResolvedSymbol { symbol: id(2) },
                    Revision::new(1),
                ),
                vanta_core::Edge::new(
                    id(2),
                    id(3),
                    Channel::Callees,
                    Evidence::ResolvedSymbol { symbol: id(3) },
                    Revision::new(1),
                ),
                vanta_core::Edge::new(
                    id(3),
                    id(4),
                    Channel::Callees,
                    Evidence::NameMatch {
                        text: "delta".into(),
                    },
                    Revision::new(1),
                ),
            ],
            revision: Revision::new(7),
        }
    }

    fn snapshot() -> Snapshot {
        Snapshot::open_bytes(compile(&rows(), 0xabc, None)).expect("valid snapshot")
    }

    #[test]
    fn header_round_trips_revision_and_root() {
        let snapshot = snapshot();
        assert_eq!(snapshot.revision(), 7);
        assert_eq!(snapshot.index_root(), 0xabc);
        assert_eq!(snapshot.symbol_count(), 4);
        assert_eq!(snapshot.edge_count(), 3);
        assert_eq!(snapshot.stats().edges, 3);
        assert_eq!(snapshot.stats().graph_edges, 3);
        assert_eq!(snapshot.checksum_algorithm_name(), "blake3-256");
        assert_eq!(snapshot.stats().checksum_algorithm, "blake3-256");
        assert_eq!(snapshot.compiler_version(), COMPILER_VERSION);
        assert_eq!(snapshot.checksum().len(), 64);
    }

    #[test]
    fn symbol_lookup_by_id_is_exact() {
        let snapshot = snapshot();
        let alpha = snapshot.symbol(1).expect("alpha");
        assert_eq!(alpha.name, "alpha");
        assert_eq!(alpha.qualified_name, "module.alpha");
        assert_eq!(alpha.path, "src/a.rs");
        assert_eq!(alpha.start_line, 1);
        assert_eq!(alpha.kind, SymbolKind::Function);
        assert!(snapshot.symbol(99).is_none());
    }

    #[test]
    fn resolve_prefers_exact_then_ranks_production_first() {
        let snapshot = snapshot();
        let exact = snapshot.resolve("alpha");
        assert_eq!(exact.len(), 1);
        assert_eq!(exact[0].id, 1);
        assert!(exact[0].exact);
        assert!(exact[0].recommended);

        let case = snapshot.resolve("gamma");
        assert_eq!(case.len(), 1);
        assert_eq!(case[0].id, 3);

        let partial = snapshot.resolve("amm");
        assert_eq!(partial.len(), 1);
        assert_eq!(partial[0].id, 3);
    }

    #[test]
    fn callers_and_callees_follow_the_stored_direction() {
        let snapshot = snapshot();
        let alpha_ordinal = snapshot.ordinal_of(1).expect("alpha");
        let beta_ordinal = snapshot.ordinal_of(2).expect("beta");
        let gamma_ordinal = snapshot.ordinal_of(3).expect("gamma");

        let alpha_callees = snapshot.callees(alpha_ordinal);
        assert_eq!(alpha_callees.len(), 1);
        assert_eq!(alpha_callees.get(0).expect("edge").ordinal, beta_ordinal);

        let beta_callers = snapshot.callers(beta_ordinal);
        assert_eq!(beta_callers.len(), 1);
        assert_eq!(beta_callers.get(0).expect("edge").ordinal, alpha_ordinal);

        let gamma_callers = snapshot.callers(gamma_ordinal);
        assert_eq!(gamma_callers.len(), 1);
        assert_eq!(gamma_callers.get(0).expect("edge").ordinal, beta_ordinal);
    }

    #[test]
    fn blast_reaches_transitive_callers_and_respects_depth() {
        let snapshot = snapshot();
        let gamma = snapshot.ordinal_of(3).expect("gamma");
        let view = snapshot.blast(gamma, 2, false);
        let depths: Vec<u32> = view.nodes.iter().map(|node| node.depth).collect();
        assert_eq!(depths, vec![1, 2]);
        assert_eq!(view.nodes[0].ordinal, snapshot.ordinal_of(2).expect("beta"));
        assert_eq!(
            view.nodes[1].ordinal,
            snapshot.ordinal_of(1).expect("alpha")
        );
    }

    #[test]
    fn verified_path_requires_directed_resolved_hops() {
        let snapshot = snapshot();
        let alpha = snapshot.ordinal_of(1).expect("alpha");
        let beta = snapshot.ordinal_of(2).expect("beta");
        let gamma = snapshot.ordinal_of(3).expect("gamma");

        let direct = snapshot.path(alpha, gamma, &PathOptions::directed());
        assert!(direct.found);
        assert!(direct.verified);
        assert_eq!(direct.confidence, 1.0);
        assert_eq!(direct.nodes, vec![alpha, beta, gamma]);
        assert_eq!(direct.hops.len(), 2);

        // A name-match hop is not proof, so the default path stops at beta.
        let delta = snapshot.ordinal_of(4).expect("delta");
        let strict = snapshot.path(alpha, delta, &PathOptions::directed());
        assert!(!strict.found);

        let heuristic = snapshot.path(alpha, delta, &PathOptions::heuristic());
        assert!(heuristic.found);
        assert!(heuristic.heuristic);
        assert!(!heuristic.verified);
        assert!(heuristic.confidence < VERIFIED_CONFIDENCE);

        // Reverse direction is not a directed path.
        let backwards = snapshot.path(gamma, alpha, &PathOptions::directed());
        assert!(!backwards.found);
        let undirected = snapshot.path(gamma, alpha, &PathOptions::undirected());
        assert!(undirected.found);
        assert!(!undirected.verified);
    }

    #[test]
    fn god_nodes_are_precomputed_by_total_degree() {
        let snapshot = snapshot();
        let nodes = snapshot.god_nodes(10);
        assert_eq!(nodes.len(), 4);
        let beta = snapshot.ordinal_of(2).expect("beta");
        assert_eq!(nodes[0], beta);
    }

    #[test]
    fn corruption_is_rejected_not_ignored() {
        let mut bytes = compile(&rows(), 1, None);
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        let error = Snapshot::open_bytes(bytes).expect_err("corruption must fail");
        assert!(matches!(
            error,
            SnapshotError::BadChecksum | SnapshotError::BadSection { .. }
        ));
    }

    #[test]
    fn a_stale_snapshot_is_rejected() {
        let snapshot = snapshot();
        let error = snapshot
            .ensure_current(8, 0xabc)
            .expect_err("revision moved");
        assert!(matches!(error, SnapshotError::Stale { .. }));
        snapshot.ensure_current(7, 0xabc).expect("current");
    }

    #[test]
    fn compile_is_deterministic() {
        let a = compile(&rows(), 42, None);
        let b = compile(&rows(), 42, None);
        assert_eq!(a, b);
    }

    #[test]
    fn the_differential_oracle_agrees_with_sqlite() {
        let mut store = Store::in_memory().expect("store");
        let source = rows();
        let batch = StoreBatch {
            files: source.files.clone(),
            symbols: source.symbols.clone(),
            edges: source.edges.clone(),
            revision: source.revision,
            ..StoreBatch::default()
        };
        store.apply(&batch).expect("apply rows");
        let loaded = store.load_graph().expect("load graph");
        let snapshot = Snapshot::open_bytes(compile(&loaded, 0, None)).expect("snapshot");

        // Every symbol by id.
        for symbol in &loaded.symbols {
            let view = snapshot.symbol(symbol.id.raw()).expect("symbol by id");
            assert_eq!(view.name, symbol.name);
            assert_eq!(view.qualified_name, symbol.qualified_name);
            assert_eq!(view.start_line, symbol.start_line);
            assert_eq!(view.end_line, symbol.end_line);
        }

        // Every directed edge appears exactly once on each side.
        let mut forward = 0usize;
        let mut reverse = 0usize;
        for symbol in &loaded.symbols {
            let ordinal = snapshot.ordinal_of(symbol.id.raw()).expect("ordinal");
            forward += snapshot.callees(ordinal).len();
            reverse += snapshot.callers(ordinal).len();
        }
        assert_eq!(forward, loaded.edges.len());
        assert_eq!(reverse, loaded.edges.len());

        // Naive two-hop reverse closure against snapshot blast.
        for root in &loaded.symbols {
            let root_ordinal = snapshot.ordinal_of(root.id.raw()).expect("root");
            let mut naive: BTreeSet<u64> = BTreeSet::new();
            let mut frontier: Vec<EntityId> = vec![root.id];
            for _ in 0..2 {
                let mut next = Vec::new();
                for node in frontier {
                    for edge in &loaded.edges {
                        if edge.target == node && edge.source != edge.target {
                            if naive.insert(edge.source.raw()) {
                                next.push(edge.source);
                            }
                        }
                    }
                }
                frontier = next;
            }
            let view = snapshot.blast(root_ordinal, 2, false);
            let snapshot_ids: BTreeSet<u64> = view
                .nodes
                .iter()
                .map(|node| snapshot.symbol_at(node.ordinal).expect("node").id)
                .collect();
            assert_eq!(naive, snapshot_ids, "blast disagrees for {}", root.name);
        }
    }

    #[test]
    fn binary_parse_does_not_panic_on_truncated_input() {
        let full = compile(&rows(), 0, None);
        for length in 0..full.len().min(200) {
            let _ = Snapshot::open_bytes(full[..length].to_vec());
        }
    }
}
