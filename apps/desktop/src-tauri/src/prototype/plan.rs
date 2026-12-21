//! `prototype.patch.plan`: deterministic, precondition-bound style/prop edits.
//!
//! A plan is a promise about exact bytes: it records the whole-file hash it was
//! made from, the byte range and old text of every edit, and the hash the file
//! will have afterwards. Applying it re-checks all three, so a concurrent edit
//! is a refusal rather than a wrong replacement.
//!
//! Resolution is intentionally conservative. A property that appears more than
//! once is ambiguous unless a selector narrows it to one declaration; a prop
//! attribute must be unique unless a selector names its element. Nothing is
//! rewritten outside the resolved value range.

use serde::{Deserialize, Serialize};

use super::{component_file, prototype_dir, read_source, sha256_hex, valid_artifact_id};

/// One requested change. `property` is a CSS property (`padding`, `gap`,
/// `border-radius`, `color`, `font-size`, ...) or `prop:<name>`; `kind: "prop"`
/// with `name` is the explicit spelling.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PatchChange {
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub property: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    pub value: String,
    #[serde(default)]
    pub selector: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Style,
    Prop,
}

/// One resolved replacement, recorded against the original file bytes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PlanEdit {
    pub kind: ChangeKind,
    pub property: String,
    pub old_value: String,
    pub new_value: String,
    /// Byte range in the original file.
    pub start: usize,
    pub end: usize,
    pub line: usize,
    pub old_text: String,
    pub new_text: String,
}

/// A persisted design-token preference, kept for explainability.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TokenUse {
    pub token: String,
    pub value: String,
    pub requested: String,
}

/// The plan file at `.haru/prototype/plans/<planId>.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PatchPlan {
    pub version: u32,
    pub plan_id: String,
    pub created_at: i64,
    pub component_id: String,
    pub file: String,
    pub before_hash: String,
    pub after_hash: String,
    pub before_size: usize,
    pub after_size: usize,
    pub edits: Vec<PlanEdit>,
    pub token_uses: Vec<TokenUse>,
    pub diff: String,
}

const PLAN_VERSION: u32 = 1;
const MAX_VALUE_LEN: usize = 160;
const MAX_DIFF_LINES: usize = 160;

/// Plan one or more changes to `file` inside `component_id`.
pub fn plan_patch(
    project_dir: &str,
    component_id: &str,
    file: &str,
    changes: &[PatchChange],
    expected_hash: Option<&str>,
) -> Result<PatchPlan, String> {
    if changes.is_empty() {
        return Err("No changes to plan".to_string());
    }
    let path = component_file(project_dir, component_id, file)?;
    let content = read_source(&path)?;
    let before_hash = sha256_hex(content.as_bytes());
    if let Some(expected) = expected_hash
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if expected != before_hash {
            return Err(format!(
                "Hash mismatch: expected {expected}, but {} is {before_hash}. Re-read the file and re-plan.",
                file
            ));
        }
    }
    let component = crate::components::read(project_dir, component_id)?;
    let tokens = design_tokens(&component.files);

    let mut edits = Vec::with_capacity(changes.len());
    let mut token_uses = Vec::new();
    for change in changes {
        let (kind, property) = classify_change(change)?;
        let resolved = match kind {
            ChangeKind::Style => {
                resolve_style_change(&content, &property, change, &tokens, &mut token_uses)?
            }
            ChangeKind::Prop => resolve_prop_change(&content, &property, change)?,
        };
        edits.push(resolved);
    }

    edits.sort_by_key(|edit| edit.start);
    for pair in edits.windows(2) {
        if pair[0].end > pair[1].start {
            return Err(format!(
                "Two changes resolve to overlapping ranges (lines {} and {})",
                pair[0].line, pair[1].line
            ));
        }
    }

    let mut after = content.clone();
    for edit in edits.iter().rev() {
        if content.get(edit.start..edit.end) != Some(edit.old_text.as_str()) {
            return Err("Internal error: a resolved range no longer matches".to_string());
        }
        after.replace_range(edit.start..edit.end, &edit.new_text);
    }
    if after == content {
        return Err("The requested changes would not change the file".to_string());
    }
    let after_hash = sha256_hex(after.as_bytes());
    let plan_id = new_plan_id();
    let plan = PatchPlan {
        version: PLAN_VERSION,
        plan_id: plan_id.clone(),
        created_at: chrono::Utc::now().timestamp_millis(),
        component_id: component_id.to_string(),
        file: file.replace('\\', "/"),
        before_hash,
        after_hash,
        before_size: content.len(),
        after_size: after.len(),
        edits,
        token_uses,
        diff: unified_diff(file, &content, &after, 3, MAX_DIFF_LINES),
    };
    persist_plan(project_dir, &plan)?;
    Ok(plan)
}

fn classify_change(change: &PatchChange) -> Result<(ChangeKind, String), String> {
    let kind = change
        .kind
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let property = change
        .property
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let name = change
        .name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if kind == "prop" {
        return name
            .or(property)
            .map(|name| (ChangeKind::Prop, name.to_string()))
            .ok_or_else(|| "A prop change needs 'name' or 'property'".to_string());
    }
    if let Some(rest) = property.and_then(|value| value.strip_prefix("prop:")) {
        return Ok((ChangeKind::Prop, rest.trim().to_string()));
    }
    if kind == "style" || kind.is_empty() {
        if let Some(property) = property {
            return Ok((ChangeKind::Style, property.to_string()));
        }
        if let Some(name) = name {
            // `name` without `kind: prop` is still a CSS property spelling.
            return Ok((ChangeKind::Style, name.to_string()));
        }
    }
    Err("A change needs a CSS 'property' (or kind:'prop' plus 'name')".to_string())
}

fn resolve_style_change(
    content: &str,
    property: &str,
    change: &PatchChange,
    tokens: &[TokenDef],
    token_uses: &mut Vec<TokenUse>,
) -> Result<PlanEdit, String> {
    let candidates = css_property_candidates(property);
    let mut occurrences = scan_style_occurrences(content, &candidates);
    if let Some(selector) = change
        .selector
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        occurrences.retain(|occurrence| selector_matches(content, occurrence.start, selector));
        if occurrences.is_empty() {
            return Err(format!(
                "Selector '{selector}' matched no '{property}' declaration"
            ));
        }
    }
    let occurrence = unique_occurrence(content, property, &occurrences)?;
    let requested = change.value.trim();
    let (new_value, token) = prefer_token(property, requested, tokens);
    check_style_value(property, &new_value)?;
    if let Some((token, value)) = token {
        token_uses.push(TokenUse {
            token,
            value,
            requested: requested.to_string(),
        });
    }
    let old_value = content
        .get(occurrence.value_start..occurrence.value_end)
        .unwrap_or("")
        .to_string();
    Ok(PlanEdit {
        kind: ChangeKind::Style,
        property: occurrence.property.clone(),
        old_value: old_value.clone(),
        new_value: new_value.clone(),
        start: occurrence.value_start,
        end: occurrence.value_end,
        line: occurrence.line,
        old_text: old_value,
        new_text: new_value,
    })
}

fn resolve_prop_change(
    content: &str,
    name: &str,
    change: &PatchChange,
) -> Result<PlanEdit, String> {
    if !is_css_ident(name) {
        return Err(format!("Invalid prop name: {name}"));
    }
    let mut occurrences = scan_prop_occurrences(content, name);
    if let Some(selector) = change
        .selector
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        occurrences.retain(|occurrence| selector_matches(content, occurrence.name_start, selector));
        if occurrences.is_empty() {
            return Err(format!(
                "Selector '{selector}' matched no '{name}' attribute"
            ));
        }
    }
    let occurrence = match occurrences.as_slice() {
        [] => return Err(format!("Prop '{name}' was not found")),
        [one] => one.clone(),
        many => {
            let lines: Vec<String> = many.iter().map(|item| item.line.to_string()).collect();
            return Err(format!(
                "Prop '{name}' is ambiguous: {} matches at lines {}. Pass selector.",
                many.len(),
                lines.join(", ")
            ));
        }
    };
    let requested = change.value.trim();
    check_prop_value(requested)?;
    let raw = content[occurrence.value_start..occurrence.value_end].to_string();
    let (start, end, old_text, new_text) = match occurrence.delimiter {
        Delimiter::Quote(quote) => (
            occurrence.value_start,
            occurrence.value_end,
            raw,
            format!("{quote}{requested}{quote}"),
        ),
        Delimiter::Brace => {
            let trimmed = raw.trim();
            let quoted = trimmed.len() >= 2
                && ((trimmed.starts_with('"') && trimmed.ends_with('"'))
                    || (trimmed.starts_with('\'') && trimmed.ends_with('\'')));
            if quoted {
                let quote = trimmed.chars().next().unwrap_or('"');
                let inner = &trimmed[1..trimmed.len() - 1];
                let offset = raw.find(inner).unwrap_or(0);
                (
                    occurrence.value_start + offset,
                    occurrence.value_start + offset + inner.len(),
                    inner.to_string(),
                    format!("{quote}{requested}{quote}"),
                )
            } else {
                (
                    occurrence.value_start,
                    occurrence.value_end,
                    raw,
                    format!("\"{requested}\""),
                )
            }
        }
        Delimiter::Bare => (
            occurrence.value_start,
            occurrence.value_end,
            raw,
            requested.to_string(),
        ),
    };
    Ok(PlanEdit {
        kind: ChangeKind::Prop,
        property: name.to_string(),
        old_value: old_text.clone(),
        new_value: requested.to_string(),
        start,
        end,
        line: occurrence.line,
        old_text,
        new_text,
    })
}

// -- CSS/prop scanning -------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct StyleOccurrence {
    property: String,
    start: usize,
    value_start: usize,
    value_end: usize,
    line: usize,
}

fn scan_style_occurrences(content: &str, candidates: &[&str]) -> Vec<StyleOccurrence> {
    let bytes = content.as_bytes();
    let len = bytes.len();
    let mut out = Vec::new();
    let mut index = 0;
    while index < len {
        if bytes[index] == b'/' && bytes.get(index + 1) == Some(&b'*') {
            index = skip_block_comment(bytes, index + 2);
            continue;
        }
        if bytes[index] == b'/'
            && bytes.get(index + 1) == Some(&b'/')
            && (index == 0 || bytes[index - 1].is_ascii_whitespace())
        {
            index = skip_line_comment(bytes, index + 2);
            continue;
        }
        if matches!(bytes[index], b'"' | b'\'' | b'`') {
            index = skip_string(bytes, index);
            continue;
        }
        let mut matched_to: Option<usize> = None;
        for candidate in candidates {
            if starts_with_at(bytes, index, candidate.as_bytes())
                && (index == 0 || !is_ident_byte(bytes[index - 1]))
                && bytes
                    .get(index + candidate.len())
                    .map_or(true, |byte| byte.is_ascii_whitespace() || *byte == b':')
            {
                let mut colon = index + candidate.len();
                while colon < len && bytes[colon].is_ascii_whitespace() {
                    colon += 1;
                }
                if bytes.get(colon) == Some(&b':') {
                    let value_start = skip_ws(bytes, colon + 1);
                    let value_end = scan_value_end(bytes, value_start);
                    if value_end > value_start {
                        out.push(StyleOccurrence {
                            property: (*candidate).to_string(),
                            start: index,
                            value_start,
                            value_end,
                            line: line_of(content, index),
                        });
                    }
                    matched_to = Some(value_end.max(index + 1));
                    break;
                }
            }
        }
        if let Some(next) = matched_to {
            index = next;
            continue;
        }
        index += 1;
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
enum Delimiter {
    Quote(char),
    Brace,
    Bare,
}

#[derive(Debug, Clone, PartialEq)]
struct PropOccurrence {
    name_start: usize,
    value_start: usize,
    value_end: usize,
    delimiter: Delimiter,
    line: usize,
}

fn scan_prop_occurrences(content: &str, name: &str) -> Vec<PropOccurrence> {
    let bytes = content.as_bytes();
    let len = bytes.len();
    let needle = name.as_bytes();
    let mut out = Vec::new();
    let mut index = 0;
    while index < len {
        if bytes[index] == b'/' && bytes.get(index + 1) == Some(&b'*') {
            index = skip_block_comment(bytes, index + 2);
            continue;
        }
        if bytes[index] == b'/'
            && bytes.get(index + 1) == Some(&b'/')
            && (index == 0 || bytes[index - 1].is_ascii_whitespace())
        {
            index = skip_line_comment(bytes, index + 2);
            continue;
        }
        if matches!(bytes[index], b'"' | b'\'' | b'`') {
            index = skip_string(bytes, index);
            continue;
        }
        if starts_with_at(bytes, index, needle) && (index == 0 || !is_ident_byte(bytes[index - 1]))
        {
            let mut cursor = index + needle.len();
            while cursor < len && bytes[cursor].is_ascii_whitespace() {
                cursor += 1;
            }
            if bytes.get(cursor) == Some(&b'=') {
                let value_start = skip_ws(bytes, cursor + 1);
                match bytes.get(value_start).copied() {
                    Some(quote @ (b'"' | b'\'')) => {
                        let start = value_start + 1;
                        let end = find_closing_quote(bytes, start, quote);
                        out.push(PropOccurrence {
                            name_start: index,
                            value_start: start,
                            value_end: end,
                            delimiter: Delimiter::Quote(quote as char),
                            line: line_of(content, index),
                        });
                        index = end.saturating_add(1);
                        continue;
                    }
                    Some(b'{') => {
                        let start = value_start + 1;
                        let end = find_closing_brace(bytes, start);
                        out.push(PropOccurrence {
                            name_start: index,
                            value_start: start,
                            value_end: end,
                            delimiter: Delimiter::Brace,
                            line: line_of(content, index),
                        });
                        index = end.saturating_add(1);
                        continue;
                    }
                    Some(_) => {
                        let mut end = value_start;
                        while end < len
                            && !bytes[end].is_ascii_whitespace()
                            && !matches!(bytes[end], b'>' | b'/' | b';')
                        {
                            end += 1;
                        }
                        out.push(PropOccurrence {
                            name_start: index,
                            value_start,
                            value_end: end,
                            delimiter: Delimiter::Bare,
                            line: line_of(content, index),
                        });
                        index = end;
                        continue;
                    }
                    None => {}
                }
            }
        }
        index += 1;
    }
    out
}

fn unique_occurrence<'a>(
    _content: &str,
    property: &str,
    occurrences: &'a [StyleOccurrence],
) -> Result<&'a StyleOccurrence, String> {
    match occurrences {
        [] => Err(format!("Property '{property}' was not found")),
        [one] => Ok(one),
        many => {
            let lines: Vec<String> = many.iter().map(|item| item.line.to_string()).collect();
            Err(format!(
                "Property '{property}' is ambiguous: {} matches at lines {}. Add a selector or use a unique property.",
                many.len(),
                lines.join(", ")
            ))
        }
    }
}

fn selector_matches(content: &str, position: usize, selector: &str) -> bool {
    let selector = selector.trim().to_ascii_lowercase();
    if selector.is_empty() {
        return true;
    }
    if let Some(css_selector) = enclosing_css_selector(content, position) {
        if css_selector.to_ascii_lowercase().contains(&selector) {
            return true;
        }
    }
    if let Some(tag) = enclosing_tag(content, position) {
        if tag.to_ascii_lowercase().contains(&selector) {
            return true;
        }
    }
    false
}

fn enclosing_css_selector(content: &str, position: usize) -> Option<&str> {
    let bytes = content.as_bytes();
    let mut depth = 0usize;
    let mut index = position;
    while index > 0 {
        index -= 1;
        match bytes[index] {
            b'}' => depth += 1,
            b'{' => {
                if depth == 0 {
                    let mut start = index;
                    while start > 0 && !matches!(bytes[start - 1], b'}' | b';' | b'\n') {
                        start -= 1;
                    }
                    return Some(content[start..index].trim());
                }
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
    }
    None
}

fn enclosing_tag(content: &str, position: usize) -> Option<&str> {
    let before = &content[..position.min(content.len())];
    let open = before.rfind('<')?;
    let close = before.rfind('>');
    if close.is_some_and(|close| close > open) {
        return None;
    }
    let rest = &content[open..];
    let end = rest.find('>')?;
    Some(&rest[..end])
}

// -- Values and tokens -------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct TokenDef {
    name: String,
    value: String,
}

fn design_tokens(files: &[crate::components::ComponentFile]) -> Vec<TokenDef> {
    let mut out = Vec::new();
    for file in files {
        let bytes = file.content.as_bytes();
        let mut index = 0;
        while index + 2 < bytes.len() {
            if bytes[index] == b'-' && bytes[index + 1] == b'-' {
                let start = index;
                let mut cursor = index + 2;
                while cursor < bytes.len()
                    && (is_ident_byte(bytes[cursor]) || bytes[cursor] == b'-')
                {
                    cursor += 1;
                }
                if bytes.get(cursor) == Some(&b':') {
                    let name = &file.content[start..cursor];
                    let value_start = skip_ws(bytes, cursor + 1);
                    let value_end = scan_value_end(bytes, value_start);
                    if value_end > value_start {
                        out.push(TokenDef {
                            name: name.to_string(),
                            value: file.content[value_start..value_end].trim().to_string(),
                        });
                    }
                    index = value_end;
                    continue;
                }
            }
            index += 1;
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out.dedup_by(|a, b| a.name == b.name);
    out
}

fn prefer_token(
    property: &str,
    requested: &str,
    tokens: &[TokenDef],
) -> (String, Option<(String, String)>) {
    let requested = requested.trim();
    if requested.starts_with("var(") || tokens.is_empty() {
        return (requested.to_string(), None);
    }
    let normalized = normalise_value(requested);
    for token in tokens {
        if normalise_value(&token.value) == normalized && token_name_matches(property, &token.name)
        {
            return (
                format!("var({})", token.name),
                Some((token.name.clone(), token.value.clone())),
            );
        }
    }
    // A colour is the one case where an exact value is a strong enough signal
    // even when the token name does not advertise itself as a colour.
    if is_color_property(property) {
        for token in tokens {
            if normalise_value(&token.value) == normalized {
                return (
                    format!("var({})", token.name),
                    Some((token.name.clone(), token.value.clone())),
                );
            }
        }
    }
    for token in tokens {
        let suffix = format!("-{}", normalized);
        if (token.name.eq_ignore_ascii_case(&normalized)
            || token.name.to_ascii_lowercase().ends_with(&suffix))
            && token_name_matches(property, &token.name)
        {
            return (
                format!("var({})", token.name),
                Some((token.name.clone(), token.value.clone())),
            );
        }
    }
    (requested.to_string(), None)
}

/// Whether a token's name plausibly belongs to the property being changed. This
/// keeps `--radius: 8px` from being used for `padding: 8px`.
fn token_name_matches(property: &str, token: &str) -> bool {
    let token = token.trim_start_matches('-').to_ascii_lowercase();
    let hints: &[&str] = match property.to_ascii_lowercase().as_str() {
        "padding" | "gap" | "margin" | "row-gap" | "column-gap" => {
            &["space", "spacing", "gap", "pad", "margin", "size"]
        }
        "radius" | "border-radius" | "corner-radius" => &["radius", "rounded", "corner"],
        "font-size" | "fontsize" => &["font", "text", "size"],
        property if is_color_property(property) => &[
            "color",
            "colour",
            "brand",
            "bg",
            "background",
            "fg",
            "foreground",
            "border",
            "accent",
            "surface",
            "text",
        ],
        _ => return true,
    };
    hints.iter().any(|hint| token.contains(hint))
}

fn normalise_value(value: &str) -> String {
    value
        .trim()
        .to_ascii_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_color_property(property: &str) -> bool {
    matches!(
        property.to_ascii_lowercase().as_str(),
        "color" | "colour" | "background" | "background-color" | "border-color" | "fill" | "stroke"
    )
}

fn css_property_candidates(property: &str) -> Vec<&str> {
    match property.to_ascii_lowercase().as_str() {
        "radius" | "corner-radius" | "border-radius" => vec!["border-radius", "radius"],
        "colour" | "color" => vec!["color"],
        "background" => vec!["background", "background-color"],
        "fontsize" | "font-size" => vec!["font-size"],
        "gap" => vec!["gap", "grid-gap"],
        "padding" => vec!["padding"],
        _ => vec![property],
    }
}

fn check_style_value(property: &str, value: &str) -> Result<(), String> {
    if value.is_empty() {
        return Err(format!("'{property}' needs a value"));
    }
    if value.len() > MAX_VALUE_LEN {
        return Err(format!("'{property}' value is too long"));
    }
    if value.chars().any(|ch| ch == '\n' || ch == '\r')
        || value.contains(';')
        || value.contains('{')
        || value.contains('}')
        || value.contains("/*")
    {
        return Err(format!("'{property}' value contains a forbidden character"));
    }
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in value.chars() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if depth < 0 {
            return Err("Unbalanced parentheses in value".to_string());
        }
    }
    if depth != 0 || quote.is_some() {
        return Err("Unbalanced quotes or parentheses in value".to_string());
    }
    Ok(())
}

fn check_prop_value(value: &str) -> Result<(), String> {
    if value.is_empty() {
        return Err("A prop change needs a value".to_string());
    }
    if value.len() > MAX_VALUE_LEN {
        return Err("Prop value is too long".to_string());
    }
    if value
        .chars()
        .any(|ch| matches!(ch, '\n' | '\r' | '"' | '\'' | '>' | '{' | '}'))
    {
        return Err("Prop value contains a forbidden character".to_string());
    }
    Ok(())
}

fn is_css_ident(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 60
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        && value
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'-')
        && !value.contains("--")
}

// -- Persistence -------------------------------------------------------------

fn new_plan_id() -> String {
    let stamp = chrono::Utc::now().format("%Y%m%d%H%M%S");
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    format!("{stamp}-{}", &suffix[..8])
}

fn persist_plan(project_dir: &str, plan: &PatchPlan) -> Result<(), String> {
    if !valid_artifact_id(&plan.plan_id) {
        return Err("Generated an invalid plan id".to_string());
    }
    let dir = prototype_dir(project_dir, "plans")?;
    let path = dir.join(format!("{}.json", plan.plan_id));
    if std::fs::symlink_metadata(&path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err("Refusing to write a plan through a symlink".to_string());
    }
    let body = serde_json::to_string_pretty(plan).map_err(|error| error.to_string())?;
    std::fs::write(&path, body).map_err(|error| format!("Could not persist the plan: {error}"))
}

/// Load and validate one plan. Shared with `apply`.
pub(crate) fn load_plan(project_dir: &str, plan_id: &str) -> Result<PatchPlan, String> {
    if !valid_artifact_id(plan_id) {
        return Err(format!("Invalid plan id: {plan_id}"));
    }
    let dir = prototype_dir(project_dir, "plans")?;
    let path = dir.join(format!("{plan_id}.json"));
    let meta =
        std::fs::symlink_metadata(&path).map_err(|_| format!("Plan not found: {plan_id}"))?;
    if meta.file_type().is_symlink() {
        return Err("Refusing to read a plan through a symlink".to_string());
    }
    let real = std::fs::canonicalize(&path).map_err(|error| error.to_string())?;
    if !real.starts_with(&dir) {
        return Err("Plan path escaped the prototype directory".to_string());
    }
    let raw = std::fs::read_to_string(&real).map_err(|error| error.to_string())?;
    let plan: PatchPlan = serde_json::from_str(&raw)
        .map_err(|error| format!("Plan {plan_id} is not valid JSON: {error}"))?;
    if plan.version != PLAN_VERSION {
        return Err(format!(
            "Plan {plan_id} has version {}; this build understands {PLAN_VERSION}",
            plan.version
        ));
    }
    if plan.plan_id != plan_id {
        return Err("Plan id does not match its file name".to_string());
    }
    Ok(plan)
}

// -- Diff --------------------------------------------------------------------

fn unified_diff(
    label: &str,
    before: &str,
    after: &str,
    context: usize,
    max_lines: usize,
) -> String {
    let old: Vec<&str> = before.lines().collect();
    let new: Vec<&str> = after.lines().collect();
    let mut prefix = 0;
    while prefix < old.len() && prefix < new.len() && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old.len().saturating_sub(prefix)
        && suffix < new.len().saturating_sub(prefix)
        && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
    {
        suffix += 1;
    }
    let old_start = prefix.saturating_sub(context);
    let new_start = prefix.saturating_sub(context);
    let old_end = (old.len() - suffix + context).min(old.len());
    let new_end = (new.len() - suffix + context).min(new.len());
    let old_len = old_end.saturating_sub(old_start);
    let new_len = new_end.saturating_sub(new_start);

    let label = label.replace('\\', "/");
    let mut lines = vec![
        format!("--- a/{label}"),
        format!("+++ b/{label}"),
        format!(
            "@@ -{},{} +{},{} @@",
            old_start + 1,
            old_len,
            new_start + 1,
            new_len
        ),
    ];
    for line in &old[old_start..prefix] {
        lines.push(format!(" {line}"));
    }
    for line in &old[prefix..old.len() - suffix] {
        lines.push(format!("-{line}"));
    }
    for line in &new[prefix..new.len() - suffix] {
        lines.push(format!("+{line}"));
    }
    for line in &old[old.len() - suffix..old_end] {
        lines.push(format!(" {line}"));
    }
    if lines.len() > max_lines + 3 {
        lines.truncate(max_lines + 3);
        lines.push("... (diff truncated)".to_string());
    }
    lines.join("\n")
}

// -- Byte helpers ------------------------------------------------------------

fn starts_with_at(bytes: &[u8], index: usize, needle: &[u8]) -> bool {
    bytes.get(index..index + needle.len()) == Some(needle)
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

fn skip_ws(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() && bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    index
}

fn skip_block_comment(bytes: &[u8], mut index: usize) -> usize {
    while index + 1 < bytes.len() {
        if bytes[index] == b'*' && bytes[index + 1] == b'/' {
            return index + 2;
        }
        index += 1;
    }
    bytes.len()
}

fn skip_line_comment(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() && bytes[index] != b'\n' {
        index += 1;
    }
    index
}

fn skip_string(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let mut index = start + 1;
    while index < bytes.len() {
        if bytes[index] == b'\\' {
            index += 2;
            continue;
        }
        if bytes[index] == quote {
            return index + 1;
        }
        index += 1;
    }
    bytes.len()
}

fn find_closing_quote(bytes: &[u8], start: usize, quote: u8) -> usize {
    let mut index = start;
    while index < bytes.len() {
        if bytes[index] == b'\\' {
            index += 2;
            continue;
        }
        if bytes[index] == quote {
            return index;
        }
        index += 1;
    }
    bytes.len()
}

fn find_closing_brace(bytes: &[u8], start: usize) -> usize {
    let mut depth = 1usize;
    let mut index = start;
    let mut quote: Option<u8> = None;
    while index < bytes.len() {
        let byte = bytes[index];
        if let Some(q) = quote {
            if byte == b'\\' {
                index += 2;
                continue;
            }
            if byte == q {
                quote = None;
            }
        } else {
            match byte {
                b'"' | b'\'' | b'`' => quote = Some(byte),
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        return index;
                    }
                }
                _ => {}
            }
        }
        index += 1;
    }
    bytes.len()
}

fn scan_value_end(bytes: &[u8], start: usize) -> usize {
    let mut index = start;
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    while index < bytes.len() {
        let byte = bytes[index];
        if let Some(q) = quote {
            if byte == b'\\' {
                index += 2;
                continue;
            }
            if byte == q {
                quote = None;
            }
            index += 1;
            continue;
        }
        match byte {
            b'"' | b'\'' | b'`' => {
                // A quote at the very start is the value itself (`"8px"`); a
                // quote after content is the end of an inline-style attribute.
                if index == start {
                    quote = Some(byte);
                } else {
                    break;
                }
            }
            b'(' => depth += 1,
            b')' => depth = (depth - 1).max(0),
            b';' | b'}' | b'\n' | b',' | b'>' if depth == 0 => break,
            _ => {}
        }
        index += 1;
    }
    let mut end = index;
    while end > start && (bytes[end - 1].is_ascii_whitespace() || bytes[end - 1] == b',') {
        end -= 1;
    }
    end
}

fn line_of(content: &str, position: usize) -> usize {
    content[..position.min(content.len())]
        .bytes()
        .filter(|byte| *byte == b'\n')
        .count()
        + 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prototype::apply_patch;
    use crate::prototype::test_support::{temp_project, write_component};

    fn change(property: &str, value: &str) -> PatchChange {
        PatchChange {
            kind: None,
            property: Some(property.to_string()),
            name: None,
            value: value.to_string(),
            selector: None,
        }
    }

    #[test]
    fn plans_and_applies_one_unique_style_change() {
        let root = temp_project("plan-unique");
        write_component(
            &root,
            "card",
            &[
                ("index.html", "<div class=\"card\">Hi</div>"),
                ("styles.css", ".card {\n  padding: 8px;\n  color: #111;\n}"),
            ],
        );
        let dir = root.to_string_lossy().to_string();
        let plan = plan_patch(
            &dir,
            "card",
            "styles.css",
            &[change("padding", "12px")],
            None,
        )
        .unwrap();
        assert_eq!(plan.edits.len(), 1);
        assert!(plan.diff.contains("-  padding: 8px;"));
        assert!(plan.diff.contains("+  padding: 12px;"));
        let result = apply_patch(&dir, &plan.plan_id).unwrap();
        assert!(result.applied);
        assert_eq!(result.after_hash, plan.after_hash);
        let saved = std::fs::read_to_string(root.join(".haru/components/card/styles.css")).unwrap();
        assert!(saved.contains("padding: 12px;"));
        assert!(
            saved.contains("color: #111;"),
            "unrelated code is untouched"
        );
        assert!(std::path::Path::new(&result.backup).exists());
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn ambiguous_style_change_is_refused() {
        let root = temp_project("plan-ambiguous");
        write_component(
            &root,
            "card",
            &[
                (
                    "index.html",
                    "<div class=\"a\">A</div><div class=\"b\">B</div>",
                ),
                ("styles.css", ".a { padding: 4px; }\n.b { padding: 8px; }"),
            ],
        );
        let dir = root.to_string_lossy().to_string();
        let error = plan_patch(
            &dir,
            "card",
            "styles.css",
            &[change("padding", "12px")],
            None,
        )
        .unwrap_err();
        assert!(error.contains("ambiguous"), "{error}");
        // A selector disambiguates it.
        let mut narrowed = change("padding", "12px");
        narrowed.selector = Some(".b".to_string());
        let plan = plan_patch(&dir, "card", "styles.css", &[narrowed], None).unwrap();
        assert_eq!(plan.edits[0].line, 2);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn hash_mismatch_is_refused_at_plan_and_apply_time() {
        let root = temp_project("plan-hash");
        write_component(
            &root,
            "card",
            &[
                ("index.html", "<div class=\"x\">X</div>"),
                ("styles.css", ".x { gap: 4px; }"),
            ],
        );
        let dir = root.to_string_lossy().to_string();
        let path = root.join(".haru/components/card/styles.css");
        assert!(plan_patch(
            &dir,
            "card",
            "styles.css",
            &[change("gap", "8px")],
            Some("deadbeef")
        )
        .is_err());
        let plan = plan_patch(&dir, "card", "styles.css", &[change("gap", "8px")], None).unwrap();
        std::fs::write(&path, ".x { gap: 99px; }").unwrap();
        let error = apply_patch(&dir, &plan.plan_id).unwrap_err();
        assert!(
            error.contains("Hash mismatch") || error.contains("hash mismatch"),
            "{error}"
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn path_escape_and_executable_targets_are_refused() {
        let root = temp_project("plan-escape");
        write_component(
            &root,
            "card",
            &[
                ("styles.css", ".x { padding: 1px; }"),
                ("script.bat", "echo hi"),
            ],
        );
        let dir = root.to_string_lossy().to_string();
        assert!(plan_patch(
            &dir,
            "card",
            "../outside.css",
            &[change("padding", "2px")],
            None
        )
        .is_err());
        assert!(plan_patch(
            &dir,
            "card",
            "C:/Windows/win.ini",
            &[change("padding", "2px")],
            None
        )
        .is_err());
        let error = plan_patch(
            &dir,
            "card",
            "script.bat",
            &[change("padding", "2px")],
            None,
        )
        .unwrap_err();
        assert!(error.contains("non-source"), "{error}");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn existing_design_tokens_are_preferred_for_colours() {
        let root = temp_project("plan-token");
        write_component(
            &root,
            "card",
            &[
                ("index.html", "<div class=\"card\">Hi</div>"),
                (
                    "styles.css",
                    ":root { --brand: #ff0000; --space-2: 8px; }\n.card { color: #123456; padding: 4px; }",
                ),
            ],
        );
        let dir = root.to_string_lossy().to_string();
        let plan = plan_patch(
            &dir,
            "card",
            "styles.css",
            &[change("color", "#ff0000")],
            None,
        )
        .unwrap();
        assert_eq!(plan.edits[0].new_text, "var(--brand)");
        assert_eq!(plan.token_uses[0].token, "--brand");
        let spacing = plan_patch(
            &dir,
            "card",
            "styles.css",
            &[change("padding", "8px")],
            None,
        )
        .unwrap();
        assert_eq!(spacing.edits[0].new_text, "var(--space-2)");
        // A radius token with the same value must not be used for padding.
        write_component(
            &root,
            "card",
            &[(
                "styles.css",
                ":root { --radius: 8px; }\n.card { padding: 4px; }",
            )],
        );
        let no_match = plan_patch(
            &dir,
            "card",
            "styles.css",
            &[change("padding", "8px")],
            None,
        )
        .unwrap();
        assert_eq!(no_match.edits[0].new_text, "8px");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn prop_change_requires_a_unique_attribute() {
        let root = temp_project("plan-prop");
        write_component(
            &root,
            "card",
            &[(
                "Card.tsx",
                "export function Card() {\n  return <Button variant=\"primary\" />;\n}",
            )],
        );
        let dir = root.to_string_lossy().to_string();
        let prop = PatchChange {
            kind: Some("prop".to_string()),
            property: None,
            name: Some("variant".to_string()),
            value: "secondary".to_string(),
            selector: None,
        };
        let plan = plan_patch(&dir, "card", "Card.tsx", &[prop.clone()], None).unwrap();
        assert_eq!(plan.edits[0].new_text, "\"secondary\"");
        std::fs::remove_dir_all(&root).ok();
    }
}
