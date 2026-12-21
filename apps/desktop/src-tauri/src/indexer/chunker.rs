use super::parser::ParsedSymbol;
use serde::{Deserialize, Serialize};
use std::hash::Hasher;
use twox_hash::XxHash64;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeChunkData {
    pub parent_context: String,
    pub symbol_name: Option<String>,
    pub start_line: usize,
    pub end_line: usize,
    pub content: String,
    pub content_hash: String,
}

pub struct CodeChunker;

impl CodeChunker {
    /// Chunks code content into semantically rich blocks based on AST symbols
    /// or falling back to overlapping window chunks for files without symbol maps.
    pub fn chunk_file(
        file_path: &str,
        content: &str,
        symbols: &[ParsedSymbol],
    ) -> Vec<CodeChunkData> {
        let lines: Vec<&str> = content.lines().collect();
        if lines.is_empty() {
            return Vec::new();
        }

        let mut chunks = Vec::new();

        // 1. If AST symbols exist (functions, classes, structs, impl blocks), create AST chunks
        if !symbols.is_empty() {
            for sym in symbols {
                let start_line = sym.line.max(1);
                let end_line = if sym.end_line >= start_line {
                    sym.end_line.min(lines.len())
                } else {
                    (start_line + 20).min(lines.len())
                };

                let slice_start = start_line - 1;
                let slice_end = end_line;
                let chunk_lines = &lines[slice_start..slice_end];
                let chunk_content = chunk_lines.join("\n");

                let parent_context = match &sym.container {
                    Some(c) => format!(
                        "[File: {} | Container: {} | Symbol: {}]",
                        file_path, c, sym.name
                    ),
                    None => format!(
                        "[File: {} | Symbol: {} ({})]",
                        file_path, sym.name, sym.kind
                    ),
                };

                let content_hash = Self::compute_hash(&chunk_content);

                chunks.push(CodeChunkData {
                    parent_context,
                    symbol_name: Some(sym.name.clone()),
                    start_line,
                    end_line,
                    content: chunk_content,
                    content_hash,
                });
            }
        } else {
            // 2. Fallback: Split into ~35 line sliding window chunks with 10 line overlap
            let chunk_size = 35;
            let overlap = 10;
            let total_lines = lines.len();

            let mut start = 0;
            while start < total_lines {
                let end = (start + chunk_size).min(total_lines);
                let chunk_lines = &lines[start..end];
                let chunk_content = chunk_lines.join("\n");

                let start_line = start + 1;
                let end_line = end;

                let parent_context =
                    format!("[File: {} | Lines {}-{}]", file_path, start_line, end_line);
                let content_hash = Self::compute_hash(&chunk_content);

                chunks.push(CodeChunkData {
                    parent_context,
                    symbol_name: None,
                    start_line,
                    end_line,
                    content: chunk_content,
                    content_hash,
                });

                if end == total_lines {
                    break;
                }
                start += chunk_size - overlap;
            }
        }

        chunks
    }

    fn compute_hash(text: &str) -> String {
        let mut hasher = XxHash64::default();
        hasher.write(text.as_bytes());
        format!("{:016x}", hasher.finish())
    }
}
