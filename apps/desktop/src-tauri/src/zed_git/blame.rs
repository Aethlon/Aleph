use std::collections::HashMap;

use crate::zed_git::types::BlameEntry;

const BLAME_PARSE_YIELD_INTERVAL: usize = 512;

pub fn run_blame(file_path: &str) -> Result<Vec<BlameEntry>, String> {
    let path = std::path::Path::new(file_path);
    let dir = path.parent().unwrap_or(std::path::Path::new("."));
    let file_name = path.file_name().unwrap_or_default().to_string_lossy();

    let mut child = crate::zed_git::git_command(&dir.to_string_lossy())
        .args(["blame", "--incremental", "--", &file_name])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to spawn git blame: {}", e))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Failed to capture git blame stdout".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "Failed to capture git blame stderr".to_string())?;

    use std::io::{BufRead, BufReader, Read};

    let read_stdout = std::thread::spawn(move || -> Result<Vec<BlameEntry>, String> {
        let mut parser = GitBlameParser::new();
        let reader = BufReader::new(stdout);
        let mut lines_read = 0;

        for line in reader.lines() {
            let line = line.map_err(|e| format!("Error reading git blame stdout: {}", e))?;
            let line = line.trim_end_matches(&['\r', '\n'][..]).to_string();
            parser.push_line(&line)?;
            lines_read += 1;

            if lines_read % BLAME_PARSE_YIELD_INTERVAL == 0 {
                std::thread::yield_now();
            }
        }

        Ok(parser.entries)
    });

    let read_stderr = std::thread::spawn(move || -> Result<String, String> {
        let mut stderr_output = String::new();
        BufReader::new(stderr)
            .read_to_string(&mut stderr_output)
            .map_err(|e| format!("Error reading git blame stderr: {}", e))?;
        Ok(stderr_output)
    });

    let status = child
        .wait()
        .map_err(|e| format!("Failed to wait on git blame: {}", e))?;

    let entries = read_stdout
        .join()
        .map_err(|e| format!("Thread join error: {:?}", e))??;
    let stderr_text = read_stderr
        .join()
        .map_err(|e| format!("Thread join error: {:?}", e))??;

    if !status.success() {
        let trimmed = stderr_text.trim();
        if trimmed.contains("fatal: no such ref: HEAD") || trimmed.contains("fatal: no such path") {
            return Ok(Vec::new());
        }
        return Err(format!("git blame failed: {}", stderr_text));
    }

    Ok(entries)
}

struct GitBlameParser {
    entries: Vec<BlameEntry>,
    index: HashMap<String, usize>,
    current_entry: Option<BlameEntry>,
}

impl GitBlameParser {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            index: HashMap::default(),
            current_entry: None,
        }
    }

    fn push_line(&mut self, line: &str) -> Result<(), String> {
        let mut done = false;

        match &mut self.current_entry {
            None => {
                let mut new_entry = BlameEntry::new_from_blame_line(line)?;

                if let Some(existing_entry) = self
                    .index
                    .get(&new_entry.sha)
                    .and_then(|slot| self.entries.get(*slot))
                {
                    new_entry.author.clone_from(&existing_entry.author);
                    new_entry
                        .author_mail
                        .clone_from(&existing_entry.author_mail);
                    new_entry.author_time = existing_entry.author_time;
                    new_entry.author_tz.clone_from(&existing_entry.author_tz);
                    new_entry.committer.clone_from(&existing_entry.committer);
                    new_entry
                        .committer_mail
                        .clone_from(&existing_entry.committer_mail);
                    new_entry.committer_time = existing_entry.committer_time;
                    new_entry
                        .committer_tz
                        .clone_from(&existing_entry.committer_tz);
                    new_entry.summary.clone_from(&existing_entry.summary);
                }

                self.current_entry.replace(new_entry);
            }
            Some(entry) => {
                let Some((key, value)) = line.split_once(' ') else {
                    return Ok(());
                };
                let is_committed = !entry.sha.chars().all(|c| c == '0');
                match key {
                    "filename" => {
                        entry.filename = value.into();
                        done = true;
                    }
                    "previous" => entry.previous = Some(value.into()),
                    "summary" if is_committed => entry.summary = Some(value.into()),
                    "author" if is_committed => entry.author = Some(value.into()),
                    "author-mail" if is_committed => entry.author_mail = Some(value.into()),
                    "author-time" if is_committed => {
                        entry.author_time = Some(
                            value
                                .parse::<i64>()
                                .map_err(|e| format!("Invalid author-time: {}", e))?,
                        )
                    }
                    "author-tz" if is_committed => entry.author_tz = Some(value.into()),
                    "committer" if is_committed => entry.committer = Some(value.into()),
                    "committer-mail" if is_committed => entry.committer_mail = Some(value.into()),
                    "committer-time" if is_committed => {
                        entry.committer_time = Some(
                            value
                                .parse::<i64>()
                                .map_err(|e| format!("Invalid committer-time: {}", e))?,
                        )
                    }
                    "committer-tz" if is_committed => entry.committer_tz = Some(value.into()),
                    _ => {}
                }
            }
        };

        if done {
            self.push_current_entry();
        }

        Ok(())
    }

    fn push_current_entry(&mut self) {
        let Some(entry) = self.current_entry.take() else {
            return;
        };

        self.index.insert(entry.sha.clone(), self.entries.len());

        if !entry.sha.chars().all(|c| c == '0') {
            self.entries.push(entry);
        }
    }
}

impl BlameEntry {
    fn new_from_blame_line(line: &str) -> Result<BlameEntry, String> {
        let mut parts = line.split_whitespace();

        let sha = parts
            .next()
            .ok_or_else(|| "Missing SHA in blame line".to_string())?
            .to_string();

        let original_line_number = parts
            .next()
            .and_then(|l| l.parse::<u32>().ok())
            .ok_or_else(|| "Missing original line number".to_string())?;

        let final_line_number = parts
            .next()
            .and_then(|l| l.parse::<u32>().ok())
            .ok_or_else(|| "Missing final line number".to_string())?;

        let line_count = parts
            .next()
            .and_then(|l| l.parse::<u32>().ok())
            .ok_or_else(|| "Missing line count".to_string())?;

        let start_line = final_line_number.saturating_sub(1) as usize;
        let end_line = start_line + line_count as usize;

        Ok(BlameEntry {
            sha,
            start_line,
            end_line,
            original_line_number,
            author: None,
            author_mail: None,
            author_time: None,
            author_tz: None,
            committer: None,
            committer_mail: None,
            committer_time: None,
            committer_tz: None,
            summary: None,
            previous: None,
            filename: String::new(),
        })
    }
}
