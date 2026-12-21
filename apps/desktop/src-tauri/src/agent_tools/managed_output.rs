use anyhow::Result;
use std::fs;
use std::path::PathBuf;
use uuid::Uuid;

pub struct ManagedToolOutput {
    pub is_truncated: bool,
    pub preview_text: String,
    pub managed_file_path: Option<String>,
}

pub struct OutputSpiller {
    pub storage_dir: PathBuf,
    pub max_lines: usize,
    pub max_bytes: usize,
}

impl OutputSpiller {
    pub fn new(sandbox_root: &str) -> Self {
        let mut dir = PathBuf::from(sandbox_root);
        dir.push(".haru");
        dir.push("tool-outputs");
        let _ = fs::create_dir_all(&dir);

        Self {
            storage_dir: dir,
            max_lines: 300,
            max_bytes: 32 * 1024, // 32KB preview limit
        }
    }

    pub fn process_output(&self, raw_text: &str) -> Result<ManagedToolOutput> {
        let lines: Vec<&str> = raw_text.lines().collect();
        let bytes_len = raw_text.len();

        if lines.len() <= self.max_lines && bytes_len <= self.max_bytes {
            return Ok(ManagedToolOutput {
                is_truncated: false,
                preview_text: raw_text.to_string(),
                managed_file_path: None,
            });
        }

        // Output exceeds limit -> Spill raw output to disk
        let file_id = Uuid::new_v4().to_string();
        let mut file_path = self.storage_dir.clone();
        file_path.push(format!("{}.log", file_id));
        fs::write(&file_path, raw_text)?;

        // Build head + tail preview for model context
        let head_count = self.max_lines / 2;
        let tail_count = self.max_lines / 2;

        let head_lines: Vec<&str> = lines.iter().take(head_count).cloned().collect();
        let tail_lines: Vec<&str> = lines.iter().rev().take(tail_count).rev().cloned().collect();

        let path_str = file_path.to_string_lossy().to_string();
        let preview = format!(
            "{}\n\n... [OUTPUT TRUNCATED: {} total lines ({} KB). Full log saved to: {}] ...\n\n{}",
            head_lines.join("\n"),
            lines.len(),
            bytes_len / 1024,
            path_str,
            tail_lines.join("\n")
        );

        Ok(ManagedToolOutput {
            is_truncated: true,
            preview_text: preview,
            managed_file_path: Some(path_str),
        })
    }
}
