//! Multi-file structured edits from the editor (Monaco-style ranges).
//!
//! Exposed Tauri commands:
//!   • `apply_workspace_edit` — splice UTF-16-positioned edits into files
//!
//! Positions are LSP/Monaco style: 0-based line + 0-based UTF-16 character
//! column. All edits touching one file must be non-overlapping; files are
//! written atomically (tmp + rename via fs_ops) and independently - one bad
//! file never blocks the rest. Equal-position insertions process in reverse
//! caller order.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct FileEditDto {
    /// Absolute path.
    pub path: String,
    /// 0-based line.
    pub line: u32,
    /// 0-based UTF-16 code units.
    pub character: u32,
    pub end_line: u32,
    pub end_character: u32,
    pub new_text: String,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct WsFailedEntry {
    pub path: String,
    pub error: String,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct WsApplyReport {
    pub applied_files: Vec<String>,
    pub failed: Vec<WsFailedEntry>,
}

#[tauri::command]
pub async fn apply_workspace_edit(edits: Vec<FileEditDto>) -> Result<WsApplyReport, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut groups: BTreeMap<String, Vec<FileEditDto>> = BTreeMap::new();
        for edit in edits {
            groups.entry(edit.path.clone()).or_default().push(edit);
        }

        let mut report = WsApplyReport {
            applied_files: Vec::new(),
            failed: Vec::new(),
        };
        for (path, group) in groups {
            match apply_file_edits(&path, &group) {
                Ok(()) => report.applied_files.push(path),
                Err(error) => report.failed.push(WsFailedEntry { path, error }),
            }
        }
        Ok(report)
    })
    .await
    .map_err(|e| format!("apply_workspace_edit join failed: {}", e))?
}

fn apply_file_edits(path: &str, edits: &[FileEditDto]) -> Result<(), String> {
    let p = crate::shell::strip_unc_prefix(PathBuf::from(path));
    crate::fs_ops::denylist_check(&p)?;

    let bytes = std::fs::read(&p).map_err(|e| format!("read failed: {}", e))?;
    let content = String::from_utf8(bytes).map_err(|_| "file is not valid UTF-8".to_string())?;

    let updated = apply_edits_to_content(&content, edits)?;
    crate::fs_ops::atomic_write_internal(&p, updated.as_bytes())
}

/// Resolve every edit to byte offsets, reject overlaps, then splice forward
/// so earlier offsets stay valid. Ties process in reverse caller order;
/// among equal starts the shorter range goes first (insertion before a
/// replacement anchored at the same spot).
fn apply_edits_to_content(content: &str, edits: &[FileEditDto]) -> Result<String, String> {
    if edits.is_empty() {
        return Ok(content.to_string());
    }

    let mut resolved: Vec<(usize, usize, &str)> = Vec::with_capacity(edits.len());
    for edit in edits {
        let start = position_to_byte_offset(content, edit.line, edit.character)?;
        let end = position_to_byte_offset(content, edit.end_line, edit.end_character)?;
        if start > end {
            return Err(format!(
                "edit start {}:{} is after end {}:{}",
                edit.line, edit.character, edit.end_line, edit.end_character
            ));
        }
        resolved.push((start, end, edit.new_text.as_str()));
    }

    resolved.reverse();
    resolved.sort_by_key(|&(start, end, _)| (start, end));

    for w in 1..resolved.len() {
        let (prev_s, prev_e, _) = resolved[w - 1];
        let (cur_s, cur_e, _) = resolved[w];
        // Standard interval overlap - also catches a zero-length edit strictly
        // inside another range. Touching ranges are fine.
        if prev_s < cur_e && cur_s < prev_e {
            return Err(format!(
                "overlapping edits at byte offsets [{}, {}) and [{}, {})",
                cur_s, cur_e, prev_s, prev_e
            ));
        }
    }

    let mut result = String::with_capacity(content.len() + 64);
    let mut cursor = 0usize;
    for (start, end, text) in &resolved {
        result.push_str(&content[cursor..*start]);
        result.push_str(text);
        cursor = *end;
    }
    result.push_str(&content[cursor..]);
    Ok(result)
}

/// Walk a line's chars counting UTF-16 code units until the target position.
/// A character landing mid-surrogate-pair snaps forward; positions past a
/// line's end clamp to the line end; one empty line past a document that
/// ends with a newline resolves to end-of-document (editor tolerance).
fn position_to_byte_offset(content: &str, line: u32, character: u32) -> Result<usize, String> {
    let want = line as usize;
    let mut line_start = 0usize;
    for (idx, chunk) in content.split_inclusive('\n').enumerate() {
        if idx < want {
            line_start += chunk.len();
            continue;
        }
        let mut body_len = chunk.len();
        if chunk.ends_with('\n') {
            body_len -= 1;
        }
        if chunk[..body_len].ends_with('\r') {
            body_len -= 1;
        }
        let body = &chunk[..body_len];
        let mut utf16 = 0usize;
        for (byte_off, ch) in body.char_indices() {
            if utf16 >= character as usize {
                return Ok(line_start + byte_off);
            }
            utf16 += ch.len_utf16();
        }
        return Ok(line_start + body.len());
    }
    if want == content.split_inclusive('\n').count() && content.ends_with('\n') {
        return Ok(content.len());
    }
    Err(format!(
        "position {}:{} is outside the document",
        line, character
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(
        path: &str,
        line: u32,
        character: u32,
        end_line: u32,
        end_character: u32,
        new_text: &str,
    ) -> FileEditDto {
        FileEditDto {
            path: path.to_string(),
            line,
            character,
            end_line,
            end_character,
            new_text: new_text.to_string(),
        }
    }

    #[test]
    fn utf16_positions_handle_emoji_and_cjk() {
        // "a" + é (1 UTF-16 unit / 2 bytes) + 😀 (surrogate pair, 2 units / 4 bytes) + "b".
        let content = "aé😀b";
        assert_eq!(position_to_byte_offset(content, 0, 0).unwrap(), 0);
        assert_eq!(position_to_byte_offset(content, 0, 1).unwrap(), 1);
        assert_eq!(position_to_byte_offset(content, 0, 2).unwrap(), 3);
        assert_eq!(position_to_byte_offset(content, 0, 3).unwrap(), 7);
        assert_eq!(position_to_byte_offset(content, 0, 4).unwrap(), 7);
        assert_eq!(position_to_byte_offset(content, 0, 9).unwrap(), 8);

        // CJK ideographs: 1 UTF-16 unit each, 3 UTF-8 bytes each.
        let cjk = "c中文";
        assert_eq!(position_to_byte_offset(cjk, 0, 1).unwrap(), 1);
        assert_eq!(position_to_byte_offset(cjk, 0, 2).unwrap(), 4);

        // Second-line positions resolve to absolute byte offsets.
        let two = "ab
cd";
        assert_eq!(position_to_byte_offset(two, 1, 1).unwrap(), 4);
        assert!(position_to_byte_offset(two, 5, 0).is_err());
    }

    #[test]
    fn multi_edit_splice_applies_all_ranges() {
        let content = "hello brave world\nsecond line\n";
        let edits = vec![
            mk("t.ts", 0, 6, 0, 12, "big "),   // "brave" ? "big "
            mk("t.ts", 1, 7, 1, 11, ""),       // delete "line"
            mk("t.ts", 0, 0, 0, 5, "goodbye"), // "hello" ? "goodbye"
        ];
        let out = apply_edits_to_content(content, &edits).unwrap();
        assert_eq!(out, "goodbye big world\nsecond \n");

        // Insert on the phantom line after a trailing newline.
        let ins = vec![mk("t.ts", 2, 0, 2, 0, "third")];
        let out2 = apply_edits_to_content(content, &ins).unwrap();
        assert_eq!(out2, "hello brave world\nsecond line\nthird");
    }

    #[test]
    fn overlapping_edits_reject_file() {
        let content = "abcdef";
        let bad = vec![mk("t.ts", 0, 0, 0, 3, "X"), mk("t.ts", 0, 2, 0, 4, "Y")];
        assert!(apply_edits_to_content(content, &bad).is_err());

        // Zero-length insert strictly inside a replaced range also conflicts.
        let nested = vec![mk("t.ts", 0, 0, 0, 4, "X"), mk("t.ts", 0, 2, 0, 2, "Y")];
        assert!(apply_edits_to_content(content, &nested).is_err());

        // Touching ranges are fine.
        let ok = vec![mk("t.ts", 0, 0, 0, 3, "X"), mk("t.ts", 0, 3, 0, 6, "Y")];
        assert_eq!(apply_edits_to_content(content, &ok).unwrap(), "XY");
    }

    #[test]
    fn same_position_insertions_are_deterministic() {
        let content = "Z";
        let edits = vec![mk("t.ts", 0, 0, 0, 0, "A"), mk("t.ts", 0, 0, 0, 0, "B")];
        // Reverse caller order: later caller edit lands first at the anchor.
        assert_eq!(apply_edits_to_content(content, &edits).unwrap(), "BAZ");
    }

    #[test]
    fn start_after_end_rejected() {
        let content = "abc";
        let bad = vec![mk("t.ts", 0, 2, 0, 1, "X")];
        assert!(apply_edits_to_content(content, &bad).is_err());
    }

    #[test]
    fn empty_edits_are_identity() {
        assert_eq!(apply_edits_to_content("keep", &[]).unwrap(), "keep");
    }
}
