//! Trigram candidate pruning for literal search.
//!
//! The hot path is a sorted `u32` gram table and a flat posting array. The
//! on-disk cache is memory-mapped, so a query decodes only the posting lists it
//! intersects instead of materialising ~1.4M `u32`s per process.
//!
//! ## Soundness
//!
//! If a byte literal `L` (`|L| >= 3`) occurs at offset `o` in file `f`, every
//! trigram of `L` occurs in `f`, so `f` is in every posting list for those
//! trigrams. Intersecting any subset (a gram may be stop-listed) is still a
//! superset of true matches. Verification then runs the real matcher on the
//! candidate bytes, so pruning can cost time but never recall.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};
use std::io::Write;
use std::path::Path;

const MAGIC: &[u8; 5] = b"VTRG2";

/// A small, deterministic hasher for the 24-bit gram keys.
///
/// `std`'s SipHash is DoS-resistant and unnecessary here: the keys are dense
/// integers derived from a local corpus, not attacker-chosen strings. FxHash
/// cuts the build's hash cost enough that trigram extraction is a rounding
/// error next to tree-sitter parsing.
#[derive(Default)]
struct FxHasher {
    hash: u64,
}

impl FxHasher {
    #[inline]
    fn add(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
}

impl Hasher for FxHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for chunk in bytes.chunks(8) {
            let mut word = [0u8; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            self.add(u64::from_le_bytes(word));
        }
    }

    #[inline]
    fn write_u32(&mut self, value: u32) {
        self.add(value as u64);
    }

    #[inline]
    fn write_u64(&mut self, value: u64) {
        self.add(value);
    }

    #[inline]
    fn write_usize(&mut self, value: usize) {
        self.add(value as u64);
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }
}

type FastSet<T> = HashSet<T, BuildHasherDefault<FxHasher>>;
type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FxHasher>>;

pub const MIN_LITERAL: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Candidates {
    All,
    Files(Vec<u32>),
}

#[derive(Debug)]
enum Postings {
    Owned(Vec<u32>),
    Mapped(memmap2::Mmap),
}

impl Postings {
    fn slice(&self, base: usize, start: usize, end: usize) -> Vec<u32> {
        match self {
            Postings::Owned(values) => values[start..end].to_vec(),
            Postings::Mapped(map) => {
                let begin = base + start * 4;
                let stop = base + end * 4;
                map.get(begin..stop)
                    .unwrap_or_default()
                    .chunks_exact(4)
                    .map(|chunk| u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
                    .collect()
            }
        }
    }
}

#[derive(Debug)]
pub struct TrigramIndex {
    /// Sorted gram keys.
    keys: Vec<u32>,
    /// Offsets into the flat posting array, `keys.len() + 1` entries.
    offsets: Vec<u32>,
    postings: Postings,
    /// Byte offset of the posting array when mapped (0 for owned).
    posting_base: usize,
    stopped: HashSet<u32>,
    pub files: usize,
    pub grams: usize,
    pub entries: usize,
    pub bytes: usize,
}

impl TrigramIndex {
    pub fn build<I>(files: I, max_df_ratio: f64) -> Self
    where
        I: IntoIterator<Item = (u32, Vec<u8>)>,
    {
        let files: Vec<(u32, Vec<u8>)> = files.into_iter().collect();
        let count = files.len();
        let bytes: usize = files.iter().map(|(_, content)| content.len()).sum();

        // Extraction is embarrassingly parallel and the merge is one pass.
        // Eight lanes keeps the peak memory bounded while making the build a
        // small fraction of a tree-sitter parse.
        let workers = std::thread::available_parallelism()
            .map(|parallelism| parallelism.get())
            .unwrap_or(4)
            .clamp(1, 8)
            .min(count.max(1));
        let mut postings: FastMap<u32, Vec<u32>> = FastMap::default();

        if workers <= 1 || count < 8 {
            for (id, content) in &files {
                collect_grams(*id, content, &mut postings);
            }
        } else {
            let chunk = count.div_ceil(workers);
            let mut lanes: Vec<(usize, FastMap<u32, Vec<u32>>)> = Vec::new();
            std::thread::scope(|scope| {
                let mut handles = Vec::new();
                for (lane, slice) in files.chunks(chunk).enumerate() {
                    handles.push(scope.spawn(move || {
                        let mut local: FastMap<u32, Vec<u32>> = FastMap::default();
                        for (id, content) in slice {
                            collect_grams(*id, content, &mut local);
                        }
                        (lane, local)
                    }));
                }
                for handle in handles {
                    if let Ok(result) = handle.join() {
                        lanes.push(result);
                    }
                }
            });
            lanes.sort_by_key(|(lane, _)| *lane);
            for (_, local) in lanes {
                for (gram, mut list) in local {
                    postings.entry(gram).or_default().append(&mut list);
                }
            }
        }

        let max_df = ((count as f64 * max_df_ratio.clamp(0.0, 1.0)).ceil() as usize).max(1);
        let mut stopped = HashSet::new();
        let mut kept: Vec<(u32, Vec<u32>)> = Vec::new();
        let mut entries = 0usize;

        for (gram, mut list) in postings {
            if list.len() > max_df {
                stopped.insert(gram);
                continue;
            }
            list.sort_unstable();
            list.dedup();
            entries += list.len();
            kept.push((gram, list));
        }
        kept.sort_by_key(|(gram, _)| *gram);

        let mut keys = Vec::with_capacity(kept.len());
        let mut offsets = Vec::with_capacity(kept.len() + 1);
        let mut flat = Vec::with_capacity(entries);
        offsets.push(0);
        for (gram, list) in kept {
            keys.push(gram);
            flat.extend_from_slice(&list);
            offsets.push(flat.len() as u32);
        }

        TrigramIndex {
            files: count,
            grams: keys.len(),
            entries,
            bytes,
            keys,
            offsets,
            postings: Postings::Owned(flat),
            posting_base: 0,
            stopped,
        }
    }

    pub fn candidates(&self, literal: &[u8]) -> Candidates {
        if literal.len() < MIN_LITERAL || self.files == 0 {
            return Candidates::All;
        }
        let mut grams: Vec<u32> = {
            let mut seen = HashSet::new();
            literal
                .windows(MIN_LITERAL)
                .filter_map(|window| {
                    let gram =
                        (window[0] as u32) << 16 | (window[1] as u32) << 8 | window[2] as u32;
                    seen.insert(gram).then_some(gram)
                })
                .collect()
        };
        grams.sort_unstable();

        let mut lists: Vec<Vec<u32>> = Vec::new();
        for gram in grams {
            if self.stopped.contains(&gram) {
                continue;
            }
            let Ok(index) = self.keys.binary_search(&gram) else {
                return Candidates::Files(Vec::new());
            };
            let start = self.offsets[index] as usize;
            let end = self.offsets[index + 1] as usize;
            lists.push(self.postings.slice(self.posting_base, start, end));
        }
        if lists.is_empty() {
            return Candidates::All;
        }
        lists.sort_by_key(|list| list.len());

        let mut current = lists.remove(0);
        for list in lists {
            if current.is_empty() {
                break;
            }
            current = intersect_sorted(&current, &list);
        }
        Candidates::Files(current)
    }

    pub fn is_stopped(&self, gram: u32) -> bool {
        self.stopped.contains(&gram)
    }

    /// Write the cache. Header, stop list, sorted keys, offsets, flat postings.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let mut writer = std::io::BufWriter::new(std::fs::File::create(path)?);
        writer.write_all(MAGIC)?;
        writer.write_all(&(self.files as u32).to_le_bytes())?;
        writer.write_all(&(self.grams as u32).to_le_bytes())?;
        writer.write_all(&(self.entries as u32).to_le_bytes())?;
        writer.write_all(&(self.bytes as u64).to_le_bytes())?;

        let mut stopped: Vec<u32> = self.stopped.iter().copied().collect();
        stopped.sort_unstable();
        writer.write_all(&(stopped.len() as u32).to_le_bytes())?;
        for gram in stopped {
            writer.write_all(&gram.to_le_bytes())?;
        }
        for key in &self.keys {
            writer.write_all(&key.to_le_bytes())?;
        }
        for offset in &self.offsets {
            writer.write_all(&offset.to_le_bytes())?;
        }
        match &self.postings {
            Postings::Owned(values) => {
                for value in values {
                    writer.write_all(&value.to_le_bytes())?;
                }
            }
            Postings::Mapped(map) => {
                writer.write_all(&map[self.posting_base..])?;
            }
        }
        writer.flush()
    }

    /// Memory-map an existing cache; only the gram table is parsed.
    pub fn load(path: &Path) -> std::io::Result<Self> {
        let file = std::fs::File::open(path)?;
        // Safety: the cache is an immutable artefact; readers never mutate it.
        let map = unsafe { memmap2::Mmap::map(&file)? };
        let bytes = map.as_ref();
        let mut cursor = 0usize;
        let take = |cursor: &mut usize, len: usize| -> std::io::Result<&[u8]> {
            let end = cursor.checked_add(len).ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, "trigram cache overflow")
            })?;
            if end > bytes.len() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "trigram cache truncated",
                ));
            }
            let slice = &bytes[*cursor..end];
            *cursor = end;
            Ok(slice)
        };
        let read_u32 = |cursor: &mut usize| -> std::io::Result<u32> {
            let slice = take(cursor, 4)?;
            Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
        };

        let magic = take(&mut cursor, 5)?;
        if magic != MAGIC {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "trigram cache magic mismatch",
            ));
        }
        let files = read_u32(&mut cursor)? as usize;
        let gram_count = read_u32(&mut cursor)? as usize;
        let entries = read_u32(&mut cursor)? as usize;
        let raw = take(&mut cursor, 8)?;
        let source_bytes = u64::from_le_bytes([
            raw[0], raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7],
        ]) as usize;

        let stopped_count = read_u32(&mut cursor)? as usize;
        let mut stopped = HashSet::with_capacity(stopped_count);
        for _ in 0..stopped_count {
            stopped.insert(read_u32(&mut cursor)?);
        }
        let mut keys = Vec::with_capacity(gram_count);
        for _ in 0..gram_count {
            keys.push(read_u32(&mut cursor)?);
        }
        let mut offsets = Vec::with_capacity(gram_count + 1);
        for _ in 0..=gram_count {
            offsets.push(read_u32(&mut cursor)?);
        }
        let posting_base = cursor;

        Ok(TrigramIndex {
            keys,
            offsets,
            postings: Postings::Mapped(map),
            posting_base,
            stopped,
            files,
            grams: gram_count,
            entries,
            bytes: source_bytes,
        })
    }
}

fn collect_grams(id: u32, content: &[u8], postings: &mut FastMap<u32, Vec<u32>>) {
    if content.len() < MIN_LITERAL {
        return;
    }
    // Cap the preallocation: a single generated 100 MB file should not ask
    // for a 25M-entry set before it has proven it needs one.
    let capacity = (content.len() / 4 + 16).min(1 << 20);
    let mut seen: FastSet<u32> =
        FastSet::with_capacity_and_hasher(capacity, BuildHasherDefault::default());
    for window in content.windows(MIN_LITERAL) {
        let gram = (window[0] as u32) << 16 | (window[1] as u32) << 8 | window[2] as u32;
        if seen.insert(gram) {
            postings.entry(gram).or_default().push(id);
        }
    }
}

fn intersect_sorted(a: &[u32], b: &[u32]) -> Vec<u32> {
    let mut out = Vec::with_capacity(a.len().min(b.len()));
    let (mut i, mut j) = (0usize, 0usize);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                out.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gram(text: &[u8]) -> u32 {
        (text[0] as u32) << 16 | (text[1] as u32) << 8 | text[2] as u32
    }

    #[test]
    fn candidates_are_a_superset_of_the_true_files() {
        let files = vec![
            (1u32, b"alpha build_from_json omega".to_vec()),
            (2u32, b"beta build_cache omega".to_vec()),
            (3u32, b"gamma detect_incremental".to_vec()),
        ];
        let index = TrigramIndex::build(files, 0.9);
        let Candidates::Files(candidates) = index.candidates(b"build_from_json") else {
            panic!("an indexed literal must prune");
        };
        assert_eq!(candidates, vec![1]);
        assert!(!candidates.contains(&3));
    }

    #[test]
    fn a_short_literal_scans_everything() {
        let index = TrigramIndex::build(vec![(1, b"abc".to_vec())], 0.9);
        assert_eq!(index.candidates(b"ab"), Candidates::All);
    }

    #[test]
    fn a_stop_listed_gram_falls_back_instead_of_missing() {
        let files = vec![
            (1u32, b"the quick brown fox".to_vec()),
            (2u32, b"the lazy dog".to_vec()),
            (3u32, b"the quick blue fox".to_vec()),
        ];
        let index = TrigramIndex::build(files, 0.6);
        assert!(index.is_stopped(gram(b"the")));
        let Candidates::Files(candidates) = index.candidates(b"the quick") else {
            panic!("the remaining grams should still prune");
        };
        assert!(candidates.contains(&1));
        assert!(candidates.contains(&3));
    }

    #[test]
    fn a_gram_that_does_not_exist_yields_no_candidates() {
        let index = TrigramIndex::build(vec![(1, b"abcdef".to_vec())], 0.9);
        assert_eq!(index.candidates(b"zzzz"), Candidates::Files(Vec::new()));
    }

    #[test]
    fn postings_never_exceed_source_bytes() {
        let files: Vec<(u32, Vec<u8>)> = (0..50)
            .map(|i| {
                (
                    i,
                    format!("file {i} build_from_json {}", "x".repeat(i as usize)).into_bytes(),
                )
            })
            .collect();
        let index = TrigramIndex::build(files, 0.25);
        assert!(index.entries <= index.bytes);
    }

    #[test]
    fn a_mapped_cache_carries_the_same_candidates_as_the_built_index() {
        let files = vec![
            (0u32, b"alpha build_from_json".to_vec()),
            (1u32, b"beta detect_incremental".to_vec()),
        ];
        let index = TrigramIndex::build(files, 0.9);
        let dir = std::env::temp_dir().join(format!("vanta-trigram-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("index.bin");
        index.save(&path).expect("save");
        let loaded = TrigramIndex::load(&path).expect("load");
        assert_eq!(
            loaded.candidates(b"build_from_json"),
            index.candidates(b"build_from_json")
        );
        assert_eq!(
            loaded.candidates(b"detect_incremental"),
            index.candidates(b"detect_incremental")
        );
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }
}
