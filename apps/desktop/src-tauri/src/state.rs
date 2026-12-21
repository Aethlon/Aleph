use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum CommandStatus {
    Completed(i32),
    Failed(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CommandEvent {
    pub command: String,
    pub working_dir: String,
    pub next_dir: Option<String>,
    pub status: CommandStatus,
    pub stdout: std::collections::VecDeque<String>,
    pub stderr: std::collections::VecDeque<String>,
    pub duration: std::time::Duration,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GitFileEntry {
    pub path: String,
    pub x: char,
    pub y: char,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_file_entry_creation() {
        let entry = GitFileEntry {
            path: "src/main.rs".to_string(),
            x: 'M',
            y: ' ',
        };
        assert_eq!(entry.path, "src/main.rs");
        assert_eq!(entry.x, 'M');
        assert_eq!(entry.y, ' ');
    }

    #[test]
    fn git_file_entry_serialization() {
        let entry = GitFileEntry {
            path: "README.md".to_string(),
            x: 'A',
            y: 'M',
        };
        let json = serde_json::to_string(&entry).unwrap();
        assert!(json.contains("README.md"));
        assert!(json.contains("\"x\""));
        assert!(json.contains("\"y\""));
    }

    #[test]
    fn git_file_entry_serialization_roundtrip() {
        let entry = GitFileEntry {
            path: "lib/utils.ts".to_string(),
            x: '?',
            y: 'D',
        };
        let json = serde_json::to_string(&entry).unwrap();
        let roundtripped: GitFileEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(roundtripped.path, "lib/utils.ts");
        assert_eq!(roundtripped.x, '?');
        assert_eq!(roundtripped.y, 'D');
    }

    #[test]
    fn git_file_entry_empty_path() {
        let entry = GitFileEntry {
            path: "".to_string(),
            x: ' ',
            y: ' ',
        };
        let json = serde_json::to_string(&entry).unwrap();
        let roundtripped: GitFileEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(roundtripped.path, "");
        assert_eq!(roundtripped.x, ' ');
        assert_eq!(roundtripped.y, ' ');
    }

    #[test]
    fn git_file_entry_unicode_path() {
        let entry = GitFileEntry {
            path: "cafe/café.txt".to_string(),
            x: 'M',
            y: ' ',
        };
        let json = serde_json::to_string(&entry).unwrap();
        let roundtripped: GitFileEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(roundtripped.path, "cafe/café.txt");
    }
}
