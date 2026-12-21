//! Merge-conflict detection and resolution.
//!
//! HARU could merge before it could settle a merge: `git_merge_branch`,
//! `git_rebase_branch`, `git_cherry_pick` and `git_pull` all exist, and when one
//! of them stopped on a conflict the user was left holding a `<<<<<<<` file and
//! no way through. This module is that way through, and it is deliberately
//! literal about it:
//!
//! * The sides come from the INDEX, in git's own order — stage 1 is the common
//!   ancestor (`base`), stage 2 the current branch (`ours`), stage 3 the branch
//!   being merged in (`theirs`). Nothing here decides which side "wins";
//!   `ours`/`theirs` are only ever names for those two stages.
//! * The per-region sides are read out of the MARKERS in the working copy,
//!   because that text is what the user is looking at: ours is verbatim what
//!   sits between `<<<<<<<` and `=======`, theirs verbatim what sits between
//!   `=======` and `>>>>>>>`. An empty side stays empty.
//! * There is no merge algorithm here. `git merge-file --diff3` is asked to
//!   re-run *git's own* merge over the three stage blobs purely to recover the
//!   base side, and even that is attached only when the two runs line up
//!   exactly, one region to one region with identical sides. Otherwise
//!   `base_text` is null: an ancestor line that is nearly right is worse than no
//!   ancestor line at all.
//! * A path leaves the unmerged set only once the working copy holds no marker
//!   block at all, and it leaves through `git add` — git is asked, never
//!   assumed. A half-resolved file stays unmerged, keeps failing to commit, and
//!   keeps saying so.
//!
//! Plumbing: `git diff --name-only --diff-filter=U` for the unmerged paths,
//! `git ls-files -u` for the three stages, `git cat-file blob <oid>` for a
//! stage's bytes, `git add -- <path>` to record a finished resolution.
//! `git mergetool` is never involved — it is an interactive program and cannot
//! be driven from a UI — and neither is `git checkout --ours/--theirs`: the
//! blunt whole-file tool stays available to the user on the terminal, while here
//! the whole-file action is the per-region primitive applied N times.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::git::git_command;

// ── Wire types ────────────────────────────────────────────────────────────────

/// One of git's three index stages. The names are git's, not ours.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ConflictSide {
    /// Stage 1 — the common ancestor.
    Base,
    /// Stage 2 — the current branch.
    Ours,
    /// Stage 3 — the branch being merged in.
    Theirs,
}

/// How one region is settled: either of the two recorded sides, or text the user
/// wrote. There is deliberately no fourth option — nothing here may decide a
/// merge on the user's behalf.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ConflictChoice {
    Ours,
    Theirs,
    Text { text: String },
}

/// One `<<<<<<<` … `>>>>>>>` block, with 1-based inclusive line numbers that
/// address the working copy the editor has open.
#[derive(Clone, Debug, Serialize)]
pub struct ConflictRegion {
    /// 0-based position of the block in the working copy, as of this scan.
    pub index: usize,
    /// The `<<<<<<<` line.
    pub start_line: u32,
    /// The `>>>>>>>` line.
    pub end_line: u32,
    /// The `=======` line.
    pub separator_line: u32,
    /// The `|||||||` line, when the merge wrote the ancestor (diff3 style).
    pub base_line: Option<u32>,
    /// Ours, inclusive. `start > end` means the side is empty.
    pub ours_start_line: u32,
    pub ours_end_line: u32,
    /// Theirs, inclusive. `start > end` means the side is empty.
    pub theirs_start_line: u32,
    pub theirs_end_line: u32,
    /// What git wrote after `<<<<<<<` (usually `HEAD`).
    pub ours_label: String,
    /// What git wrote after `>>>>>>>` (usually the merged ref).
    pub theirs_label: String,
    /// Ours, verbatim, without a trailing newline.
    pub ours_text: String,
    /// Theirs, verbatim, without a trailing newline.
    pub theirs_text: String,
    /// The ancestor, when git's own re-run of the merge agrees with the markers
    /// on disk region for region. `null` means "not established", never "empty".
    pub base_text: Option<String>,
}

/// One unmerged path.
#[derive(Clone, Debug, Serialize)]
pub struct ConflictFile {
    /// Repo-relative, `/`-separated — the same shape `git ls-files -u` prints.
    pub path: String,
    pub regions: Vec<ConflictRegion>,
    /// Denormalised for the panel's badge; always `regions.len()`.
    pub region_count: usize,
    /// Blob oids of the stages git recorded for this path.
    pub base_oid: Option<String>,
    pub ours_oid: Option<String>,
    pub theirs_oid: Option<String>,
    /// No working copy at all (deleted on one side), so there is nothing to read
    /// or splice.
    pub missing_working_copy: bool,
    /// The working copy is not UTF-8 text, so there are no marker lines to find.
    pub binary: bool,
    /// Markers are present but do not close into whole blocks — hand-broken, or
    /// written by a merge driver we cannot read. Only a human can settle this.
    pub markers_unbalanced: bool,
}

/// Every unmerged path in the project, plus the total number of open regions.
#[derive(Clone, Debug, Serialize)]
pub struct ConflictReport {
    pub files: Vec<ConflictFile>,
    pub file_count: usize,
    pub region_count: usize,
}

impl ConflictReport {
    /// The report's entry for `path`, if the path is still unmerged.
    pub fn file(&self, path: &str) -> Option<&ConflictFile> {
        self.files.iter().find(|f| f.path == path)
    }
}

/// What one resolution actually did, judged by git after the write rather than
/// by the caller before it. `report` is the post-write truth for the WHOLE
/// project, so a UI never has to guess what is left.
#[derive(Clone, Debug, Serialize)]
pub struct ResolveOutcome {
    pub path: String,
    /// Marker blocks still in the working copy after the write.
    pub remaining_regions: usize,
    /// True only when git agrees the path has left the unmerged set.
    pub resolved: bool,
    pub report: ConflictReport,
}

// ── Marker parsing ───────────────────────────────────────────────────────────

const START_MARKER: &str = "<<<<<<<";
const BASE_MARKER: &str = "|||||||";
const SEPARATOR_MARKER: &str = "=======";
const END_MARKER: &str = ">>>>>>>";

/// The label git wrote after a marker (`<<<<<<< HEAD` → `HEAD`), or `None` when
/// the line is not that marker. The marker has to be the whole prefix: seven
/// `=` are the separator while a run of eight is prose, and `<<<<<<<` followed by
/// anything else is not a conflict marker either.
///
/// A trailing carriage return is ignored, because on a Windows checkout with
/// `core.autocrlf=true` — which is the default on this platform — a conflicted
/// working copy has `=======\r` on its separator lines, and matching only the
/// bare marker would report every conflict there as unreadable. The `\r` stays
/// on the line itself; it is only the marker comparison that skips it.
fn marker_label<'a>(line: &'a str, marker: &str) -> Option<&'a str> {
    let line = line.strip_suffix('\r').unwrap_or(line);
    let rest = line.strip_prefix(marker)?;
    if rest.is_empty() {
        Some("")
    } else {
        rest.strip_prefix(' ').map(str::trim)
    }
}

/// A closed conflict block, as lines rather than as wire line numbers.
struct ParsedBlock {
    start_line: u32,
    end_line: u32,
    separator_line: u32,
    base_line: Option<u32>,
    ours_label: String,
    theirs_label: String,
    ours: Vec<String>,
    theirs: Vec<String>,
    base: Option<Vec<String>>,
}

/// Every closed conflict block in `lines`, and whether the markers were balanced.
///
/// An unbalanced result is reported, never repaired: a block whose `=======` or
/// `>>>>>>>` is missing (or an extra `<<<<<<<` was typed into the middle of one)
/// is something only a human can settle, and guessing where it ends is exactly
/// the silent data loss this module exists to avoid.
fn parse_blocks(lines: &[String]) -> (Vec<ParsedBlock>, bool) {
    let mut blocks: Vec<ParsedBlock> = Vec::new();
    let mut balanced = true;
    let mut start = 0usize;

    while start < lines.len() {
        let Some(ours_label) = marker_label(&lines[start], START_MARKER) else {
            start += 1;
            continue;
        };

        // The separator closes OUR side. An end marker first means this block
        // never declared its sides at all — stop rather than borrow the next
        // block's separator, which would silently merge two regions into one.
        let mut separator = None;
        for (offset, line) in lines[(start + 1)..].iter().enumerate() {
            if marker_label(line, SEPARATOR_MARKER).is_some() {
                separator = Some(start + 1 + offset);
                break;
            }
            if marker_label(line, END_MARKER).is_some() {
                break;
            }
        }
        let Some(separator) = separator else {
            balanced = false;
            break;
        };

        // diff3 conflict style writes the ancestor between ours and the
        // separator; the default style has no such block.
        let base =
            ((start + 1)..separator).find(|&i| marker_label(&lines[i], BASE_MARKER).is_some());

        // …and the end marker closes theirs, with the same guard: a fresh `<<<<<<<`
        // first means the block after this separator was never terminated.
        let mut end = None;
        for (offset, line) in lines[(separator + 1)..].iter().enumerate() {
            if marker_label(line, END_MARKER).is_some() {
                end = Some(separator + 1 + offset);
                break;
            }
            if marker_label(line, START_MARKER).is_some() {
                break;
            }
        }
        let Some(end) = end else {
            balanced = false;
            break;
        };

        let ours_end = base.unwrap_or(separator);
        blocks.push(ParsedBlock {
            start_line: (start + 1) as u32,
            end_line: (end + 1) as u32,
            separator_line: (separator + 1) as u32,
            base_line: base.map(|i| (i + 1) as u32),
            ours_label: ours_label.to_string(),
            theirs_label: marker_label(&lines[end], END_MARKER)
                .unwrap_or_default()
                .to_string(),
            ours: lines[(start + 1)..ours_end].to_vec(),
            theirs: lines[(separator + 1)..end].to_vec(),
            base: base.map(|i| lines[(i + 1)..separator].to_vec()),
        });
        start = end + 1;
    }

    (blocks, balanced)
}

/// Split into lines without inventing a final empty line for a trailing
/// newline, and report that newline separately. Every splice in this module goes
/// through here, which is what keeps a resolution from rewriting line endings or
/// growing a phantom last line.
fn split_lines(text: &str) -> (Vec<String>, bool) {
    if text.is_empty() {
        return (Vec::new(), false);
    }
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    let final_newline = lines.last().is_some_and(String::is_empty);
    if final_newline {
        lines.pop();
    }
    (lines, final_newline)
}

fn join_lines(mut lines: Vec<String>, final_newline: bool) -> String {
    if final_newline {
        lines.push(String::new());
    }
    lines.join("\n")
}

/// Replace the inclusive 1-based line range `[start_line, end_line]` with
/// `replacement`. Out-of-range coordinates mean the file changed under the scan
/// that produced them, so this refuses instead of writing a plausible file.
fn splice(
    lines: &mut Vec<String>,
    start_line: u32,
    end_line: u32,
    replacement: Vec<String>,
) -> Result<(), String> {
    let start = start_line as usize - 1;
    let end = end_line as usize;
    if start_line == 0 || end_line < start_line || start >= lines.len() || end > lines.len() {
        return Err(
            "the conflict moved while it was being resolved — refresh and try again".to_string(),
        );
    }
    lines.splice(start..end, replacement);
    Ok(())
}

// ── Git plumbing ─────────────────────────────────────────────────────────────

fn git_bytes(dir: &str, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = git_command(dir)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(output.stdout)
}

fn git_status(dir: &str, args: &[&str]) -> Result<(), String> {
    let output = git_command(dir)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

fn repo_root(dir: &str) -> Result<PathBuf, String> {
    let root = crate::git::repo_root(Path::new(dir))
        .ok_or_else(|| format!("{} is not inside a git repository", dir))?;
    Ok(root)
}

/// The unmerged paths, straight from `git diff --name-only --diff-filter=U`.
/// `-z` keeps a path with a space or a quote in it intact, which is why this is
/// not parsed from the default newline-separated form.
fn unmerged_paths(dir: &str) -> Result<Vec<String>, String> {
    let stdout = git_bytes(dir, &["diff", "--name-only", "--diff-filter=U", "-z"])?;
    let mut paths = Vec::new();
    for raw in stdout.split(|b| *b == 0) {
        if raw.is_empty() {
            continue;
        }
        // A path git could not express as UTF-8 is refused rather than mangled:
        // a lossy path would stage or write the wrong file.
        let path = String::from_utf8(raw.to_vec()).map_err(|_| {
            "a conflicted path is not valid UTF-8 — resolve it from a terminal".to_string()
        })?;
        paths.push(path);
    }
    Ok(paths)
}

/// The blob oids git recorded per unmerged path, keyed by path then by stage.
fn index_stages(dir: &str) -> Result<BTreeMap<String, StageOids>, String> {
    let stdout = git_bytes(dir, &["ls-files", "-u", "-z"])?;
    let text = String::from_utf8(stdout).map_err(|_| {
        "the index is not valid UTF-8 — resolve conflicts from a terminal".to_string()
    })?;
    let mut stages: BTreeMap<String, StageOids> = BTreeMap::new();
    for record in text.split('\0') {
        if record.is_empty() {
            continue;
        }
        // `<mode> <oid> <stage>\t<path>`
        let Some((head, path)) = record.split_once('\t') else {
            continue;
        };
        let fields: Vec<&str> = head.split_whitespace().collect();
        if fields.len() < 3 {
            continue;
        }
        let oid = fields[1].to_string();
        let entry = stages.entry(path.to_string()).or_default();
        match fields[2] {
            "1" => entry.base = Some(oid),
            "2" => entry.ours = Some(oid),
            "3" => entry.theirs = Some(oid),
            _ => {}
        }
    }
    Ok(stages)
}

#[derive(Clone, Debug, Default)]
struct StageOids {
    base: Option<String>,
    ours: Option<String>,
    theirs: Option<String>,
}

fn blob_bytes(dir: &str, oid: &str) -> Result<Vec<u8>, String> {
    git_bytes(dir, &["cat-file", "blob", oid])
}

/// One stage blob, read in-process.
///
/// The scan runs on every git panel refresh and once per resolution, so this is
/// the read path libgit2 exists for (see `git::fast`): three `git cat-file`
/// spawns per conflicted path become three in-process blob lookups, and only
/// `git merge-file` below still costs a process.
fn stage_blob(repository: Option<&git2::Repository>, oid: &str) -> Option<Vec<u8>> {
    let parsed = git2::Oid::from_str(oid).ok()?;
    repository?
        .find_blob(parsed)
        .ok()
        .map(|blob| blob.content().to_vec())
}

// ── The base side, from git's own merge ──────────────────────────────────────

/// A unique scratch directory that deletes itself, so `git merge-file` can be
/// handed three real files without any of them outliving the call.
struct ScratchDir {
    path: PathBuf,
}

impl ScratchDir {
    fn new() -> Option<Self> {
        let path = std::env::temp_dir().join(format!("haru-conflict-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&path).ok()?;
        Some(Self { path })
    }

    fn write(&self, name: &str, bytes: &[u8]) -> Option<PathBuf> {
        let path = self.path.join(name);
        std::fs::write(&path, bytes).ok()?;
        Some(path)
    }

    fn as_dir(&self) -> Option<&str> {
        self.path.to_str()
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// The ancestor side of every region, or `None` when it cannot be established
/// without guessing.
///
/// The only way to get the ancestor of a region is to let git compute it, and
/// git only computes it as part of a merge. `git merge-file --diff3` re-runs
/// git's own three-way merge over the three stage blobs and prints the result
/// with the ancestor inline. That re-run is not always the merge that is sitting
/// in the working copy — `git merge` sizes its hunks differently from
/// `git merge-file`, and a custom merge driver or a hand-edited marker block
/// diverges further — so the two outputs are paired ONLY when they agree
/// exactly: same number of regions, and identical ours and theirs text in each.
/// Otherwise the ancestor is reported as unknown rather than guessed at.
fn base_sides(
    repository: Option<&git2::Repository>,
    oids: &StageOids,
    blocks: &[ParsedBlock],
) -> Option<Vec<String>> {
    if blocks.is_empty() {
        return None;
    }
    let (Some(base_oid), Some(ours_oid), Some(theirs_oid)) = (&oids.base, &oids.ours, &oids.theirs)
    else {
        // add/add conflicts have no ancestor at all.
        return None;
    };

    let scratch = ScratchDir::new()?;
    let ours = scratch.write("ours", &stage_blob(repository, ours_oid)?)?;
    let base = scratch.write("base", &stage_blob(repository, base_oid)?)?;
    let theirs = scratch.write("theirs", &stage_blob(repository, theirs_oid)?)?;

    let cwd = scratch.as_dir()?;
    let output = git_command(cwd)
        .args(["merge-file", "-p", "--diff3", "--"])
        .arg(&ours)
        .arg(&base)
        .arg(&theirs)
        .output()
        .ok()?;
    // A non-zero exit here is the NORMATIVE case: `git merge-file` exits with
    // the number of conflicts it found. Only an unusable exit (127 or higher) or
    // unreadable output means the ancestor is unknown.
    if output
        .status
        .code()
        .is_none_or(|conflicts| conflicts >= 128)
    {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let (merged, balanced) = parse_blocks(&split_lines(&text).0);
    if !balanced || merged.len() != blocks.len() {
        return None;
    }
    for (on_disk, remerged) in blocks.iter().zip(merged.iter()) {
        if on_disk.ours != remerged.ours || on_disk.theirs != remerged.theirs {
            return None;
        }
    }
    merged
        .into_iter()
        .map(|block| block.base.map(|lines| lines.join("\n")))
        .collect()
}

// ── Detection ────────────────────────────────────────────────────────────────

/// Describe one unmerged path: its regions with all three sides, and why there
/// may not be any.
fn describe_file(
    repository: Option<&git2::Repository>,
    root: &Path,
    path: &str,
    stages: &BTreeMap<String, StageOids>,
) -> ConflictFile {
    let oids = stages.get(path).cloned().unwrap_or_default();
    let absolute = root.join(path);

    let mut file = ConflictFile {
        path: path.to_string(),
        regions: Vec::new(),
        region_count: 0,
        base_oid: oids.base.clone(),
        ours_oid: oids.ours.clone(),
        theirs_oid: oids.theirs.clone(),
        missing_working_copy: false,
        binary: false,
        markers_unbalanced: false,
    };

    let bytes = match std::fs::read(&absolute) {
        Ok(bytes) => bytes,
        // No working copy: the path was deleted on one side, so there is nothing
        // to parse and nothing to splice. The whole-file action reads the stage
        // blob instead.
        Err(_) => {
            file.missing_working_copy = true;
            return file;
        }
    };

    if bytes.contains(&0) {
        file.binary = true;
        return file;
    }
    let Ok(text) = String::from_utf8(bytes) else {
        file.binary = true;
        return file;
    };

    let (lines, _) = split_lines(&text);
    let (blocks, balanced) = parse_blocks(&lines);
    file.markers_unbalanced = !balanced;
    let bases = base_sides(repository, &oids, &blocks);
    file.regions = blocks
        .iter()
        .enumerate()
        .map(|(index, block)| ConflictRegion {
            index,
            start_line: block.start_line,
            end_line: block.end_line,
            separator_line: block.separator_line,
            base_line: block.base_line,
            ours_start_line: block.start_line + 1,
            ours_end_line: block.base_line.unwrap_or(block.separator_line) - 1,
            theirs_start_line: block.separator_line + 1,
            theirs_end_line: block.end_line - 1,
            ours_label: block.ours_label.clone(),
            theirs_label: block.theirs_label.clone(),
            ours_text: block.ours.join("\n"),
            theirs_text: block.theirs.join("\n"),
            base_text: bases.as_ref().and_then(|all| all.get(index).cloned()),
        })
        .collect();
    file.region_count = file.regions.len();
    file
}

/// Every unmerged path in the project, with its conflict regions and all three
/// sides. A project with no conflicts in progress returns an empty report — that
/// is the answer to "is there anything to resolve", not an error.
pub fn scan(dir: &str) -> Result<ConflictReport, String> {
    let root = repo_root(dir)?;
    let stages = index_stages(dir)?;
    // Opened once for the whole scan, and optional: without it the ancestor side
    // is simply reported as unknown rather than the detection failing.
    let repository = git2::Repository::discover(dir).ok();
    let mut files: Vec<ConflictFile> = unmerged_paths(dir)?
        .iter()
        .map(|path| describe_file(repository.as_ref(), &root, path, &stages))
        .collect();
    files.sort_by(|left, right| left.path.cmp(&right.path));
    let region_count = files.iter().map(|file| file.region_count).sum();
    Ok(ConflictReport {
        file_count: files.len(),
        region_count,
        files,
    })
}

// ── Resolution ───────────────────────────────────────────────────────────────

/// Write one resolution into the working copy and then ask git what it thinks.
///
/// This is where the honesty lives: `git add` runs only when NO marker block is
/// left, so a file with one region resolved out of two stays unmerged, keeps
/// being reported by `scan`, and keeps refusing to be committed. `resolved` is
/// read back from the index afterwards, never from the caller's intent.
fn finish(dir: &str, path: &str, remaining_regions: usize) -> Result<ResolveOutcome, String> {
    let mut resolved = false;
    if remaining_regions == 0 {
        git_status(dir, &["add", "--", path])?;
        resolved = !unmerged_paths(dir)?.iter().any(|open| open == path);
    }
    let report = scan(dir)?;
    Ok(ResolveOutcome {
        path: path.to_string(),
        remaining_regions,
        resolved,
        report,
    })
}

/// The file's region list, refusing anything that is not a text conflict we can
/// splice without guessing.
fn conflicted_lines(root: &Path, path: &str) -> Result<(Vec<String>, bool), String> {
    let absolute = root.join(path);
    let bytes = std::fs::read(&absolute)
        .map_err(|e| format!("{} could not be read: {}", absolute.display(), e))?;
    if bytes.contains(&0) {
        return Err(format!(
            "{} is a binary file — there is nothing to splice",
            path
        ));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| format!("{} is not UTF-8 text — resolve it from a terminal", path))?;
    Ok(split_lines(&text))
}

fn refuse_unbalanced(path: &str, balanced: bool) -> Result<(), String> {
    if balanced {
        return Ok(());
    }
    Err(format!(
        "{} has conflict markers that do not close into whole blocks — fix them by hand in the editor, then resolve again",
        path
    ))
}

/// Settle ONE region of one path: take `ours`, take `theirs`, or write the given
/// text over the block. Nothing else in the file is touched, and the path only
/// leaves the unmerged set when this was the last open region.
pub fn resolve_region(
    dir: &str,
    path: &str,
    region: usize,
    choice: &ConflictChoice,
) -> Result<ResolveOutcome, String> {
    let report = scan(dir)?;
    let file = report
        .file(path)
        .ok_or_else(|| format!("{} is not conflicted", path))?
        .clone();
    if file.binary {
        return Err(format!(
            "{} is a binary file — pick a side from a terminal",
            path
        ));
    }
    if file.missing_working_copy {
        return Err(format!(
            "{} has no working copy — accept a whole side to settle it",
            path
        ));
    }

    let root = repo_root(dir)?;
    let (mut lines, final_newline) = conflicted_lines(&root, path)?;
    let (blocks, balanced) = parse_blocks(&lines);
    refuse_unbalanced(path, balanced)?;
    let block = blocks.get(region).ok_or_else(|| {
        format!(
            "conflict {} no longer exists in {} — {} region(s) are open",
            region,
            path,
            blocks.len()
        )
    })?;

    let replacement = match choice {
        ConflictChoice::Ours => block.ours.join("\n"),
        ConflictChoice::Theirs => block.theirs.join("\n"),
        ConflictChoice::Text { text } => text.clone(),
    };
    let (replacement_lines, _) = split_lines(&replacement);
    splice(
        &mut lines,
        block.start_line,
        block.end_line,
        replacement_lines,
    )?;
    write_lines(&root.join(path), &lines, final_newline)?;

    let (still_open, _) = parse_blocks(&lines);
    finish(dir, path, still_open.len())
}

/// The text one side of a block contributes.
fn side_text(block: &ParsedBlock, side: ConflictSide) -> Result<String, String> {
    let lines = match side {
        ConflictSide::Ours => &block.ours,
        ConflictSide::Theirs => &block.theirs,
        ConflictSide::Base => block
            .base
            .as_ref()
            .ok_or_else(|| "the ancestor of this conflict is not available".to_string())?,
    };
    Ok(lines.join("\n"))
}

/// Settle a WHOLE path by applying the per-region primitive to every region in
/// turn, re-reading the file between passes so the line numbers of the regions
/// still open are always current. It is the same write, the same checks and the
/// same "only stage it when nothing is left" rule as `resolve_region` — the
/// convenience is the loop, not a second, blunter mechanism.
pub fn resolve_file(dir: &str, path: &str, side: ConflictSide) -> Result<ResolveOutcome, String> {
    let report = scan(dir)?;
    let file = report
        .file(path)
        .ok_or_else(|| format!("{} is not conflicted", path))?
        .clone();
    if file.binary {
        return Err(format!(
            "{} is a binary file — pick a side from a terminal",
            path
        ));
    }
    if side == ConflictSide::Base {
        return Err(
            "a whole file cannot be resolved to the ancestor — pick ours or theirs".to_string(),
        );
    }

    let root = repo_root(dir)?;
    let absolute = root.join(path);
    let (mut lines, final_newline) = conflicted_lines(&root, path)?;
    let (mut blocks, balanced) = parse_blocks(&lines);
    refuse_unbalanced(path, balanced)?;

    if blocks.is_empty() {
        // The path is unmerged but holds no region to splice: a delete/modify or
        // both-deleted pair, or a merge driver that wrote no text. The answer is
        // the stage blob itself — the same bytes `git checkout --ours` would have
        // written, read rather than shelled out to — and a side git deleted is
        // honoured as a deletion.
        let oid = match side {
            ConflictSide::Ours => file.ours_oid.clone(),
            ConflictSide::Theirs => file.theirs_oid.clone(),
            ConflictSide::Base => None,
        };
        return match oid {
            Some(oid) => {
                let bytes = blob_bytes(dir, &oid)?;
                std::fs::write(&absolute, bytes).map_err(|e| e.to_string())?;
                finish(dir, path, 0)
            }
            None => {
                if absolute.exists() {
                    std::fs::remove_file(&absolute).map_err(|e| e.to_string())?;
                }
                finish(dir, path, 0)
            }
        };
    }

    // Every pass removes the first open region, so the region's own count plus a
    // little slack is a hard bound: a side whose text still contains a marker
    // block cannot make progress, and that has to surface as an error rather
    // than as an endless loop.
    let budget = blocks.len() + 8;
    for _ in 0..budget {
        let Some(block) = blocks.first() else { break };
        let replacement = side_text(block, side)?;
        let (replacement_lines, _) = split_lines(&replacement);
        let (start_line, end_line) = (block.start_line, block.end_line);
        splice(&mut lines, start_line, end_line, replacement_lines)?;
        let next = parse_blocks(&lines);
        blocks = next.0;
    }
    if !blocks.is_empty() {
        return Err(format!(
            "{} still has {} conflict region(s) after accepting — edit the file by hand",
            path,
            blocks.len()
        ));
    }

    write_lines(&absolute, &lines, final_newline)?;
    finish(dir, path, 0)
}

fn write_lines(absolute: &Path, lines: &[String], final_newline: bool) -> Result<(), String> {
    std::fs::write(absolute, join_lines(lines.to_vec(), final_newline))
        .map_err(|e| format!("{} could not be written: {}", absolute.display(), e))
}

// ── Tauri commands ───────────────────────────────────────────────────────────

/// The Tauri surface. Kept in its own module (like `zed_git::tauri_adapter`) so
/// `lib.rs` only has to name three entries in `generate_handler!`.
pub mod tauri_adapter {
    use super::{ConflictChoice, ConflictReport, ConflictSide, ResolveOutcome};
    use std::path::PathBuf;

    fn clean(dir: String) -> String {
        crate::shell::strip_unc_prefix(PathBuf::from(dir))
            .to_string_lossy()
            .to_string()
    }

    /// Every conflicted path in the project, with its regions and three sides.
    #[tauri::command]
    pub async fn git_conflicts(dir: String) -> Result<ConflictReport, String> {
        let dir = clean(dir);
        tauri::async_runtime::spawn_blocking(move || super::scan(&dir))
            .await
            .map_err(|e| format!("git_conflicts join failed: {}", e))?
    }

    /// Settle one region. `choice` is `{ kind: "ours" | "theirs" | "text", text? }`.
    #[tauri::command]
    pub async fn git_resolve_conflict_region(
        dir: String,
        path: String,
        region: usize,
        choice: ConflictChoice,
    ) -> Result<ResolveOutcome, String> {
        let dir = clean(dir);
        tauri::async_runtime::spawn_blocking(move || {
            super::resolve_region(&dir, &path, region, &choice)
        })
        .await
        .map_err(|e| format!("git_resolve_conflict_region join failed: {}", e))?
    }

    /// Accept one side for a whole path, region by region.
    #[tauri::command]
    pub async fn git_resolve_conflict_file(
        dir: String,
        path: String,
        side: ConflictSide,
    ) -> Result<ResolveOutcome, String> {
        let dir = clean(dir);
        tauri::async_runtime::spawn_blocking(move || super::resolve_file(&dir, &path, side))
            .await
            .map_err(|e| format!("git_resolve_conflict_file join failed: {}", e))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Wide enough that the two edits land in two separate hunks: git merges
    /// hunks that are within two context widths of each other, and a single
    /// block would hide the per-region behaviour these tests are about.
    const BASE_TEXT: &str = "l1\nl2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nl11\nl12\n";
    const OURS_TEXT: &str = "l1\nOURS2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nOURS11\nl12\n";
    const THEIRS_TEXT: &str = "l1\nTHEIRS2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nTHEIRS11\nl12\n";

    /// A real repository in a temporary directory, removed on drop.
    struct TempRepo {
        dir: PathBuf,
    }

    impl TempRepo {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "haru-conflict-test-{}-{}",
                tag,
                uuid::Uuid::new_v4()
            ));
            fs::create_dir_all(&dir).expect("temp repo directory");
            // Canonicalised because `git rev-parse --show-toplevel` resolves
            // symlinks (macOS `/tmp`), and the tests address files by repo path.
            let dir = fs::canonicalize(&dir).unwrap_or(dir);
            let repo = Self { dir };
            repo.git(&["init", "--quiet"]);
            repo.git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
            repo.git(&["config", "user.email", "haru@example.test"]);
            repo.git(&["config", "user.name", "Haru Test"]);
            // The assertions compare working-copy bytes against literals, so the
            // machine's checkout filters must not be in play.
            repo.git(&["config", "core.autocrlf", "false"]);
            repo.git(&["config", "commit.gpgsign", "false"]);
            repo
        }

        /// Run git in the repo. `allow_failure` is for the commands that are
        /// SUPPOSED to fail — a conflicting merge is the case under test.
        fn git_allow(&self, args: &[&str]) -> (bool, String) {
            let output = git_command(&self.dir.to_string_lossy())
                .args(args)
                .output()
                .expect("git runs");
            (
                output.status.success(),
                String::from_utf8_lossy(&output.stdout).to_string(),
            )
        }

        fn git(&self, args: &[&str]) -> String {
            let (ok, stdout) = self.git_allow(args);
            assert!(ok, "git {:?} failed in {}", args, self.dir.display());
            stdout
        }

        fn write(&self, name: &str, body: &str) {
            fs::write(self.dir.join(name), body).expect("write working file");
        }

        fn write_bytes(&self, name: &str, body: &[u8]) {
            fs::write(self.dir.join(name), body).expect("write working file");
        }

        fn read(&self, name: &str) -> String {
            fs::read_to_string(self.dir.join(name)).expect("read working file")
        }

        /// How many index stages the path still has. Three means git still holds
        /// it as unmerged; zero means it left the unmerged set.
        fn stages(&self, path: &str) -> usize {
            self.git(&["ls-files", "-u", "--", path])
                .lines()
                .filter(|line| !line.trim().is_empty())
                .count()
        }

        fn path(&self) -> String {
            self.dir.to_string_lossy().to_string()
        }

        /// Commit `body` as `f.txt`, on `main` and then on a `feature` branch, so
        /// the two sides disagree about lines 2 and 11.
        fn two_region_conflict(tag: &str) -> Self {
            let repo = TempRepo::new(tag);
            repo.write("f.txt", BASE_TEXT);
            repo.git(&["add", "f.txt"]);
            repo.git(&["commit", "-q", "-m", "base"]);
            repo.git(&["checkout", "-q", "-b", "feature"]);
            repo.write("f.txt", THEIRS_TEXT);
            repo.git(&["commit", "-q", "-am", "theirs"]);
            repo.git(&["checkout", "-q", "main"]);
            repo.write("f.txt", OURS_TEXT);
            repo.git(&["commit", "-q", "-am", "ours"]);
            let (merged, _) = repo.git_allow(&["merge", "feature"]);
            assert!(!merged, "the merge was supposed to conflict");
            repo
        }
    }

    impl Drop for TempRepo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn detects_the_path_with_every_region_and_all_three_sides() {
        let repo = TempRepo::two_region_conflict("detect");
        let dir = repo.path();

        let report = scan(&dir).expect("scan runs");
        assert_eq!(report.file_count, 1);
        assert_eq!(report.region_count, 2);

        let file = report.file("f.txt").expect("the path is reported");
        assert_eq!(file.regions.len(), 2);
        assert_eq!(file.region_count, 2);
        assert!(!file.binary);
        assert!(!file.missing_working_copy);
        assert!(!file.markers_unbalanced);
        assert!(file.base_oid.is_some() && file.ours_oid.is_some() && file.theirs_oid.is_some());

        // First block: lines 2..6 of the working copy, one line per side.
        let first = &file.regions[0];
        assert_eq!(first.index, 0);
        assert_eq!((first.start_line, first.end_line), (2, 6));
        assert_eq!(first.separator_line, 4);
        assert_eq!((first.ours_start_line, first.ours_end_line), (3, 3));
        assert_eq!((first.theirs_start_line, first.theirs_end_line), (5, 5));
        assert_eq!(first.ours_label, "HEAD");
        assert_eq!(first.theirs_label, "feature");
        assert_eq!(first.ours_text, "OURS2");
        assert_eq!(first.theirs_text, "THEIRS2");
        assert_eq!(first.base_text.as_deref(), Some("l2"));

        // Second block, after the eight untouched lines in between.
        let second = &file.regions[1];
        assert_eq!((second.start_line, second.end_line), (15, 19));
        assert_eq!(second.ours_text, "OURS11");
        assert_eq!(second.theirs_text, "THEIRS11");
        assert_eq!(second.base_text.as_deref(), Some("l11"));
    }

    #[test]
    fn accepting_ours_on_one_region_keeps_the_file_conflicted() {
        let repo = TempRepo::two_region_conflict("partial");
        let dir = repo.path();

        let outcome =
            resolve_region(&dir, "f.txt", 0, &ConflictChoice::Ours).expect("region resolves");
        assert!(
            !outcome.resolved,
            "a half-resolved file must stay conflicted"
        );
        assert_eq!(outcome.remaining_regions, 1);
        assert_eq!(outcome.report.region_count, 1);

        // Still three index stages: `git add` never ran on a half-resolved file.
        assert_eq!(repo.stages("f.txt"), 3);

        let file = outcome
            .report
            .file("f.txt")
            .expect("still listed as conflicted");
        assert_eq!(file.region_count, 1);
        assert_eq!(file.regions[0].ours_text, "OURS11");

        assert_eq!(
            repo.read("f.txt"),
            "l1\nOURS2\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\n\
             <<<<<<< HEAD\nOURS11\n=======\nTHEIRS11\n>>>>>>> feature\nl12\n"
        );
    }

    #[test]
    fn accepting_theirs_on_the_last_region_clears_the_path() {
        let repo = TempRepo::two_region_conflict("complete");
        let dir = repo.path();

        let first =
            resolve_region(&dir, "f.txt", 0, &ConflictChoice::Theirs).expect("region resolves");
        assert!(!first.resolved);
        assert_eq!(first.remaining_regions, 1);
        assert_eq!(repo.stages("f.txt"), 3);

        let second =
            resolve_region(&dir, "f.txt", 0, &ConflictChoice::Theirs).expect("region resolves");
        assert!(second.resolved, "the last region clears the path");
        assert_eq!(second.remaining_regions, 0);
        assert_eq!(second.report.file_count, 0);
        assert_eq!(second.report.region_count, 0);
        assert!(second.report.file("f.txt").is_none());
        assert_eq!(repo.stages("f.txt"), 0);
        assert_eq!(repo.read("f.txt"), THEIRS_TEXT);
    }

    #[test]
    fn a_region_can_be_settled_with_the_users_own_text() {
        let repo = TempRepo::two_region_conflict("manual");
        let dir = repo.path();

        resolve_region(
            &dir,
            "f.txt",
            0,
            &ConflictChoice::Text {
                text: "KEPT BOTH".to_string(),
            },
        )
        .expect("region resolves");
        let outcome = resolve_region(
            &dir,
            "f.txt",
            0,
            &ConflictChoice::Text {
                text: "and this one".to_string(),
            },
        )
        .expect("region resolves");

        assert!(outcome.resolved);
        assert_eq!(
            repo.read("f.txt"),
            "l1\nKEPT BOTH\nl3\nl4\nl5\nl6\nl7\nl8\nl9\nl10\nand this one\nl12\n"
        );
    }

    #[test]
    fn accepting_a_side_for_the_whole_file_applies_it_region_by_region() {
        let repo = TempRepo::two_region_conflict("accept-all-ours");
        let dir = repo.path();

        let outcome = resolve_file(&dir, "f.txt", ConflictSide::Ours).expect("file resolves");
        assert!(outcome.resolved);
        assert_eq!(outcome.remaining_regions, 0);
        assert_eq!(outcome.report.file_count, 0);
        assert_eq!(repo.stages("f.txt"), 0);
        assert_eq!(repo.read("f.txt"), OURS_TEXT);
    }

    #[test]
    fn accepting_theirs_for_the_whole_file_writes_the_incoming_side() {
        let repo = TempRepo::two_region_conflict("accept-all-theirs");
        let dir = repo.path();

        let outcome = resolve_file(&dir, "f.txt", ConflictSide::Theirs).expect("file resolves");
        assert!(outcome.resolved);
        assert_eq!(repo.read("f.txt"), THEIRS_TEXT);
    }

    #[test]
    fn the_whole_file_primitive_refuses_the_ancestor() {
        let repo = TempRepo::two_region_conflict("accept-all-base");
        let dir = repo.path();

        let error = resolve_file(&dir, "f.txt", ConflictSide::Base).expect_err("base is refused");
        assert!(
            error.contains("ours or theirs"),
            "unexpected error: {}",
            error
        );
    }

    #[test]
    fn a_clean_merge_reports_no_conflicts() {
        let repo = TempRepo::new("clean");
        repo.write("f.txt", BASE_TEXT);
        repo.git(&["add", "f.txt"]);
        repo.git(&["commit", "-q", "-m", "base"]);
        repo.git(&["checkout", "-q", "-b", "feature"]);
        // Touches a line the other side never touches, so the merge is clean.
        repo.write("f.txt", &BASE_TEXT.replace("l7", "FEATURE_L7"));
        repo.git(&["commit", "-q", "-am", "theirs"]);
        repo.git(&["checkout", "-q", "main"]);
        repo.write("f.txt", &BASE_TEXT.replace("l2", "OURS_L2"));
        repo.git(&["commit", "-q", "-am", "ours"]);

        let (merged, _) = repo.git_allow(&["merge", "feature"]);
        assert!(merged, "the merge was supposed to be clean");

        let report = scan(&repo.path()).expect("scan runs");
        assert_eq!(report.file_count, 0);
        assert_eq!(report.region_count, 0);
        assert!(report.files.is_empty());
    }

    #[test]
    fn markers_that_do_not_close_are_reported_rather_than_guessed() {
        let repo = TempRepo::two_region_conflict("unbalanced");
        let dir = repo.path();

        // Drop the closing marker of the first block — the state a half-finished
        // manual edit leaves behind.
        let broken = repo
            .read("f.txt")
            .lines()
            .filter(|line| *line != ">>>>>>> feature")
            .collect::<Vec<_>>()
            .join("\n");
        repo.write("f.txt", &(broken + "\n"));

        let report = scan(&dir).expect("scan runs");
        let file = report.file("f.txt").expect("still unmerged");
        assert!(
            file.markers_unbalanced,
            "the broken markers must be reported"
        );
        assert!(
            file.regions.is_empty(),
            "no block may be invented from a broken one"
        );

        let error = resolve_region(&dir, "f.txt", 0, &ConflictChoice::Ours).expect_err("refused");
        assert!(
            error.contains("do not close into whole blocks"),
            "unexpected error: {}",
            error
        );
        assert_eq!(repo.stages("f.txt"), 3, "a refused write stages nothing");
    }

    #[test]
    fn a_binary_conflict_has_no_regions_and_refuses_a_splice() {
        let repo = TempRepo::new("binary");
        repo.write_bytes("b.bin", b"\x00base\x00");
        repo.git(&["add", "b.bin"]);
        repo.git(&["commit", "-q", "-m", "base"]);
        repo.git(&["checkout", "-q", "-b", "feature"]);
        repo.write_bytes("b.bin", b"\x00theirs\x00");
        repo.git(&["commit", "-q", "-am", "theirs"]);
        repo.git(&["checkout", "-q", "main"]);
        repo.write_bytes("b.bin", b"\x00ours\x00");
        repo.git(&["commit", "-q", "-am", "ours"]);
        let (merged, _) = repo.git_allow(&["merge", "feature"]);
        assert!(!merged, "the merge was supposed to conflict");

        let dir = repo.path();
        let report = scan(&dir).expect("scan runs");
        let file = report.file("b.bin").expect("the path is reported");
        assert!(file.binary);
        assert!(file.regions.is_empty());

        let error = resolve_region(&dir, "b.bin", 0, &ConflictChoice::Ours).expect_err("refused");
        assert!(error.contains("binary"), "unexpected error: {}", error);
    }

    #[test]
    fn resolving_a_path_that_is_not_conflicted_is_an_error() {
        let repo = TempRepo::two_region_conflict("not-conflicted");
        let dir = repo.path();
        resolve_file(&dir, "f.txt", ConflictSide::Ours).expect("the first resolve works");

        let error = resolve_file(&dir, "f.txt", ConflictSide::Ours).expect_err("refused");
        assert!(
            error.contains("is not conflicted"),
            "unexpected error: {}",
            error
        );
    }

    #[test]
    fn an_out_of_range_region_is_an_error_not_a_wrong_write() {
        let repo = TempRepo::two_region_conflict("range");
        let dir = repo.path();
        let before = repo.read("f.txt");

        let error = resolve_region(&dir, "f.txt", 9, &ConflictChoice::Ours).expect_err("refused");
        assert!(
            error.contains("no longer exists"),
            "unexpected error: {}",
            error
        );
        assert_eq!(
            repo.read("f.txt"),
            before,
            "a refused resolve writes nothing"
        );
        assert_eq!(repo.stages("f.txt"), 3);
    }

    #[test]
    fn a_non_repository_is_reported_rather_than_scanned() {
        let dir = std::env::temp_dir().join(format!("haru-not-a-repo-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).expect("temp directory");
        let error = scan(&dir.to_string_lossy()).expect_err("refused");
        assert!(
            error.contains("not inside a git repository"),
            "unexpected error: {}",
            error
        );
        let _ = fs::remove_dir_all(&dir);
    }

    // ── Marker parsing, on the exact bytes git writes ─────────────────────────
    //
    // A Windows checkout with `core.autocrlf=true` — the platform default —
    // puts a `\r` on every marker line, including the bare `=======`. A parser
    // that matches the bare marker reports every conflict on such a checkout as
    // unreadable, so the line endings are pinned here rather than left to a
    // machine that happens to use LF.

    #[test]
    fn a_crlf_conflict_parses_and_resolves_without_changing_its_line_endings() {
        let text =
            "alpha\r\n<<<<<<< HEAD\r\nOURS\r\n=======\r\nTHEIRS\r\n>>>>>>> feature\r\nomega\r\n";
        let (mut lines, final_newline) = split_lines(text);
        let (blocks, balanced) = parse_blocks(&lines);
        assert!(balanced);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].ours_label, "HEAD");
        assert_eq!(blocks[0].theirs_label, "feature");
        assert_eq!(blocks[0].ours.join("\n"), "OURS\r");

        let (replacement, _) = split_lines(&blocks[0].theirs.join("\n"));
        splice(
            &mut lines,
            blocks[0].start_line,
            blocks[0].end_line,
            replacement,
        )
        .expect("the block splices");
        assert_eq!(
            join_lines(lines, final_newline),
            "alpha\r\nTHEIRS\r\nomega\r\n"
        );
    }

    #[test]
    fn a_diff3_block_exposes_its_ancestor() {
        let text = "alpha\n<<<<<<< HEAD\nOURS\n||||||| merged common ancestors\nBASE\n=======\nTHEIRS\n>>>>>>> feature\nomega\n";
        let (lines, _) = split_lines(text);
        let (blocks, balanced) = parse_blocks(&lines);
        assert!(balanced);
        assert_eq!(blocks.len(), 1);
        let block = &blocks[0];
        assert_eq!(block.base_line, Some(4));
        assert_eq!(block.ours.join("\n"), "OURS");
        assert_eq!(block.theirs.join("\n"), "THEIRS");
        assert_eq!(
            block.base.as_ref().map(|l| l.join("\n")).as_deref(),
            Some("BASE")
        );
    }

    #[test]
    fn an_empty_side_is_reported_as_an_empty_range() {
        let text = "alpha\n<<<<<<< HEAD\n=======\nTHEIRS\n>>>>>>> feature\nomega\n";
        let (lines, _) = split_lines(text);
        let (blocks, balanced) = parse_blocks(&lines);
        assert!(balanced);
        let block = &blocks[0];
        assert!(block.ours.is_empty(), "ours deleted its lines");
        // The wire range is derived in `describe_file`; an empty side comes out
        // as start > end, which is how the panel and the decorations skip it.
        let ours_start = block.start_line + 1;
        let ours_end = block.base_line.unwrap_or(block.separator_line) - 1;
        assert_eq!((ours_start, ours_end), (3, 2));
        assert_eq!((block.separator_line + 1, block.end_line - 1), (4, 4));
    }

    #[test]
    fn prose_that_only_looks_like_markers_is_not_a_conflict() {
        // Eight `=` is a markdown heading, six `<` is not a marker, and a bare
        // `|||||||` with no block above it is not one either.
        let text = "alpha\n========\n<<<<<<\n|||||||\nomega\n";
        let (lines, _) = split_lines(text);
        let (blocks, balanced) = parse_blocks(&lines);
        assert!(balanced, "prose must not read as a broken conflict");
        assert!(blocks.is_empty());
    }
}
