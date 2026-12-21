//! ANSI SGR → ratatui spans.
//!
//! `ui.rs` renders to strings carrying 16-colour SGR escapes so the exact same
//! text can go to a pipe unchanged. ratatui needs styled spans instead of
//! escapes, so this module parses the SGR subset the palette emits (plus the
//! usual 256-colour / truecolour forms) and drops every other escape
//! sequence, exactly like [`crate::ui::strip_ansi`].

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

/// Convert one rendered line into a styled ratatui [`Line`].
pub fn ansi_line(text: &str) -> Line<'static> {
    Line::from(ansi_spans(text))
}

/// Split ANSI-styled text into spans. Escape sequences that are not SGR are
/// discarded (they occupy no cells); control characters other than tab are
/// dropped so untrusted model/tool text can never smuggle one through.
pub fn ansi_spans(text: &str) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut style = Style::default();
    let mut segment = String::new();
    let mut chars = text.chars().peekable();

    fn flush(spans: &mut Vec<Span<'static>>, segment: &mut String, style: Style) {
        if segment.is_empty() {
            return;
        }
        spans.push(Span::styled(std::mem::take(segment), style));
    }

    while let Some(c) = chars.next() {
        if c != '\x1b' {
            match c {
                '\t' => segment.push_str("    "),
                c if c.is_control() => {}
                c => segment.push(c),
            }
            continue;
        }
        flush(&mut spans, &mut segment, style);
        match chars.next() {
            Some('[') => {
                // CSI: parameter/intermediate bytes until a final byte.
                let mut params = String::new();
                let mut final_byte = None;
                for n in chars.by_ref() {
                    if ('@'..='~').contains(&n) {
                        final_byte = Some(n);
                        break;
                    }
                    params.push(n);
                }
                if final_byte == Some('m') {
                    apply_sgr(&mut style, &params);
                }
            }
            Some(']') => {
                // OSC: swallow until BEL (or ESC \).
                let mut prev_esc = false;
                for n in chars.by_ref() {
                    if n == '\x07' || (prev_esc && n == '\\') {
                        break;
                    }
                    prev_esc = n == '\x1b';
                }
            }
            _ => {}
        }
    }
    flush(&mut spans, &mut segment, style);
    if spans.is_empty() {
        spans.push(Span::raw(""));
    }
    spans
}

fn apply_sgr(style: &mut Style, params: &str) {
    let codes: Vec<u32> = params
        .split(';')
        .map(|part| part.trim().parse::<u32>().unwrap_or(0))
        .collect();
    if codes.is_empty() {
        *style = Style::default();
        return;
    }
    let mut i = 0usize;
    while i < codes.len() {
        let code = codes[i];
        match code {
            0 => *style = Style::default(),
            1 => *style = style.add_modifier(Modifier::BOLD),
            2 => *style = style.add_modifier(Modifier::DIM),
            3 => *style = style.add_modifier(Modifier::ITALIC),
            4 => *style = style.add_modifier(Modifier::UNDERLINED),
            22 => *style = style.remove_modifier(Modifier::BOLD | Modifier::DIM),
            23 => *style = style.remove_modifier(Modifier::ITALIC),
            24 => *style = style.remove_modifier(Modifier::UNDERLINED),
            30..=37 => *style = style.fg(indexed(code - 30)),
            39 => *style = style.fg(Color::Reset),
            40..=47 => *style = style.bg(indexed(code - 40)),
            49 => *style = style.bg(Color::Reset),
            90..=97 => *style = style.fg(indexed(code - 90 + 8)),
            100..=107 => *style = style.bg(indexed(code - 100 + 8)),
            38 | 48 => {
                let (color, consumed) = extended_color(&codes[i + 1..]);
                match code {
                    38 => *style = style.fg(color),
                    _ => *style = style.bg(color),
                }
                i += consumed;
            }
            _ => {}
        }
        i += 1;
    }
}

/// Parse `5;n` (256-colour) or `2;r;g;b` (truecolour) after a 38/48 code.
/// Returns the colour and how many extra codes were consumed.
fn extended_color(rest: &[u32]) -> (Color, usize) {
    match rest.first() {
        Some(5) => match rest.get(1) {
            Some(index) => (Color::Indexed((*index).min(255) as u8), 2),
            None => (Color::Reset, 1),
        },
        Some(2) => match (rest.get(1), rest.get(2), rest.get(3)) {
            (Some(r), Some(g), Some(b)) => (
                Color::Rgb(
                    (*r).min(255) as u8,
                    (*g).min(255) as u8,
                    (*b).min(255) as u8,
                ),
                4,
            ),
            _ => (Color::Reset, rest.len().min(4)),
        },
        _ => (Color::Reset, 0),
    }
}

/// The 16-colour ANSI index as ratatui colours.
fn indexed(index: u32) -> Color {
    const BASE: [Color; 16] = [
        Color::Black,
        Color::Red,
        Color::Green,
        Color::Yellow,
        Color::Blue,
        Color::Magenta,
        Color::Cyan,
        Color::Gray,
        Color::DarkGray,
        Color::LightRed,
        Color::LightGreen,
        Color::LightYellow,
        Color::LightBlue,
        Color::LightMagenta,
        Color::LightCyan,
        Color::White,
    ];
    BASE.get(index as usize).copied().unwrap_or(Color::Reset)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{self, Palette};

    fn text(spans: &[Span<'_>]) -> String {
        spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn plain_text_is_one_default_span() {
        let spans = ansi_spans("hello");
        assert_eq!(text(&spans), "hello");
        assert_eq!(spans[0].style, Style::default());
    }

    #[test]
    fn bold_and_reset_split_spans() {
        let spans = ansi_spans("\x1b[1mhi\x1b[0m there");
        assert_eq!(text(&spans), "hi there");
        assert!(spans[0].style.add_modifier.contains(Modifier::BOLD));
        assert!(!spans[1].style.add_modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn palette_colours_map_to_ratatui_colours() {
        let spans = ansi_spans(&Palette::COLOUR.green("ok"));
        assert_eq!(spans[0].style.fg, Some(Color::Green));
        let spans = ansi_spans(&Palette::COLOUR.dim("quiet"));
        assert_eq!(spans[0].style.fg, Some(Color::DarkGray));
        let spans = ansi_spans(&Palette::COLOUR.accent("hi"));
        assert_eq!(spans[0].style.fg, Some(Color::Cyan));
    }

    #[test]
    fn non_sgr_escapes_are_dropped_like_strip_ansi() {
        let dirty = "a\x1b[2Jb\x1b]0;title\x07c";
        let spans = ansi_spans(dirty);
        assert_eq!(text(&spans), "abc");
        assert_eq!(ui::strip_ansi(dirty), "abc");
    }

    #[test]
    fn extended_colours_parse() {
        let spans = ansi_spans("\x1b[38;5;196mred\x1b[0m");
        assert_eq!(spans[0].style.fg, Some(Color::Indexed(196)));
        let spans = ansi_spans("\x1b[38;2;10;20;30mrgb\x1b[0m");
        assert_eq!(spans[0].style.fg, Some(Color::Rgb(10, 20, 30)));
    }

    #[test]
    fn inline_markdown_round_trips_to_plain_text() {
        let rendered = ui::render_inline("a **bold** and `code`", Palette::COLOUR);
        let spans = ansi_spans(&rendered);
        assert_eq!(text(&spans), "a bold and code");
        assert!(spans
            .iter()
            .any(|s| s.style.add_modifier.contains(Modifier::BOLD)));
    }

    #[test]
    fn tabs_expand_and_controls_vanish() {
        let spans = ansi_spans("a\tb\x07");
        assert_eq!(text(&spans), "a    b");
    }
}
