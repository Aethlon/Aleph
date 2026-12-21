use crate::retrieval::evidence_node::EvidenceKind;
use crate::retrieval::evidence_node::EvidenceNode;
use crate::retrieval::query_analysis::TaskType;
use std::collections::HashMap;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CompressedSegment {
    pub file_path: String,
    pub line_start: usize,
    pub line_end: usize,
    pub content: String,
    pub provenance: String,
}

pub fn compress_evidence(nodes: &[EvidenceNode], task_type: &TaskType) -> Vec<CompressedSegment> {
    let mut files_segments: HashMap<String, Vec<&EvidenceNode>> = HashMap::new();
    for node in nodes {
        files_segments
            .entry(node.file_path.clone())
            .or_default()
            .push(node);
    }

    let mut result = Vec::new();

    for (file_path, mut file_nodes) in files_segments {
        file_nodes.sort_by_key(|n| n.line_start);

        let mut merged: Vec<CompressedSegment> = Vec::new();
        for node in file_nodes {
            let mut content = node.content.as_ref().cloned().unwrap_or_default();
            let mut line_start = node.line_start;
            let mut line_end = node.line_end;

            // If it's a file node and task is Explain/Search, load raw header instead of summary
            if node.kind == EvidenceKind::File
                && matches!(task_type, TaskType::Explain | TaskType::Search)
            {
                if let Ok(raw_content) = std::fs::read_to_string(&file_path) {
                    let lines: Vec<&str> = raw_content.lines().collect();
                    let end_line = 50.min(lines.len());
                    if end_line > 0 {
                        content = lines[0..end_line].join("\n");
                        line_start = 1;
                        line_end = end_line;
                    }
                }
            }

            if content.is_empty() {
                continue;
            }

            if merged.is_empty() {
                merged.push(CompressedSegment {
                    file_path: file_path.clone(),
                    line_start,
                    line_end,
                    content,
                    provenance: node.provenance.clone(),
                });
            } else {
                let last = merged.last_mut().unwrap();
                if line_start <= last.line_end + 1 {
                    last.line_end = last.line_end.max(line_end);
                    if let Ok(raw_content) = std::fs::read_to_string(&file_path) {
                        let lines: Vec<&str> = raw_content.lines().collect();
                        if last.line_start <= lines.len() {
                            let end = last.line_end.min(lines.len());
                            last.content = lines[last.line_start - 1..end].join("\n");
                        }
                    } else {
                        last.content = format!("{}\n// ...\n{}", last.content, content);
                    }
                    if !last.provenance.contains(&node.provenance) {
                        last.provenance = format!("{},{}", last.provenance, node.provenance);
                    }
                } else {
                    merged.push(CompressedSegment {
                        file_path: file_path.clone(),
                        line_start,
                        line_end,
                        content,
                        provenance: node.provenance.clone(),
                    });
                }
            }
        }
        result.extend(merged);
    }

    result
}
