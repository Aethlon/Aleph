//! Slash-command and path completion for the prompt.
//!
//! Built on the same candidate sources as the rustyline helper in `chat.rs`
//! ([`crate::chat::slash_candidates`], [`crate::chat::path_candidates`]) so the
//! TUI and the line editor can never disagree about what a prefix completes to.

/// One completion candidate: what replaces the typed prefix and the quiet
/// detail shown next to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    pub replacement: String,
    pub detail: String,
}

/// An open completion menu: where the typed prefix starts (byte index), the
/// candidates, and the highlighted one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completion {
    pub start: usize,
    pub items: Vec<CompletionItem>,
    pub selected: usize,
}

impl Completion {
    pub fn selected_item(&self) -> Option<&CompletionItem> {
        self.items
            .get(self.selected.min(self.items.len().saturating_sub(1)))
    }

    pub fn select_next(&mut self) {
        if !self.items.is_empty() {
            self.selected = (self.selected + 1) % self.items.len();
        }
    }

    pub fn select_prev(&mut self) {
        if !self.items.is_empty() {
            self.selected = (self.selected + self.items.len() - 1) % self.items.len();
        }
    }

    /// One display row: `▸ /help            this list` (no marker here; the
    /// renderer owns selection styling).
    pub fn row(&self, index: usize) -> String {
        match self.items.get(index) {
            Some(item) if item.detail.is_empty() => item.replacement.clone(),
            Some(item) => format!("{:<20} {}", item.replacement, item.detail),
            None => String::new(),
        }
    }
}

/// Completion for the text before the cursor, or None when nothing applies.
/// `/dir <path>` completes filesystem paths; a bare `/...` completes commands.
pub fn completion_for(line: &str, cursor: usize) -> Option<Completion> {
    let cursor = cursor.min(line.len());
    let upto = &line[..cursor];
    if let Some(rest) = upto.strip_prefix("/dir ") {
        if rest.contains(' ') {
            return None;
        }
        let start = upto.len() - rest.len();
        let items: Vec<CompletionItem> = crate::chat::path_candidates(rest)
            .into_iter()
            .map(|path| CompletionItem {
                replacement: path,
                detail: String::new(),
            })
            .collect();
        if items.is_empty() {
            return None;
        }
        return Some(Completion {
            start,
            items,
            selected: 0,
        });
    }
    if upto.starts_with('/') && !upto.contains(' ') {
        let items: Vec<CompletionItem> = crate::chat::slash_candidates(upto)
            .into_iter()
            .map(|(name, detail)| CompletionItem {
                replacement: name.to_string(),
                detail: detail.to_string(),
            })
            .collect();
        if items.is_empty() {
            return None;
        }
        return Some(Completion {
            start: 0,
            items,
            selected: 0,
        });
    }
    None
}

/// Apply the selected candidate: replace `[start, cursor)` and return the new
/// line plus cursor byte offset.
pub fn apply_completion(line: &str, cursor: usize, completion: &Completion) -> (String, usize) {
    let cursor = cursor.min(line.len());
    let Some(item) = completion.selected_item() else {
        return (line.to_string(), cursor);
    };
    let start = completion.start.min(cursor);
    let mut out = String::with_capacity(line.len() + item.replacement.len());
    out.push_str(&line[..start]);
    out.push_str(&item.replacement);
    let new_cursor = out.len();
    out.push_str(&line[cursor..]);
    (out, new_cursor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_slash_completes_commands() {
        let completion = completion_for("/he", 3).expect("commands");
        assert_eq!(completion.start, 0);
        assert_eq!(completion.items[0].replacement, "/help");
        assert!(completion.items[0].detail.contains("list"));
        let (line, cursor) = apply_completion("/he", 3, &completion);
        assert_eq!(line, "/help");
        assert_eq!(cursor, 5);
    }

    #[test]
    fn unknown_prefix_has_no_menu() {
        assert!(completion_for("/zzz", 4).is_none());
        assert!(completion_for("plain text", 10).is_none());
        assert!(completion_for("/help me", 8).is_none());
    }

    #[test]
    fn selection_cycles_both_ways() {
        let mut completion = completion_for("/", 1).expect("all commands");
        let count = completion.items.len();
        assert_eq!(completion.selected, 0);
        completion.select_prev();
        assert_eq!(completion.selected, count - 1);
        completion.select_next();
        assert_eq!(completion.selected, 0);
    }

    #[test]
    fn dir_completes_paths_and_keeps_the_command() {
        let root = std::env::temp_dir().join(format!("haru-completion-{}", std::process::id()));
        std::fs::create_dir_all(root.join("alpha")).unwrap();
        std::fs::write(root.join("alpine.txt"), "x").unwrap();
        let prefix = format!("/dir {}\\al", root.display());
        let completion = completion_for(&prefix, prefix.len()).expect("paths");
        assert_eq!(completion.start, "/dir ".len());
        assert!(completion.items.len() >= 1);
        let (line, _) = apply_completion(&prefix, prefix.len(), &completion);
        assert!(line.starts_with("/dir "), "{line}");
        assert!(line.contains("al"), "{line}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn apply_keeps_text_after_the_cursor() {
        let completion = Completion {
            start: 1,
            items: vec![CompletionItem {
                replacement: "X".into(),
                detail: String::new(),
            }],
            selected: 0,
        };
        let (line, cursor) = apply_completion("abZcd", 3, &completion);
        assert_eq!(line, "aXcd");
        assert_eq!(cursor, 2);
    }
}
