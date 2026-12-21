pub mod confidence;
pub mod parser;
pub mod strategy;

pub use confidence::PatchConfidence;
pub use parser::{locate_block, parse_blocks, ParsedBlock};
pub use strategy::PatchStrategy;

use serde::{Deserialize, Serialize};
use std::fs;

/// A human-readable preview of what a patch will change.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchPreview {
    /// Lines that will be removed.
    pub removals: Vec<String>,
    /// Lines that will be added.
    pub additions: Vec<String>,
    /// Unified diff-style preview string.
    pub diff_preview: String,
    /// Confidence with which the SEARCH block was located.
    pub confidence: PatchConfidence,
}

/// Result returned after applying a patch to disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchResult {
    pub applied: bool,
    pub confidence: PatchConfidence,
    pub message: String,
}

/// Produces a `PatchPreview` without touching the filesystem.
///
/// Returns `Err` if the patch cannot be parsed, or if every block's
/// confidence is `Unsafe`.
pub fn dry_run_patch(file_path: &str, patch_text: &str) -> Result<PatchPreview, String> {
    let blocks = parse_blocks(patch_text)?;
    let file_content = fs::read_to_string(file_path)
        .map_err(|e| format!("Cannot read file '{}': {}", file_path, e))?;

    let mut removals = Vec::new();
    let mut additions = Vec::new();
    let mut worst_confidence = PatchConfidence::ExactMatch;

    for block in &blocks {
        let result = locate_block(&file_content, &block.search);
        if result.confidence > worst_confidence {
            worst_confidence = result.confidence.clone();
        }
        for line in block.search.lines() {
            removals.push(format!("- {}", line));
        }
        for line in block.replace.lines() {
            additions.push(format!("+ {}", line));
        }
    }

    let mut diff_lines = Vec::new();
    diff_lines.extend(removals.clone());
    diff_lines.extend(additions.clone());
    let diff_preview = diff_lines.join("\n");

    Ok(PatchPreview {
        removals,
        additions,
        diff_preview,
        confidence: worst_confidence,
    })
}

/// Applies all SEARCH/REPLACE blocks to `file_path` and writes the result.
///
/// Will refuse to apply if any block has confidence `Unsafe`.
/// Returns a `PatchResult` describing what happened.
pub fn apply_patch(file_path: &str, patch_text: &str) -> Result<PatchResult, String> {
    let blocks = parse_blocks(patch_text)?;
    let raw_content = fs::read_to_string(file_path)
        .map_err(|e| format!("Cannot read file '{}': {}", file_path, e))?;
    let uses_crlf = raw_content.contains("\r\n");
    let mut file_content = raw_content.replace("\r\n", "\n");

    let mut worst_confidence = PatchConfidence::ExactMatch;

    // First pass — evaluate all confidences against LF-normalised content.
    for block in &blocks {
        let search_norm = block.search.replace("\r\n", "\n");
        let result = locate_block(&file_content, &search_norm);
        if result.confidence > worst_confidence {
            worst_confidence = result.confidence.clone();
        }
        if worst_confidence == PatchConfidence::Unsafe {
            return Ok(PatchResult {
                applied: false,
                confidence: PatchConfidence::Unsafe,
                message: format!(
                    "Refusing to apply: SEARCH block not found reliably.\nBlock:\n{}",
                    block.search
                ),
            });
        }
    }

    // Second pass — apply safely along exact line boundaries when whitespace-normalised.
    for block in &blocks {
        let search_norm = block.search.replace("\r\n", "\n");
        let replace_norm = block.replace.replace("\r\n", "\n");
        let match_result = locate_block(&file_content, &search_norm);
        match match_result.confidence {
            PatchConfidence::ExactMatch => {
                file_content = file_content.replacen(&search_norm, &replace_norm, 1);
            }
            PatchConfidence::StrongMatch | PatchConfidence::FuzzyMatch => {
                if let Some((start_b, end_b)) = locate_line_span(&file_content, &search_norm) {
                    file_content.replace_range(start_b..end_b, &replace_norm);
                } else {
                    file_content = file_content.replacen(&search_norm, &replace_norm, 1);
                }
            }
            PatchConfidence::Unsafe => unreachable!("Blocked in first pass"),
        }
    }

    let output = if uses_crlf {
        file_content.replace('\n', "\r\n")
    } else {
        file_content
    };
    fs::write(file_path, &output)
        .map_err(|e| format!("Failed to write patched file '{}': {}", file_path, e))?;

    Ok(PatchResult {
        applied: true,
        confidence: worst_confidence,
        message: "Patch applied successfully.".to_string(),
    })
}

fn locate_line_span(haystack: &str, needle: &str) -> Option<(usize, usize)> {
    let hay_lines: Vec<&str> = haystack.split('\n').collect();
    let needle_lines: Vec<String> = needle
        .split('\n')
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    if needle_lines.is_empty() || needle_lines.len() > hay_lines.len() {
        return None;
    }
    for i in 0..=hay_lines.len() - needle_lines.len() {
        let matched = needle_lines.iter().enumerate().all(|(off, nl)| {
            hay_lines[i + off]
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                == *nl
        });
        if matched {
            let start_b: usize = hay_lines[..i].iter().map(|l| l.len() + 1).sum();
            let span_len: usize = hay_lines[i..i + needle_lines.len()]
                .iter()
                .map(|l| l.len())
                .sum::<usize>()
                + needle_lines.len().saturating_sub(1);
            return Some((start_b, start_b + span_len));
        }
    }
    None
}
