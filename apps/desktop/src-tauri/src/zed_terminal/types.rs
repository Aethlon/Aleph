use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerminalSettings {
    pub font_size: f32,
    pub font_family: String,
    pub cursor_style: String,
    pub scrollback_lines: usize,
    pub shell: Option<String>,
}

impl Default for TerminalSettings {
    fn default() -> Self {
        Self {
            font_size: 14.0,
            font_family: "'JetBrains Mono', 'Cascadia Code', monospace".to_string(),
            cursor_style: "block".to_string(),
            scrollback_lines: 5000,
            shell: None,
        }
    }
}
