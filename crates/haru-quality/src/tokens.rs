//! Design-token drift in changed component styles.
//!
//! The project rule is "never hardcode colours; use `var(--*)` tokens". This
//! check is the machine-readable part of that rule: raw colours, raw `px` font
//! sizes and raw radii in component CSS/TSX. It is strict by default and the
//! baseline turns existing debt into a non-blocking record, which is exactly
//! how `scripts/ui-audit.mjs` ratchets the frontend.

use super::{QualityFinding, QualityLevel};

/// Lines one file may contribute.
const MAX_LINES: usize = 20_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawToken {
    pub rule: &'static str,
    pub line: u32,
    pub literal: String,
}

/// Does this path hold component styling the token rule applies to?
pub fn is_component_file(path: &str) -> bool {
    let lowered = path.to_ascii_lowercase();
    if lowered.contains("/tokens/")
        || lowered.contains("themes")
        || lowered.ends_with("syntax.css")
        || lowered.contains(".test.")
        || lowered.contains(".spec.")
        || lowered.contains("__tests__")
        || lowered.contains("test-utils")
    {
        return false;
    }
    let extension = lowered.rsplit('.').next().unwrap_or("");
    match extension {
        "css" | "scss" | "sass" | "less" => true,
        "tsx" | "jsx" => true,
        "ts" | "js" => {
            lowered.contains("/component")
                || lowered.contains("/ui/")
                || lowered.contains("design-system")
                || lowered.contains("/styles/")
        }
        _ => false,
    }
}

/// Scan one file's text for raw style literals.
pub fn scan_text(_relative: &str, content: &str) -> Vec<RawToken> {
    let mut out = Vec::new();
    for (index, line) in content.lines().take(MAX_LINES).enumerate() {
        let number = (index + 1) as u32;
        let trimmed = line.trim();
        if trimmed.starts_with("//") || trimmed.starts_with('*') || trimmed.starts_with("/*") {
            continue;
        }
        let lowered = line.to_ascii_lowercase();

        if has_colour_context(&lowered) {
            if let Some(literal) = raw_hex_colour(line) {
                out.push(RawToken {
                    rule: "raw_color",
                    line: number,
                    literal,
                });
            } else if let Some(literal) = first_match(line, &["rgba(", "rgb(", "hsla(", "hsl("]) {
                out.push(RawToken {
                    rule: "raw_color",
                    line: number,
                    literal,
                });
            }
        }

        if let Some(literal) = raw_font_size(line) {
            out.push(RawToken {
                rule: "raw_font_size",
                line: number,
                literal,
            });
        }
        if let Some(literal) = raw_radius(line) {
            out.push(RawToken {
                rule: "raw_radius",
                line: number,
                literal,
            });
        }
    }
    out
}

fn has_colour_context(lowered: &str) -> bool {
    [
        "color",
        "background",
        "border",
        "fill",
        "stroke",
        "shadow",
        "gradient",
        "outline",
        "bg-",
    ]
    .iter()
    .any(|needle| lowered.contains(needle))
}

fn raw_hex_colour(line: &str) -> Option<String> {
    let bytes = line.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'#' {
            index += 1;
            continue;
        }
        let start = index;
        index += 1;
        while index < bytes.len() && bytes[index].is_ascii_hexdigit() {
            index += 1;
        }
        let digits = index - start - 1;
        if !matches!(digits, 3 | 4 | 6 | 8) {
            continue;
        }
        let next = bytes.get(index).copied().unwrap_or(b' ');
        if !matches!(
            next,
            b';' | b')' | b',' | b'"' | b'\'' | b' ' | b'\t' | b']'
        ) {
            continue;
        }
        let previous = if start == 0 { b' ' } else { bytes[start - 1] };
        if previous.is_ascii_alphanumeric() || previous == b'&' {
            continue;
        }
        return Some(line[start..index].to_string());
    }
    None
}

fn raw_font_size(line: &str) -> Option<String> {
    let lowered = line.to_ascii_lowercase();
    for marker in ["font-size:", "fontsize:"] {
        if let Some(position) = lowered.find(marker) {
            let rest = line[position + marker.len()..].trim();
            if let Some(literal) = leading_px(rest) {
                return Some(format!("{marker}{literal}"));
            }
        }
    }
    for marker in ["text-[", "text-[length:"] {
        if let Some(position) = lowered.find(marker) {
            let rest = &line[position + marker.len()..];
            if let Some(literal) = leading_px(rest) {
                return Some(format!("{marker}{literal}]"));
            }
        }
    }
    None
}

fn raw_radius(line: &str) -> Option<String> {
    let lowered = line.to_ascii_lowercase();
    for marker in ["border-radius:", "borderradius:"] {
        if let Some(position) = lowered.find(marker) {
            let rest = line[position + marker.len()..].trim();
            let literal: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if !literal.is_empty() {
                return Some(format!("{marker}{literal}"));
            }
        }
    }
    for marker in [
        "rounded-[",
        "rounded-t-[",
        "rounded-b-[",
        "rounded-l-[",
        "rounded-r-[",
    ] {
        if let Some(position) = lowered.find(marker) {
            let rest = &line[position + marker.len()..];
            let literal: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if !literal.is_empty() {
                return Some(format!("{marker}{literal}]"));
            }
        }
    }
    None
}

fn leading_px(text: &str) -> Option<String> {
    let text =
        text.trim_start_matches(|c: char| c.is_whitespace() || c == '\'' || c == '"' || c == '`');
    let digits: String = text
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    if digits.is_empty() {
        return None;
    }
    let rest = &text[digits.len()..];
    if rest.to_ascii_lowercase().starts_with("px") {
        Some(format!("{digits}px"))
    } else {
        None
    }
}

fn first_match(line: &str, needles: &[&str]) -> Option<String> {
    let lowered = line.to_ascii_lowercase();
    needles
        .iter()
        .find(|needle| lowered.contains(*needle))
        .map(|needle| needle.trim_end_matches('(').to_string())
}

/// Turn raw tokens into findings. `level` is the caller's resolved severity
/// (strict by default; advisory in advisory mode).
pub fn findings(relative: &str, raw: &[RawToken], level: QualityLevel) -> Vec<QualityFinding> {
    raw.iter()
        .map(|token| {
            QualityFinding::new(
                token.rule,
                level,
                Some(relative.to_string()),
                Some(token.line),
                format!(
                    "raw style literal `{}` (use a var(--*) token)",
                    token.literal
                ),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_colour_px_and_radius_are_found() {
        let source = r#"
export function Button() {
  return <button style={{ color: '#ff0000', fontSize: '14px', borderRadius: 6 }} />;
}
"#;
        let raw = scan_text("src/components/Button.tsx", source);
        assert!(raw.iter().any(|t| t.rule == "raw_color"), "{raw:#?}");
        assert!(raw.iter().any(|t| t.rule == "raw_font_size"), "{raw:#?}");
        assert!(raw.iter().any(|t| t.rule == "raw_radius"), "{raw:#?}");
    }

    #[test]
    fn css_properties_are_found() {
        let css = ".card {\n  color: #abc;\n  font-size: 12px;\n  border-radius: 4px;\n}\n";
        let raw = scan_text("frontend/src/components/card.css", css);
        assert_eq!(raw.len(), 3, "{raw:#?}");
        assert_eq!(raw[0].line, 2);
        assert_eq!(raw[1].line, 3);
        assert_eq!(raw[2].line, 4);
    }

    #[test]
    fn token_usage_is_clean() {
        let css = ".card {\n  color: var(--text-primary);\n  border-radius: var(--radius-md);\n  font-size: var(--text-sm);\n}\n";
        assert!(scan_text("frontend/src/components/card.css", css).is_empty());
    }

    #[test]
    fn tailwind_arbitrary_values_are_found() {
        let raw = scan_text(
            "src/components/X.tsx",
            "<div className=\"text-[13px] rounded-[8px] bg-[#fff]\" />\n",
        );
        assert!(raw.iter().any(|t| t.rule == "raw_font_size"), "{raw:#?}");
        assert!(raw.iter().any(|t| t.rule == "raw_radius"), "{raw:#?}");
        assert!(raw.iter().any(|t| t.rule == "raw_color"), "{raw:#?}");
    }

    #[test]
    fn theme_and_test_files_are_excluded() {
        for path in [
            "frontend/src/packages/ui/tokens/colors.css",
            "frontend/src/lib/theme/themes.ts",
            "frontend/src/styles/syntax.css",
            "frontend/src/components/Button.test.tsx",
            "frontend/src/__tests__/Button.tsx",
        ] {
            assert!(!is_component_file(path), "{path}");
        }
        assert!(is_component_file("frontend/src/components/Button.tsx"));
        assert!(is_component_file("src/ui/card.css"));
    }

    #[test]
    fn findings_carry_file_and_level() {
        let raw = scan_text(
            "src/components/a.tsx",
            "const x = <div style={{ color: '#123456' }} />;\n",
        );
        let found = findings("src/components/a.tsx", &raw, QualityLevel::Strict);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].file.as_deref(), Some("src/components/a.tsx"));
        assert_eq!(found[0].line, Some(1));
        assert_eq!(found[0].level, QualityLevel::Strict);
    }
}
