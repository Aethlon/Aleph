//! Multi-repository Git operation service & interactive commit graph layout engine.
//!
//! Uses `git2` for low-latency in-process repository inspection (status, branches,
//! commit graph revwalks, tree stats) and `crate::git::git_command` +
//! `credentials::configure_git_transport` for hooks/credentials-faithful mutations,
//! hunk patch application, worktrees, rebases, cherry-picks, reverts, and file/line history.

use std::collections::HashMap;
use std::path::Path;

use crate::scm::credentials::configure_git_transport;
use crate::scm::registry::detect_provider_from_remote;
use crate::scm::types::{
    ScmBranchComparison, ScmBranchItem, ScmCommitDetail, ScmCommitFileChange, ScmCommitGraphPage,
    ScmCommitNode, ScmDiffHunk, ScmDiffLine, ScmFileChange, ScmFileDiff, ScmFileHistoryEntry,
    ScmGraphEdge, ScmNavigationCounts, ScmRefBadge, ScmRemoteItem, ScmStashItem, ScmTagItem,
    ScmWorktreeItem,
};

pub fn relative_time(time_secs: i64) -> String {
    if time_secs <= 0 {
        return "unknown".to_string();
    }
    let now = chrono::Utc::now().timestamp();
    let diff = now - time_secs;
    if diff < 0 {
        "just now".to_string()
    } else if diff < 60 {
        "just now".to_string()
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86400 {
        format!("{}h ago", diff / 3600)
    } else if diff < 2_592_000 {
        format!("{}d ago", diff / 86400)
    } else if diff < 31_536_000 {
        format!("{}mo ago", diff / 2_592_000)
    } else {
        format!("{}y ago", diff / 31_536_000)
    }
}

fn primary_provider_hint(dir: &str) -> Option<(crate::scm::types::ScmProviderKind, String)> {
    let remotes = list_remotes(dir).ok()?;
    let primary = remotes
        .iter()
        .find(|r| r.name == "origin")
        .or_else(|| remotes.first())?;
    match (primary.provider_kind, primary.host.clone()) {
        (Some(pk), Some(host)) => Some((pk, host)),
        _ => None,
    }
}

pub fn extract_pr_number(message: &str) -> Option<u64> {
    if let Some(idx) = message.find("Merge pull request #") {
        let rest = &message[idx + "Merge pull request #".len()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse::<u64>() {
            return Some(n);
        }
    }
    if let Some(open) = message.rfind("(#") {
        let rest = &message[open + 2..];
        if let Some(close) = rest.find(')') {
            let inside = &rest[..close];
            if !inside.is_empty() && inside.chars().all(|c| c.is_ascii_digit()) {
                if let Ok(n) = inside.parse::<u64>() {
                    return Some(n);
                }
            }
        }
    }
    None
}

// ── Commit graph + deterministic lane layout ──────────────────────────────────

#[derive(Debug, Clone)]
pub struct RawCommitInput {
    pub sha: String,
    pub short_sha: String,
    pub summary: String,
    pub message: String,
    pub author: String,
    pub author_email: String,
    pub timestamp: i64,
    pub parents: Vec<String>,
    pub refs: Vec<ScmRefBadge>,
    pub is_head: bool,
}

/// Pure lane-assignment pass over a topologically sorted slice of commits.
/// Keeps first-parent history in its existing lane and opens/merges secondary
/// branch lanes cleanly with `ScmGraphEdge` coordinates.
pub fn assign_commit_lanes(raw: Vec<RawCommitInput>) -> Vec<ScmCommitNode> {
    let mut active_tips: Vec<Option<String>> = Vec::new();
    let mut active_colors: Vec<u8> = Vec::new();
    let mut next_color: u8 = 0;

    let mut out = Vec::with_capacity(raw.len());

    for item in raw {
        // 1. Find primary column expecting this commit SHA (first occurrence)
        let my_col_opt = active_tips
            .iter()
            .position(|slot| slot.as_deref() == Some(item.sha.as_str()));

        let my_col = match my_col_opt {
            Some(col) => col,
            None => {
                if let Some(free) = active_tips.iter().position(|s| s.is_none()) {
                    let c = next_color % 6;
                    next_color = next_color.wrapping_add(1);
                    active_tips[free] = Some(item.sha.clone());
                    active_colors[free] = c;
                    free
                } else {
                    let c = next_color % 6;
                    next_color = next_color.wrapping_add(1);
                    active_tips.push(Some(item.sha.clone()));
                    active_colors.push(c);
                    active_tips.len() - 1
                }
            }
        };

        let my_color = active_colors[my_col];

        // Any other columns that were also waiting on `item.sha` converge here (branch convergence)
        let mut edges = Vec::new();
        for (col, slot) in active_tips.iter_mut().enumerate() {
            if col != my_col && slot.as_deref() == Some(item.sha.as_str()) {
                edges.push(ScmGraphEdge {
                    from_col: col as u16,
                    to_col: my_col as u16,
                    is_merge: false,
                    color_index: active_colors[col],
                });
                *slot = None;
            }
        }

        // Advance active lanes to point toward parents
        if item.parents.is_empty() {
            active_tips[my_col] = None;
        } else {
            let first_parent = &item.parents[0];
            active_tips[my_col] = Some(first_parent.clone());
            edges.push(ScmGraphEdge {
                from_col: my_col as u16,
                to_col: my_col as u16,
                is_merge: false,
                color_index: my_color,
            });

            for parent in item.parents.iter().skip(1) {
                if let Some(existing_col) = active_tips
                    .iter()
                    .position(|s| s.as_deref() == Some(parent.as_str()))
                {
                    edges.push(ScmGraphEdge {
                        from_col: my_col as u16,
                        to_col: existing_col as u16,
                        is_merge: true,
                        color_index: active_colors[existing_col],
                    });
                } else if let Some(free) = active_tips.iter().position(|s| s.is_none()) {
                    let c = next_color % 6;
                    next_color = next_color.wrapping_add(1);
                    active_tips[free] = Some(parent.clone());
                    active_colors[free] = c;
                    edges.push(ScmGraphEdge {
                        from_col: my_col as u16,
                        to_col: free as u16,
                        is_merge: true,
                        color_index: c,
                    });
                } else {
                    let c = next_color % 6;
                    next_color = next_color.wrapping_add(1);
                    active_tips.push(Some(parent.clone()));
                    active_colors.push(c);
                    let new_col = active_tips.len() - 1;
                    edges.push(ScmGraphEdge {
                        from_col: my_col as u16,
                        to_col: new_col as u16,
                        is_merge: true,
                        color_index: c,
                    });
                }
            }
        }

        // Trim trailing empty slots
        while matches!(active_tips.last(), Some(None)) {
            active_tips.pop();
            active_colors.pop();
        }

        let active_lanes = active_tips.len().max(my_col + 1) as u16;
        let pr_number = extract_pr_number(&item.message);
        let rel = relative_time(item.timestamp);

        out.push(ScmCommitNode {
            sha: item.sha,
            short_sha: item.short_sha,
            summary: item.summary,
            message: item.message,
            author: item.author,
            author_email: item.author_email,
            timestamp: item.timestamp,
            relative_time: rel,
            parents: item.parents,
            lane: my_col as u16,
            color_index: my_color,
            active_lanes,
            edges,
            refs: item.refs,
            pr_number,
            is_head: item.is_head,
        });
    }

    out
}

fn build_ref_map(
    repo: &git2::Repository,
) -> (HashMap<git2::Oid, Vec<ScmRefBadge>>, Option<git2::Oid>) {
    let mut map: HashMap<git2::Oid, Vec<ScmRefBadge>> = HashMap::new();
    let head_oid = repo.head().ok().and_then(|h| h.target());
    let head_branch = repo
        .head()
        .ok()
        .filter(|h| h.is_branch())
        .and_then(|h| h.shorthand().map(str::to_string));

    if let Ok(refs) = repo.references() {
        for r in refs.flatten() {
            let Some(full_name) = r.name().map(str::to_string) else {
                continue;
            };
            let resolved = r.resolve().ok();
            let Some(oid) = r
                .target()
                .or_else(|| resolved.as_ref().and_then(|rr| rr.target()))
            else {
                continue;
            };
            let short = r.shorthand().unwrap_or("").to_string();
            if short.is_empty() || short.ends_with("/HEAD") {
                continue;
            }
            let (kind, lane_color) = if full_name.starts_with("refs/tags/") {
                ("tag".to_string(), 3)
            } else if full_name.starts_with("refs/remotes/") {
                ("remote".to_string(), 1)
            } else if head_branch.as_deref() == Some(short.as_str()) {
                ("head".to_string(), 0)
            } else {
                ("local".to_string(), 2)
            };
            map.entry(oid).or_default().push(ScmRefBadge {
                name: short,
                full_name,
                kind,
                lane_color,
            });
        }
    }

    for badges in map.values_mut() {
        badges.sort_by_key(|b| match b.kind.as_str() {
            "head" => 0,
            "local" => 1,
            "remote" => 2,
            _ => 3,
        });
    }

    (map, head_oid)
}

pub fn commit_graph(
    dir: &str,
    branch_filter: Option<&str>,
    search: Option<&str>,
    include_merges: bool,
    offset: usize,
    limit: usize,
) -> Result<ScmCommitGraphPage, String> {
    let repo = git2::Repository::discover(dir).map_err(|e| format!("Cannot open repo: {e}"))?;
    let (ref_map, head_oid) = build_ref_map(&repo);

    let mut walk = repo.revwalk().map_err(|e| e.to_string())?;
    walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::TIME)
        .map_err(|e| e.to_string())?;

    let scope = branch_filter
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "__all__");
    if let Some(target_ref) = scope {
        if let Ok(obj) = repo.revparse_single(target_ref) {
            walk.push(obj.id()).map_err(|e| e.to_string())?;
        } else {
            let _ = walk.push_head();
        }
    } else {
        let _ = walk.push_head();
        let _ = walk.push_glob("refs/heads/*");
        let _ = walk.push_glob("refs/remotes/*");
        let _ = walk.push_glob("refs/tags/*");
    }

    let query = search
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.to_ascii_lowercase());
    let target_len = offset + limit + 1;
    let max_scan = if query.is_some() {
        5000
    } else {
        (offset + limit + 40).max(200)
    };

    let mut collected = Vec::new();
    for oid in walk.flatten().take(max_scan) {
        let Ok(commit) = repo.find_commit(oid) else {
            continue;
        };
        let parent_count = commit.parent_count();
        if !include_merges && parent_count > 1 {
            continue;
        }
        let sha = oid.to_string();
        let short_sha: String = sha.chars().take(7).collect();
        let message = commit.message().unwrap_or("").trim().to_string();
        let summary = commit.summary().unwrap_or("").to_string();
        let author = commit.author().name().unwrap_or("Unknown").to_string();
        let author_email = commit.author().email().unwrap_or("").to_string();
        let refs = ref_map.get(&oid).cloned().unwrap_or_default();

        if let Some(ref q) = query {
            let matched = sha.to_ascii_lowercase().contains(q)
                || summary.to_ascii_lowercase().contains(q)
                || author.to_ascii_lowercase().contains(q)
                || refs.iter().any(|r| r.name.to_ascii_lowercase().contains(q));
            if !matched {
                continue;
            }
        }

        let parents = commit.parents().map(|p| p.id().to_string()).collect();
        collected.push(RawCommitInput {
            sha,
            short_sha,
            summary,
            message,
            author,
            author_email,
            timestamp: commit.time().seconds(),
            parents,
            refs,
            is_head: head_oid == Some(oid),
        });

        if query.is_none() && collected.len() >= target_len {
            break;
        }
    }

    let total = collected.len();
    let has_more = total > offset + limit;
    let lanes_computed = assign_commit_lanes(collected);
    let page_commits: Vec<ScmCommitNode> = lanes_computed
        .into_iter()
        .skip(offset)
        .take(limit)
        .collect();
    let next_cursor = if has_more {
        Some((offset + limit).to_string())
    } else {
        None
    };

    Ok(ScmCommitGraphPage {
        commits: page_commits,
        next_cursor,
        has_more,
    })
}

pub fn commit_detail(dir: &str, sha: &str) -> Result<ScmCommitDetail, String> {
    let repo = git2::Repository::discover(dir).map_err(|e| e.to_string())?;
    let oid = repo
        .revparse_single(sha)
        .and_then(|o| o.peel_to_commit())
        .map_err(|e| format!("Commit not found: {e}"))?
        .id();
    let commit = repo.find_commit(oid).map_err(|e| e.to_string())?;
    let (ref_map, _) = build_ref_map(&repo);

    let full_sha = oid.to_string();
    let short_sha: String = full_sha.chars().take(7).collect();
    let full_msg = commit.message().unwrap_or("").trim().to_string();
    let summary = commit.summary().unwrap_or("").to_string();
    let body = full_msg
        .strip_prefix(&summary)
        .unwrap_or("")
        .trim()
        .to_string();
    let author = commit.author().name().unwrap_or("Unknown").to_string();
    let author_email = commit.author().email().unwrap_or("").to_string();
    let timestamp = commit.time().seconds();
    let parents: Vec<String> = commit.parents().map(|p| p.id().to_string()).collect();

    let tree = commit.tree().map_err(|e| e.to_string())?;
    let parent_tree = if commit.parent_count() > 0 {
        commit.parent(0).ok().and_then(|p| p.tree().ok())
    } else {
        None
    };
    let diff = repo
        .diff_tree_to_tree(parent_tree.as_ref(), Some(&tree), None)
        .map_err(|e| e.to_string())?;

    let mut changed_files = Vec::new();
    let mut num_deltas = diff.deltas().len();
    if num_deltas > 400 {
        num_deltas = 400;
    }
    for i in 0..num_deltas {
        if let Some(delta) = diff.get_delta(i) {
            let status = match delta.status() {
                git2::Delta::Added => "A",
                git2::Delta::Deleted => "D",
                git2::Delta::Renamed => "R",
                _ => "M",
            }
            .to_string();
            let path = delta
                .new_file()
                .path()
                .or_else(|| delta.old_file().path())
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            let old_path = if delta.status() == git2::Delta::Renamed {
                delta
                    .old_file()
                    .path()
                    .map(|p| p.to_string_lossy().to_string())
            } else {
                None
            };
            let (mut adds, mut dels) = (0u32, 0u32);
            if let Ok(Some(patch)) = git2::Patch::from_diff(&diff, i) {
                let (_, a, d) = patch.line_stats().unwrap_or((0, 0, 0));
                adds = a as u32;
                dels = d as u32;
            }
            changed_files.push(ScmCommitFileChange {
                path,
                old_path,
                status,
                additions: adds,
                deletions: dels,
            });
        }
    }

    Ok(ScmCommitDetail {
        sha: full_sha,
        short_sha,
        summary,
        body,
        author,
        author_email,
        timestamp,
        relative_time: relative_time(timestamp),
        parents,
        refs: ref_map.get(&oid).cloned().unwrap_or_default(),
        changed_files,
        pr_number: extract_pr_number(&full_msg),
    })
}

pub fn commit_file_diff(dir: &str, sha: &str, file_path: &str) -> Result<String, String> {
    let out = crate::git::git_command(dir)
        .args(["show", "--format=", "--patch", sha, "--", file_path])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

// ── Working tree changes & hunk parsing ───────────────────────────────────────

pub fn list_changed_files(dir: &str) -> Result<Vec<ScmFileChange>, String> {
    let repo = git2::Repository::discover(dir).map_err(|e| e.to_string())?;
    let mut opts = git2::StatusOptions::new();
    opts.show(git2::StatusShow::IndexAndWorkdir)
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .renames_head_to_index(true)
        .renames_index_to_workdir(false);

    let statuses = repo.statuses(Some(&mut opts)).map_err(|e| e.to_string())?;

    // Compute per-file line stats in batch for unstaged & staged diffs
    let mut stats_map: HashMap<String, (u32, u32)> = HashMap::new();
    if let Ok(wt_diff) = repo.diff_index_to_workdir(None, None) {
        for idx in 0..wt_diff.deltas().len() {
            if let (Some(d), Ok(Some(p))) = (
                wt_diff.get_delta(idx),
                git2::Patch::from_diff(&wt_diff, idx),
            ) {
                if let Some(path) = d.new_file().path().or_else(|| d.old_file().path()) {
                    let (_, a, del) = p.line_stats().unwrap_or((0, 0, 0));
                    let entry = stats_map
                        .entry(path.to_string_lossy().to_string())
                        .or_insert((0, 0));
                    entry.0 += a as u32;
                    entry.1 += del as u32;
                }
            }
        }
    }
    let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
    if let Ok(idx_diff) = repo.diff_tree_to_index(head_tree.as_ref(), None, None) {
        for idx in 0..idx_diff.deltas().len() {
            if let (Some(d), Ok(Some(p))) = (
                idx_diff.get_delta(idx),
                git2::Patch::from_diff(&idx_diff, idx),
            ) {
                if let Some(path) = d.new_file().path().or_else(|| d.old_file().path()) {
                    let (_, a, del) = p.line_stats().unwrap_or((0, 0, 0));
                    let entry = stats_map
                        .entry(path.to_string_lossy().to_string())
                        .or_insert((0, 0));
                    entry.0 += a as u32;
                    entry.1 += del as u32;
                }
            }
        }
    }

    let mut files = Vec::new();
    for entry in statuses.iter() {
        let Some(path) = entry.path() else { continue };
        let st = entry.status();
        let conflicted = st.is_conflicted();
        let staged = st.intersects(
            git2::Status::INDEX_NEW
                | git2::Status::INDEX_MODIFIED
                | git2::Status::INDEX_DELETED
                | git2::Status::INDEX_RENAMED
                | git2::Status::INDEX_TYPECHANGE,
        );
        let untracked = st.is_wt_new();
        let unstaged = untracked
            || st.intersects(
                git2::Status::WT_MODIFIED
                    | git2::Status::WT_DELETED
                    | git2::Status::WT_RENAMED
                    | git2::Status::WT_TYPECHANGE,
            );

        let x = if conflicted {
            'U'
        } else if st.intersects(git2::Status::INDEX_NEW) {
            'A'
        } else if st.intersects(git2::Status::INDEX_MODIFIED) {
            'M'
        } else if st.intersects(git2::Status::INDEX_DELETED) {
            'D'
        } else if st.intersects(git2::Status::INDEX_RENAMED) {
            'R'
        } else {
            ' '
        };
        let y = if conflicted {
            'U'
        } else if untracked {
            '?'
        } else if st.intersects(git2::Status::WT_MODIFIED) {
            'M'
        } else if st.intersects(git2::Status::WT_DELETED) {
            'D'
        } else if st.intersects(git2::Status::WT_RENAMED) {
            'R'
        } else {
            ' '
        };

        let (additions, deletions) = stats_map.get(path).copied().unwrap_or((0, 0));
        files.push(ScmFileChange {
            path: path.to_string(),
            old_path: None,
            x,
            y,
            staged,
            unstaged,
            untracked,
            conflicted,
            additions,
            deletions,
        });
    }

    Ok(files)
}

/// Parse a unified diff text output for a single file into structured hunks with
/// standalone single-hunk patches suitable for `git apply --cached`.
pub fn parse_unified_diff_hunks(raw_patch_text: &str) -> (bool, Vec<ScmDiffHunk>) {
    let lines: Vec<&str> = raw_patch_text.lines().collect();
    let binary = lines.iter().any(|l| l.starts_with("Binary files "));
    if binary || lines.is_empty() {
        return (binary, vec![]);
    }

    let mut header_lines = Vec::new();
    let mut hunks = Vec::new();
    let mut i = 0;

    while i < lines.len() && !lines[i].starts_with("@@ ") {
        header_lines.push(lines[i]);
        i += 1;
    }
    let patch_header = header_lines.join("\n");

    let mut hunk_index = 0usize;
    while i < lines.len() {
        if let Some((old_start, old_lines, new_start, new_lines)) = parse_hunk_header(lines[i]) {
            let header = lines[i].to_string();
            i += 1;
            let mut hunk_raw_lines = vec![header.clone()];
            let mut diff_lines = Vec::new();
            let mut old_ln = old_start;
            let mut new_ln = new_start;

            while i < lines.len()
                && !lines[i].starts_with("@@ ")
                && !lines[i].starts_with("diff --git ")
            {
                let raw = lines[i];
                hunk_raw_lines.push(raw.to_string());
                if let Some(rest) = raw.strip_prefix('+') {
                    diff_lines.push(ScmDiffLine {
                        origin: "+".to_string(),
                        old_lineno: None,
                        new_lineno: Some(new_ln),
                        content: rest.to_string(),
                    });
                    new_ln += 1;
                } else if let Some(rest) = raw.strip_prefix('-') {
                    diff_lines.push(ScmDiffLine {
                        origin: "-".to_string(),
                        old_lineno: Some(old_ln),
                        new_lineno: None,
                        content: rest.to_string(),
                    });
                    old_ln += 1;
                } else if raw.starts_with("\\ No newline at end of file") {
                    diff_lines.push(ScmDiffLine {
                        origin: "\\".to_string(),
                        old_lineno: None,
                        new_lineno: None,
                        content: raw.to_string(),
                    });
                } else {
                    let rest = raw.strip_prefix(' ').unwrap_or(raw);
                    diff_lines.push(ScmDiffLine {
                        origin: " ".to_string(),
                        old_lineno: Some(old_ln),
                        new_lineno: Some(new_ln),
                        content: rest.to_string(),
                    });
                    old_ln += 1;
                    new_ln += 1;
                }
                i += 1;
            }

            let raw_patch = format!("{}\n{}\n", patch_header, hunk_raw_lines.join("\n"));
            hunks.push(ScmDiffHunk {
                index: hunk_index,
                header,
                old_start,
                old_lines,
                new_start,
                new_lines,
                raw_patch,
                lines: diff_lines,
            });
            hunk_index += 1;
        } else {
            i += 1;
        }
    }

    (binary, hunks)
}

fn parse_hunk_header(line: &str) -> Option<(u32, u32, u32, u32)> {
    let rest = line.strip_prefix("@@ ")?;
    let end = rest.find(" @@")?;
    let range_part = &rest[..end];
    let mut parts = range_part.split_whitespace();
    let old_part = parts.next()?.strip_prefix('-')?;
    let new_part = parts.next()?.strip_prefix('+')?;

    let parse_pair = |s: &str| -> (u32, u32) {
        if let Some((a, b)) = s.split_once(',') {
            (a.parse().unwrap_or(1), b.parse().unwrap_or(1))
        } else {
            (s.parse().unwrap_or(1), 1)
        }
    };
    let (os, ol) = parse_pair(old_part);
    let (ns, nl) = parse_pair(new_part);
    Some((os, ol, ns, nl))
}

pub fn file_diff_structured(dir: &str, path: &str) -> Result<ScmFileDiff, String> {
    let unstaged_out = crate::git::git_command(dir)
        .args(["diff", "--no-color", "-U3", "--", path])
        .output()
        .map_err(|e| e.to_string())?;
    let staged_out = crate::git::git_command(dir)
        .args(["diff", "--cached", "--no-color", "-U3", "--", path])
        .output()
        .map_err(|e| e.to_string())?;

    let unstaged_raw = String::from_utf8_lossy(&unstaged_out.stdout).to_string();
    let staged_raw = String::from_utf8_lossy(&staged_out.stdout).to_string();

    let (bin_u, unstaged_hunks) = parse_unified_diff_hunks(&unstaged_raw);
    let (bin_s, staged_hunks) = parse_unified_diff_hunks(&staged_raw);

    let full_path = Path::new(dir).join(path);
    let mut raw_unified = String::new();
    if !staged_raw.is_empty() {
        raw_unified.push_str(&staged_raw);
    }
    if !unstaged_raw.is_empty() {
        if !raw_unified.is_empty() {
            raw_unified.push('\n');
        }
        raw_unified.push_str(&unstaged_raw);
    }

    let mut is_new = staged_raw.contains("new file mode");
    let is_deleted =
        staged_raw.contains("deleted file mode") || unstaged_raw.contains("deleted file mode");

    // For untracked text files, synthesize a single clean preview hunk
    let mut final_unstaged = unstaged_hunks;
    if final_unstaged.is_empty() && staged_hunks.is_empty() && full_path.is_file() {
        is_new = true;
        if let Ok(bytes) = std::fs::read(&full_path) {
            if !bytes.contains(&0) {
                let text = String::from_utf8_lossy(&bytes);
                let lines: Vec<&str> = text.lines().take(500).collect();
                let count = lines.len() as u32;
                let diff_lines: Vec<ScmDiffLine> = lines
                    .iter()
                    .enumerate()
                    .map(|(idx, l)| ScmDiffLine {
                        origin: "+".to_string(),
                        old_lineno: None,
                        new_lineno: Some((idx + 1) as u32),
                        content: (*l).to_string(),
                    })
                    .collect();
                let raw_body: String = lines.iter().map(|l| format!("+{l}\n")).collect();
                let raw_patch = format!(
                    "diff --git a/{path} b/{path}\nnew file mode 100644\n--- /dev/null\n+++ b/{path}\n@@ -0,0 +1,{count} @@\n{raw_body}"
                );
                raw_unified = raw_patch.clone();
                final_unstaged.push(ScmDiffHunk {
                    index: 0,
                    header: format!("@@ -0,0 +1,{count} @@ (untracked)"),
                    old_start: 0,
                    old_lines: 0,
                    new_start: 1,
                    new_lines: count,
                    raw_patch,
                    lines: diff_lines,
                });
            }
        }
    }

    Ok(ScmFileDiff {
        path: path.to_string(),
        old_path: None,
        binary: bin_u || bin_s,
        is_new,
        is_deleted,
        staged_hunks,
        unstaged_hunks: final_unstaged,
        raw_unified,
    })
}

pub fn apply_hunk_patch(dir: &str, raw_patch: &str, mode: &str) -> Result<(), String> {
    let tmp = std::env::temp_dir().join(format!("haru_hunk_{}.patch", uuid::Uuid::new_v4()));
    std::fs::write(&tmp, raw_patch.as_bytes()).map_err(|e| e.to_string())?;
    let tmp_str = tmp.to_string_lossy().to_string();

    let mut args = vec!["apply"];
    match mode {
        "stage" => {
            args.push("--cached");
        }
        "unstage" => {
            args.push("--cached");
            args.push("-R");
        }
        "discard" => {
            args.push("-R");
        }
        other => {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("Unsupported hunk mode: {other}"));
        }
    }
    args.push(&tmp_str);

    let out = crate::git::git_command(dir)
        .args(&args)
        .output()
        .map_err(|e| e.to_string());
    let _ = std::fs::remove_file(&tmp);
    let out = out?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

// ── Staging, Commit, Remote Sync ──────────────────────────────────────────────

pub fn stage_file(dir: &str, path: &str) -> Result<(), String> {
    run_git_simple(dir, &["add", "--", path])
}

pub fn unstage_file(dir: &str, path: &str) -> Result<(), String> {
    let out = crate::git::git_command(dir)
        .args(["reset", "HEAD", "--", path])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    // Initial commit (no HEAD yet) fallback
    run_git_simple(dir, &["rm", "--cached", "--", path])
}

pub fn stage_all(dir: &str) -> Result<(), String> {
    run_git_simple(dir, &["add", "-A"])
}

pub fn unstage_all(dir: &str) -> Result<(), String> {
    let out = crate::git::git_command(dir)
        .args(["reset", "HEAD"])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        run_git_simple(dir, &["rm", "-r", "--cached", "."])
    }
}

pub fn discard_file(dir: &str, path: &str) -> Result<(), String> {
    let out = crate::git::git_command(dir)
        .args(["checkout", "--", path])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok(());
    }
    // If untracked, remove safely within repo root
    let target = Path::new(dir).join(path);
    if target.is_file() {
        std::fs::remove_file(&target).map_err(|e| e.to_string())?;
        return Ok(());
    }
    if target.is_dir() {
        std::fs::remove_dir_all(&target).map_err(|e| e.to_string())?;
        return Ok(());
    }
    Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
}

pub fn commit(dir: &str, message: &str, amend: bool) -> Result<String, String> {
    let msg = message.trim();
    if msg.is_empty() {
        return Err("Commit message cannot be empty.".to_string());
    }
    let mut args = vec!["commit"];
    if amend {
        args.push("--amend");
    }
    args.push("-m");
    args.push(msg);

    let out = crate::git::git_command(dir)
        .args(&args)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Err(if !stderr.is_empty() { stderr } else { stdout })
    }
}

pub fn fetch_remote(dir: &str, remote: Option<&str>) -> Result<String, String> {
    let hint = primary_provider_hint(dir);
    let hint_ref = hint.as_ref().map(|(p, h)| (*p, h.as_str()));
    let (mut cmd, _guard) = configure_git_transport(dir, hint_ref);
    cmd.args(["fetch", "--prune", "--tags"]);
    if let Some(r) = remote.filter(|s| !s.trim().is_empty()) {
        cmd.arg(r);
    } else {
        cmd.arg("--all");
    }
    let out = cmd.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Ok(if msg.is_empty() {
            "Fetched up to date.".to_string()
        } else {
            msg
        })
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn pull_remote(
    dir: &str,
    remote: Option<&str>,
    branch: Option<&str>,
    rebase: bool,
) -> Result<String, String> {
    let hint = primary_provider_hint(dir);
    let hint_ref = hint.as_ref().map(|(p, h)| (*p, h.as_str()));
    let (mut cmd, _guard) = configure_git_transport(dir, hint_ref);
    cmd.arg("pull");
    if rebase {
        cmd.arg("--rebase");
    }
    if let Some(r) = remote.filter(|s| !s.trim().is_empty()) {
        cmd.arg(r);
        if let Some(b) = branch.filter(|s| !s.trim().is_empty()) {
            cmd.arg(b);
        }
    }
    let out = cmd.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        let msg = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok(if msg.is_empty() {
            "Pull completed.".to_string()
        } else {
            msg
        })
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Err(if !stderr.is_empty() { stderr } else { stdout })
    }
}

pub fn push_remote(
    dir: &str,
    remote: Option<&str>,
    branch: Option<&str>,
    force_with_lease: bool,
    set_upstream: bool,
) -> Result<String, String> {
    let hint = primary_provider_hint(dir);
    let hint_ref = hint.as_ref().map(|(p, h)| (*p, h.as_str()));
    let (mut cmd, _guard) = configure_git_transport(dir, hint_ref);
    cmd.arg("push");
    if force_with_lease {
        cmd.arg("--force-with-lease");
    }
    if set_upstream {
        cmd.arg("-u");
    }
    let remote_name = remote.filter(|s| !s.trim().is_empty()).unwrap_or("origin");
    cmd.arg(remote_name);
    if let Some(b) = branch.filter(|s| !s.trim().is_empty()) {
        cmd.arg(b);
    }
    let out = cmd.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Ok(if msg.is_empty() {
            "Push succeeded.".to_string()
        } else {
            msg
        })
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

// ── Branches, Merge, Rebase, Cherry-pick, Revert ──────────────────────────────

pub fn list_branches(dir: &str) -> Result<Vec<ScmBranchItem>, String> {
    let repo = git2::Repository::discover(dir).map_err(|e| e.to_string())?;
    let mut items = Vec::new();

    for branch_type in [git2::BranchType::Local, git2::BranchType::Remote] {
        let Ok(branches) = repo.branches(Some(branch_type)) else {
            continue;
        };
        for entry in branches.flatten() {
            let (branch, _) = entry;
            let Ok(Some(name)) = branch.name() else {
                continue;
            };
            if name.ends_with("/HEAD") {
                continue;
            }
            let is_remote = branch_type == git2::BranchType::Remote;
            let is_current = !is_remote && branch.is_head();
            let full_name = branch.get().name().unwrap_or(name).to_string();
            let target_oid = branch.get().target();
            let target_sha = target_oid.map(|o| o.to_string()).unwrap_or_default();

            let (last_summary, last_time) = target_oid
                .and_then(|o| repo.find_commit(o).ok())
                .map(|c| (c.summary().unwrap_or("").to_string(), c.time().seconds()))
                .unwrap_or_default();

            let mut upstream = None;
            let mut ahead = 0u32;
            let mut behind = 0u32;
            if !is_remote {
                if let Ok(up) = branch.upstream() {
                    upstream = up.name().ok().flatten().map(str::to_string);
                    if let (Some(l_oid), Some(u_oid)) = (target_oid, up.get().target()) {
                        if let Ok((a, b)) = repo.graph_ahead_behind(l_oid, u_oid) {
                            ahead = a as u32;
                            behind = b as u32;
                        }
                    }
                }
            }

            items.push(ScmBranchItem {
                name: name.to_string(),
                full_name,
                is_current,
                is_remote,
                upstream,
                ahead,
                behind,
                target_sha,
                last_commit_summary: last_summary,
                last_commit_time: last_time,
            });
        }
    }

    items.sort_by(|a, b| {
        b.is_current
            .cmp(&a.is_current)
            .then_with(|| a.is_remote.cmp(&b.is_remote))
            .then_with(|| b.last_commit_time.cmp(&a.last_commit_time))
    });
    Ok(items)
}

pub fn create_branch(
    dir: &str,
    name: &str,
    from_ref: Option<&str>,
    checkout: bool,
) -> Result<(), String> {
    let target = from_ref.map(str::trim).filter(|s| !s.is_empty());
    let mut args = if checkout {
        vec!["checkout", "-b", name]
    } else {
        vec!["branch", name]
    };
    if let Some(base) = target {
        args.push(base);
    }
    run_git_simple(dir, &args)
}

pub fn checkout_ref(dir: &str, target: &str) -> Result<(), String> {
    run_git_simple(dir, &["checkout", target])
}

/// Check out a remote-tracking branch as a local branch. If the local branch
/// already exists it is checked out directly; otherwise a new local branch is
/// created tracking the remote branch (falling back to a plain local branch
/// when the remote has no tracking configuration).
pub fn checkout_remote_branch(
    dir: &str,
    remote_branch: &str,
    local_name: Option<&str>,
) -> Result<(), String> {
    let trimmed = remote_branch.trim();
    if trimmed.is_empty() {
        return Err("Remote branch name is required.".to_string());
    }
    let short = trimmed.strip_prefix("refs/remotes/").unwrap_or(trimmed);
    let (remote, branch_part) = short
        .split_once('/')
        .ok_or_else(|| format!("Remote branch must include a remote name: {trimmed}"))?;
    if remote.is_empty() || branch_part.is_empty() {
        return Err(format!("Invalid remote branch: {trimmed}"));
    }
    let local = local_name
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(branch_part)
        .to_string();

    let repo = git2::Repository::discover(dir).map_err(|e| e.to_string())?;
    if repo.find_branch(&local, git2::BranchType::Local).is_ok() {
        return checkout_ref(dir, &local);
    }

    match run_git_simple(dir, &["checkout", "-b", &local, "--track", short]) {
        Ok(()) => Ok(()),
        Err(track_error) => {
            run_git_simple(dir, &["checkout", "-b", &local, short]).map_err(|fallback_error| {
                if fallback_error.is_empty() {
                    track_error
                } else {
                    format!("{track_error}\n{fallback_error}")
                }
            })
        }
    }
}

pub fn delete_branch(dir: &str, name: &str, force: bool) -> Result<(), String> {
    run_git_simple(dir, &["branch", if force { "-D" } else { "-d" }, name])
}

pub fn rename_branch(dir: &str, old_name: &str, new_name: &str) -> Result<(), String> {
    run_git_simple(dir, &["branch", "-m", old_name, new_name])
}

pub fn merge_branch(dir: &str, branch: &str, no_ff: bool) -> Result<String, String> {
    let mut args = vec!["merge"];
    if no_ff {
        args.push("--no-ff");
    }
    args.push(branch);
    run_git_output(dir, &args)
}

pub fn rebase_branch(dir: &str, onto_branch: &str) -> Result<String, String> {
    run_git_output(dir, &["rebase", onto_branch])
}

pub fn cherry_pick(dir: &str, sha: &str) -> Result<String, String> {
    run_git_output(dir, &["cherry-pick", sha])
}

pub fn revert_commit(dir: &str, sha: &str) -> Result<String, String> {
    run_git_output(dir, &["revert", "--no-edit", sha])
}

pub fn abort_merge_or_rebase(dir: &str) -> Result<String, String> {
    let git_dir = Path::new(dir).join(".git");
    if git_dir.join("rebase-merge").exists() || git_dir.join("rebase-apply").exists() {
        return run_git_output(dir, &["rebase", "--abort"]);
    }
    if git_dir.join("CHERRY_PICK_HEAD").exists() {
        return run_git_output(dir, &["cherry-pick", "--abort"]);
    }
    if git_dir.join("REVERT_HEAD").exists() {
        return run_git_output(dir, &["revert", "--abort"]);
    }
    run_git_output(dir, &["merge", "--abort"])
}

// ── Stashes, Tags, Worktrees, Remotes ─────────────────────────────────────────

pub fn list_stashes(dir: &str) -> Result<Vec<ScmStashItem>, String> {
    let raw = crate::zed_git::stash::stash_list(dir)?;
    Ok(raw
        .into_iter()
        .map(|s| {
            let ref_name = format!("stash@{{{}}}", s.index);
            let sha = crate::git::git_command(dir)
                .args(["rev-parse", "--short", &ref_name])
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
            ScmStashItem {
                index: s.index,
                message: s.message,
                branch: s.branch,
                timestamp: s.timestamp,
                relative_time: relative_time(s.timestamp),
                sha,
            }
        })
        .collect())
}

pub fn stash_save(dir: &str, message: &str, include_untracked: bool) -> Result<(), String> {
    let mut args = vec!["stash", "push"];
    if include_untracked {
        args.push("-u");
    }
    if !message.trim().is_empty() {
        args.push("-m");
        args.push(message.trim());
    }
    run_git_simple(dir, &args)
}

pub fn stash_apply(dir: &str, index: usize) -> Result<(), String> {
    crate::zed_git::stash::stash_apply(dir, index)
}

pub fn stash_pop(dir: &str, index: usize) -> Result<(), String> {
    let ref_str = format!("stash@{{{index}}}");
    run_git_simple(dir, &["stash", "pop", &ref_str])
}

pub fn stash_drop(dir: &str, index: usize) -> Result<(), String> {
    crate::zed_git::stash::stash_drop(dir, index)
}

pub fn list_tags(dir: &str) -> Result<Vec<ScmTagItem>, String> {
    let out = crate::git::git_command(dir)
        .args([
            "for-each-ref",
            "--sort=-creatordate",
            "--format=%(refname:short)%09%(objectname:short)%09%(creatordate:unix)%09%(taggername)%09%(contents:subject)",
            "refs/tags",
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Ok(vec![]);
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut tags = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.is_empty() || cols[0].trim().is_empty() {
            continue;
        }
        let ts: i64 = cols.get(2).and_then(|s| s.parse().ok()).unwrap_or(0);
        let tagger = cols
            .get(3)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let msg = cols
            .get(4)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        tags.push(ScmTagItem {
            name: cols[0].to_string(),
            target_sha: cols.get(1).copied().unwrap_or("").to_string(),
            message: msg,
            tagger,
            timestamp: ts,
            relative_time: relative_time(ts),
        });
    }
    Ok(tags)
}

pub fn create_tag(
    dir: &str,
    name: &str,
    target: Option<&str>,
    message: Option<&str>,
) -> Result<(), String> {
    let mut args = vec!["tag"];
    if let Some(m) = message.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("-a");
        args.push(name);
        args.push("-m");
        args.push(m);
    } else {
        args.push(name);
    }
    if let Some(t) = target.map(str::trim).filter(|s| !s.is_empty()) {
        args.push(t);
    }
    run_git_simple(dir, &args)
}

pub fn delete_tag(dir: &str, name: &str) -> Result<(), String> {
    run_git_simple(dir, &["tag", "-d", name])
}

pub fn push_tag(dir: &str, remote: Option<&str>, name: &str) -> Result<String, String> {
    let hint = primary_provider_hint(dir);
    let hint_ref = hint.as_ref().map(|(p, h)| (*p, h.as_str()));
    let (mut cmd, _guard) = configure_git_transport(dir, hint_ref);
    let r = remote.filter(|s| !s.trim().is_empty()).unwrap_or("origin");
    cmd.args(["push", r, name]);
    let out = cmd.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(format!("Pushed tag {name} to {r}"))
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn list_worktrees(dir: &str) -> Result<Vec<ScmWorktreeItem>, String> {
    let out = crate::git::git_command(dir)
        .args(["worktree", "list", "--porcelain"])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Ok(vec![]);
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut items = Vec::new();
    let mut current: Option<ScmWorktreeItem> = None;

    for line in text.lines().chain(std::iter::once("")) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if let Some(item) = current.take() {
                items.push(item);
            }
            continue;
        }
        if let Some(path) = trimmed.strip_prefix("worktree ") {
            if let Some(prev) = current.take() {
                items.push(prev);
            }
            current = Some(ScmWorktreeItem {
                path: path.trim().to_string(),
                branch: None,
                head_sha: String::new(),
                is_main: items.is_empty(),
                locked: false,
                prunable: false,
            });
        } else if let Some(ref mut cur) = current {
            if let Some(sha) = trimmed.strip_prefix("HEAD ") {
                cur.head_sha = sha.chars().take(7).collect();
            } else if let Some(b) = trimmed.strip_prefix("branch ") {
                cur.branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
            } else if trimmed == "detached" {
                cur.branch = Some("(detached)".to_string());
            } else if trimmed.starts_with("locked") {
                cur.locked = true;
            } else if trimmed.starts_with("prunable") {
                cur.prunable = true;
            }
        }
    }

    Ok(items)
}

pub fn add_worktree(
    dir: &str,
    path: &str,
    branch: Option<&str>,
    create_branch: bool,
) -> Result<(), String> {
    let mut args = vec!["worktree", "add"];
    if create_branch {
        if let Some(b) = branch.filter(|s| !s.trim().is_empty()) {
            args.push("-b");
            args.push(b);
            args.push(path);
        } else {
            return Err(
                "Branch name required when creating a new branch for worktree.".to_string(),
            );
        }
    } else {
        args.push(path);
        if let Some(b) = branch.filter(|s| !s.trim().is_empty()) {
            args.push(b);
        }
    }
    run_git_simple(dir, &args)
}

pub fn remove_worktree(dir: &str, worktree_path: &str, force: bool) -> Result<(), String> {
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(worktree_path);
    run_git_simple(dir, &args)
}

pub fn prune_worktrees(dir: &str) -> Result<(), String> {
    run_git_simple(dir, &["worktree", "prune"])
}

pub fn list_remotes(dir: &str) -> Result<Vec<ScmRemoteItem>, String> {
    let raw = crate::zed_git::remote::fetch_remotes(dir)?;
    Ok(raw
        .into_iter()
        .map(|r| {
            let (pk, host, owner, repo) = detect_provider_from_remote(&r.fetch_url);
            ScmRemoteItem {
                name: r.name,
                fetch_url: r.fetch_url,
                push_url: r.url,
                provider_kind: pk,
                host,
                owner,
                repo,
            }
        })
        .collect())
}

pub fn add_remote(dir: &str, name: &str, url: &str) -> Result<(), String> {
    run_git_simple(dir, &["remote", "add", name, url])
}

pub fn remove_remote(dir: &str, name: &str) -> Result<(), String> {
    run_git_simple(dir, &["remote", "remove", name])
}

pub fn navigation_counts(dir: &str) -> Result<ScmNavigationCounts, String> {
    let repo = git2::Repository::discover(dir).map_err(|e| e.to_string())?;
    let branches = repo
        .branches(Some(git2::BranchType::Local))
        .map(|it| it.count())
        .unwrap_or(0);
    let tags = repo.tag_names(None).map(|t| t.len()).unwrap_or(0);
    let stashes = crate::zed_git::stash::stash_list(dir)
        .map(|v| v.len())
        .unwrap_or(0);
    let worktrees = list_worktrees(dir).map(|v| v.len()).unwrap_or(0);
    let remotes = repo.remotes().map(|r| r.len()).unwrap_or(0);
    Ok(ScmNavigationCounts {
        branches,
        stashes,
        tags,
        worktrees,
        remotes,
    })
}

// ── File / Line history, Previous Revision, Branch Comparison ─────────────────

fn normalize_rel_path(dir: &str, file_path: &str) -> String {
    let d = Path::new(dir);
    let f = Path::new(file_path);
    if f.is_absolute() {
        if let Ok(rel) = f.strip_prefix(d) {
            return rel.to_string_lossy().replace('\\', "/");
        }
    }
    file_path.replace('\\', "/")
}

pub fn file_history(
    dir: &str,
    file_path: &str,
    limit: usize,
) -> Result<Vec<ScmFileHistoryEntry>, String> {
    let rel = normalize_rel_path(dir, file_path);
    let max_n = limit.clamp(1, 200).to_string();
    let out = crate::git::git_command(dir)
        .args([
            "log",
            "--follow",
            "--no-color",
            "-n",
            &max_n,
            "--format=@@@HARU_COMMIT@@@%H%x09%h%x09%ct%x09%an%x09%ae%x09%s",
            "-p",
            "--",
            &rel,
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(parse_git_log_patch_entries(&String::from_utf8_lossy(
        &out.stdout,
    )))
}

pub fn line_history(
    dir: &str,
    file_path: &str,
    start_line: u32,
    end_line: u32,
    limit: usize,
) -> Result<Vec<ScmFileHistoryEntry>, String> {
    let rel = normalize_rel_path(dir, file_path);
    let max_n = limit.clamp(1, 100).to_string();
    let range_arg = format!(
        "{},{}:{}",
        start_line.max(1),
        end_line.max(start_line.max(1)),
        rel
    );
    let out = crate::git::git_command(dir)
        .args([
            "log",
            "--no-color",
            "-n",
            &max_n,
            "--format=@@@HARU_COMMIT@@@%H%x09%h%x09%ct%x09%an%x09%ae%x09%s",
            "-L",
            &range_arg,
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    Ok(parse_git_log_patch_entries(&String::from_utf8_lossy(
        &out.stdout,
    )))
}

fn parse_git_log_patch_entries(text: &str) -> Vec<ScmFileHistoryEntry> {
    let marker = "@@@HARU_COMMIT@@@";
    let mut entries = Vec::new();
    for chunk in text.split(marker) {
        let trimmed = chunk.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut lines = trimmed.lines();
        let Some(header) = lines.next() else { continue };
        let cols: Vec<&str> = header.split('\t').collect();
        if cols.len() < 6 {
            continue;
        }
        let sha = cols[0].to_string();
        let short_sha = cols[1].to_string();
        let ts: i64 = cols[2].parse().unwrap_or(0);
        let author = cols[3].to_string();
        let author_email = cols[4].to_string();
        let summary = cols[5..].join(" ");
        let patch_lines: Vec<&str> = lines.collect();
        let mut additions = 0u32;
        let mut deletions = 0u32;
        for pl in &patch_lines {
            if pl.starts_with('+') && !pl.starts_with("+++") {
                additions += 1;
            } else if pl.starts_with('-') && !pl.starts_with("---") {
                deletions += 1;
            }
        }
        entries.push(ScmFileHistoryEntry {
            sha,
            short_sha,
            summary,
            author,
            author_email,
            timestamp: ts,
            relative_time: relative_time(ts),
            additions,
            deletions,
            patch: patch_lines.join("\n"),
        });
    }
    entries
}

pub fn previous_revision_content(
    dir: &str,
    file_path: &str,
    target_rev: Option<&str>,
) -> Result<(String, String), String> {
    let rel = normalize_rel_path(dir, file_path);
    let rev = match target_rev.map(str::trim).filter(|s| !s.is_empty()) {
        Some(r) => r.to_string(),
        None => "HEAD~1".to_string(),
    };
    let spec = format!("{rev}:{rel}");
    let out = crate::git::git_command(dir)
        .args(["show", &spec])
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        return Ok((rev, String::from_utf8_lossy(&out.stdout).to_string()));
    }
    // Fallback to HEAD if HEAD~1 has no prior commit for this file
    let head_spec = format!("HEAD:{rel}");
    let head_out = crate::git::git_command(dir)
        .args(["show", &head_spec])
        .output()
        .map_err(|e| e.to_string())?;
    if head_out.status.success() {
        Ok((
            "HEAD".to_string(),
            String::from_utf8_lossy(&head_out.stdout).to_string(),
        ))
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

pub fn compare_branches(
    dir: &str,
    base_ref: &str,
    head_ref: &str,
) -> Result<ScmBranchComparison, String> {
    let range_dots = format!("{base_ref}...{head_ref}");
    let lr = crate::git::git_command(dir)
        .args(["rev-list", "--left-right", "--count", &range_dots])
        .output()
        .map_err(|e| e.to_string())?;
    let lr_text = String::from_utf8_lossy(&lr.stdout);
    let mut parts = lr_text.split_whitespace();
    let behind: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let ahead: u32 = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);

    let repo = git2::Repository::discover(dir).map_err(|e| e.to_string())?;
    let base_obj = repo.revparse_single(base_ref).map_err(|e| e.to_string())?;
    let head_obj = repo.revparse_single(head_ref).map_err(|e| e.to_string())?;
    let (ref_map, head_oid) = build_ref_map(&repo);

    let mut walk = repo.revwalk().map_err(|e| e.to_string())?;
    walk.push(head_obj.id()).map_err(|e| e.to_string())?;
    let _ = walk.hide(base_obj.id());
    let mut raw_commits = Vec::new();
    for oid in walk.flatten().take(200) {
        if let Ok(commit) = repo.find_commit(oid) {
            raw_commits.push(RawCommitInput {
                sha: oid.to_string(),
                short_sha: oid.to_string().chars().take(7).collect(),
                summary: commit.summary().unwrap_or("").to_string(),
                message: commit.message().unwrap_or("").trim().to_string(),
                author: commit.author().name().unwrap_or("Unknown").to_string(),
                author_email: commit.author().email().unwrap_or("").to_string(),
                timestamp: commit.time().seconds(),
                parents: commit.parents().map(|p| p.id().to_string()).collect(),
                refs: ref_map.get(&oid).cloned().unwrap_or_default(),
                is_head: head_oid == Some(oid),
            });
        }
    }
    let commits = assign_commit_lanes(raw_commits);

    let base_tree = base_obj.peel_to_tree().map_err(|e| e.to_string())?;
    let head_tree = head_obj.peel_to_tree().map_err(|e| e.to_string())?;
    let diff = repo
        .diff_tree_to_tree(Some(&base_tree), Some(&head_tree), None)
        .map_err(|e| e.to_string())?;
    let mut files = Vec::new();
    for i in 0..diff.deltas().len().min(400) {
        if let Some(d) = diff.get_delta(i) {
            let status = match d.status() {
                git2::Delta::Added => "A",
                git2::Delta::Deleted => "D",
                git2::Delta::Renamed => "R",
                _ => "M",
            }
            .to_string();
            let path = d
                .new_file()
                .path()
                .or_else(|| d.old_file().path())
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            let (mut adds, mut dels) = (0u32, 0u32);
            if let Ok(Some(patch)) = git2::Patch::from_diff(&diff, i) {
                let (_, a, del) = patch.line_stats().unwrap_or((0, 0, 0));
                adds = a as u32;
                dels = del as u32;
            }
            files.push(ScmCommitFileChange {
                path,
                old_path: None,
                status,
                additions: adds,
                deletions: dels,
            });
        }
    }

    Ok(ScmBranchComparison {
        base_ref: base_ref.to_string(),
        head_ref: head_ref.to_string(),
        ahead,
        behind,
        commits,
        files,
    })
}

fn run_git_simple(dir: &str, args: &[&str]) -> Result<(), String> {
    let out = crate::git::git_command(dir)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Err(if !stderr.is_empty() { stderr } else { stdout })
    }
}

fn run_git_output(dir: &str, args: &[&str]) -> Result<String, String> {
    let out = crate::git::git_command(dir)
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if out.status.success() {
        Ok(if !stdout.is_empty() { stdout } else { stderr })
    } else {
        Err(if !stderr.is_empty() { stderr } else { stdout })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_raw(sha: &str, parents: Vec<&str>) -> RawCommitInput {
        RawCommitInput {
            sha: sha.to_string(),
            short_sha: sha.chars().take(7).collect(),
            summary: format!("commit {sha}"),
            message: format!("commit {sha}"),
            author: "Dev".to_string(),
            author_email: "dev@example.com".to_string(),
            timestamp: 1_700_000_000,
            parents: parents.into_iter().map(str::to_string).collect(),
            refs: vec![],
            is_head: false,
        }
    }

    #[test]
    fn assign_commit_lanes_handles_merge_and_branch() {
        // DAG: m1 (merge of c2 + f1) -> c2 -> c1, f1 -> c1
        let input = vec![
            mk_raw("m1", vec!["c2", "f1"]),
            mk_raw("c2", vec!["c1"]),
            mk_raw("f1", vec!["c1"]),
            mk_raw("c1", vec![]),
        ];
        let nodes = assign_commit_lanes(input);
        assert_eq!(nodes.len(), 4);
        assert_eq!(nodes[0].lane, 0); // m1 on main lane 0
        assert!(nodes[0].edges.iter().any(|e| e.is_merge && e.to_col == 1));
        assert_eq!(nodes[1].lane, 0); // c2 continues lane 0
        assert_eq!(nodes[2].lane, 1); // f1 on branch lane 1
                                      // f1 points to c1 which is already expected by lane 0, or c1 reconciles
        assert_eq!(nodes[3].lane, 0);
    }

    #[test]
    fn parse_unified_diff_hunks_extracts_valid_raw_patches() {
        let sample = "\
diff --git a/src/main.rs b/src/main.rs
index 1111111..2222222 100644
--- a/src/main.rs
+++ b/src/main.rs
@@ -1,3 +1,4 @@
 fn main() {
+    println!(\"hi\");
     let x = 1;
 }
@@ -10,2 +11,2 @@
-let y = 2;
+let y = 3;
";
        let (binary, hunks) = parse_unified_diff_hunks(sample);
        assert!(!binary);
        assert_eq!(hunks.len(), 2);
        assert_eq!(hunks[0].new_start, 1);
        assert!(hunks[0]
            .raw_patch
            .contains("diff --git a/src/main.rs b/src/main.rs"));
        assert!(hunks[0].raw_patch.contains("+    println!(\"hi\");"));
        assert_eq!(hunks[1].old_start, 10);
        assert!(hunks[1].raw_patch.contains("-let y = 2;"));
    }

    #[test]
    fn extract_pr_number_parses_standard_formats() {
        assert_eq!(
            extract_pr_number("Merge pull request #42 from org/feat"),
            Some(42)
        );
        assert_eq!(
            extract_pr_number("feat(scm): add commit graph (#109)"),
            Some(109)
        );
        assert_eq!(extract_pr_number("regular commit message"), None);
    }
}
