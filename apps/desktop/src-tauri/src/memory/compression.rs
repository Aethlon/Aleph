pub fn compress_text(text: &str, max_chars: usize) -> String {
    if text.len() <= max_chars {
        return text.to_string();
    }
    let keep = max_chars / 2;
    let start = &text[..keep];
    let end = &text[text.len() - keep..];
    format!("{}...\n...[truncated]...\n{}", start, end)
}

pub fn extract_key_sentences(text: &str, keywords: &[&str], max_sentences: usize) -> Vec<String> {
    let sentences: Vec<&str> = text.split(['.', '!', '?']).collect();
    let mut scored: Vec<(f64, String)> = sentences
        .iter()
        .filter_map(|s| {
            let s = s.trim();
            if s.is_empty() {
                return None;
            }
            let lower = s.to_lowercase();
            let score = keywords
                .iter()
                .filter(|k| lower.contains(&k.to_lowercase()))
                .count() as f64;
            Some((score, s.to_string() + "."))
        })
        .collect();
    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
    scored.truncate(max_sentences);
    scored.into_iter().map(|(_, s)| s).collect()
}
