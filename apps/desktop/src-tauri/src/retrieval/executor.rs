use crate::agent_tools::{agent_grep, agent_read_file, agent_read_lines, check_scope, clean};
use crate::retrieval::planner::{ExecutionStep, StepKind};
use serde::{Deserialize, Serialize};
use std::fs;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StepExecutionResult {
    pub success: bool,
    pub output: String,
    pub error: Option<String>,
}

#[tauri::command]
pub async fn execute_step(
    app_handle: tauri::AppHandle,
    sandbox_root: String,
    step: ExecutionStep,
    patch_content: Option<String>,
    custom_command: Option<String>,
    start_line: Option<usize>,
    end_line: Option<usize>,
) -> Result<StepExecutionResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        execute_step_inner(
            &app_handle,
            sandbox_root,
            step,
            patch_content,
            custom_command,
            start_line,
            end_line,
        )
    })
    .await
    .map_err(|e| format!("execute_step join failed: {}", e))?
}

pub fn execute_step_inner(
    app_handle: &tauri::AppHandle,
    sandbox_root: String,
    step: ExecutionStep,
    patch_content: Option<String>,
    custom_command: Option<String>,
    start_line: Option<usize>,
    end_line: Option<usize>,
) -> Result<StepExecutionResult, String> {
    let conn = crate::indexer::db::get_db_connection(app_handle, &sandbox_root).ok();
    execute_step_core(
        conn.as_deref(),
        sandbox_root,
        step,
        patch_content,
        custom_command,
        start_line,
        end_line,
    )
}

pub fn execute_step_core(
    conn: Option<&rusqlite::Connection>,
    sandbox_root: String,
    step: ExecutionStep,
    patch_content: Option<String>,
    custom_command: Option<String>,
    start_line: Option<usize>,
    end_line: Option<usize>,
) -> Result<StepExecutionResult, String> {
    let root_path = clean(&sandbox_root);
    if !root_path.exists() {
        return Err(format!(
            "Sandbox root directory does not exist: {}",
            sandbox_root
        ));
    }

    match step.kind {
        StepKind::ReadFile => {
            let file_path = step.target_file.ok_or_else(|| "target_file is required for ReadFile".to_string())?;
            match futures::executor::block_on(agent_read_file(sandbox_root, file_path, None)) {
                Ok(res) => Ok(StepExecutionResult {
                    success: true,
                    output: res.content,
                    error: None,
                }),
                Err(e) => Ok(StepExecutionResult {
                    success: false,
                    output: String::new(),
                    error: Some(e),
                }),
            }
        }
        StepKind::ReadLines => {
            let file_path = step.target_file.ok_or_else(|| "target_file is required for ReadLines".to_string())?;
            let start = start_line.unwrap_or(1);
            let end = end_line.unwrap_or(100);
            match futures::executor::block_on(agent_read_lines(sandbox_root, file_path, start, end)) {
                Ok(res) => Ok(StepExecutionResult {
                    success: true,
                    output: res.content,
                    error: None,
                }),
                Err(e) => Ok(StepExecutionResult {
                    success: false,
                    output: String::new(),
                    error: Some(e),
                }),
            }
        }
        StepKind::SearchReferences => {
            let symbol = step.target_symbol.ok_or_else(|| "target_symbol is required for SearchReferences".to_string())?;
            match futures::executor::block_on(agent_grep(sandbox_root.clone(), symbol, sandbox_root, Some(true), None)) {
                Ok(res) => {
                    let mut formatted = Vec::new();
                    for m in res.matches {
                        formatted.push(format!("{}:{}: {}", m.path, m.line_number, m.line));
                    }
                    Ok(StepExecutionResult {
                        success: true,
                        output: formatted.join("\n"),
                        error: None,
                    })
                }
                Err(e) => Ok(StepExecutionResult {
                    success: false,
                    output: String::new(),
                    error: Some(e),
                }),
            }
        }
        StepKind::SearchDependencies => {
            let file_path = step.target_file.ok_or_else(|| "target_file is required for SearchDependencies".to_string())?;
            let p = clean(&file_path);
            check_scope(&p, &sandbox_root)?;

            if !p.exists() {
                return Ok(StepExecutionResult {
                    success: false,
                    output: String::new(),
                    error: Some(format!("File not found: {}", file_path)),
                });
            }

            let mut db_deps = Vec::new();
            if let Some(c) = conn {
                let q = "
                    SELECT i.name, i.source
                    FROM imports i
                    JOIN files f ON i.file_id = f.id
                    WHERE f.path = ?1
                ";
                if let Ok(mut stmt) = c.prepare(q) {
                    if let Ok(mut rows) = stmt.query(rusqlite::params![file_path]) {
                        while let Ok(Some(row)) = rows.next() {
                            let name: String = row.get(0).unwrap_or_default();
                            let source: String = row.get(1).unwrap_or_default();
                            db_deps.push(format!("Import '{}' from '{}'", name, source));
                        }
                    }
                }
            }

            // Fallback to scanning file content line-by-line
            if db_deps.is_empty() {
                if let Ok(content) = fs::read_to_string(&p) {
                    for line in content.lines() {
                        let trimmed = line.trim();
                        if trimmed.starts_with("import ") || trimmed.starts_with("import{") || trimmed.contains("require(") {
                            db_deps.push(trimmed.to_string());
                        }
                    }
                }
            }

            Ok(StepExecutionResult {
                success: true,
                output: db_deps.join("\n"),
                error: None,
            })
        }
        StepKind::GenerateExplanation => {
            let file_str = step.target_file.as_deref().unwrap_or("None");
            let symbol_str = step.target_symbol.as_deref().unwrap_or("None");
            let summary = format!(
                "Formulated explanation structure for execution plan.\nTarget File: {}\nTarget Symbol: {}\nReady for downstream pilot context explanation synthesis.",
                file_str, symbol_str
            );
            Ok(StepExecutionResult {
                success: true,
                output: summary,
                error: None,
            })
        }
        StepKind::CreatePatch => {
            let file_path = step.target_file.ok_or_else(|| "target_file is required for CreatePatch".to_string())?;
            let p = clean(&file_path);
            check_scope(&p, &sandbox_root)?;

            if let Some(patch) = patch_content {
                let is_diff = patch.starts_with("diff ") || patch.contains("--- ") || patch.contains("+++ ");
                if is_diff {
                    let tmp_path = std::env::temp_dir().join(format!("haru_patch_{}.patch", uuid::Uuid::new_v4()));
                    if let Err(e) = fs::write(&tmp_path, patch.as_bytes()) {
                        return Ok(StepExecutionResult {
                            success: false,
                            output: String::new(),
                            error: Some(format!("Failed to write temporary patch file: {}", e)),
                        });
                    }
                    let out = crate::proc::hidden_cmd("git")
                        .args(["apply", "--check", "--ignore-whitespace", &tmp_path.to_string_lossy()])
                        .current_dir(&root_path)
                        .output();
                    let _ = fs::remove_file(&tmp_path);

                    match out {
                        Ok(o) if o.status.success() => {
                            Ok(StepExecutionResult {
                                success: true,
                                output: "Patch format is valid and can be applied cleanly (dry-run passed).".to_string(),
                                error: None,
                            })
                        }
                        Ok(o) => {
                            let err_str = String::from_utf8_lossy(&o.stderr).trim().to_string();
                            Ok(StepExecutionResult {
                                success: false,
                                output: String::new(),
                                error: Some(format!("Patch dry-run check failed: {}", err_str)),
                            })
                        }
                        Err(_e) => {
                            if p.exists() {
                                Ok(StepExecutionResult {
                                    success: true,
                                    output: "Patch created. Git not available to check, but target file exists.".to_string(),
                                    error: None,
                                })
                            } else {
                                Ok(StepExecutionResult {
                                    success: false,
                                    output: String::new(),
                                    error: Some(format!("Target file does not exist: {}", file_path)),
                                })
                            }
                        }
                    }
                } else {
                    Ok(StepExecutionResult {
                        success: true,
                        output: "Replacement patch content staged successfully.".to_string(),
                        error: None,
                    })
                }
            } else {
                Ok(StepExecutionResult {
                    success: false,
                    output: String::new(),
                    error: Some("patch_content is required to CreatePatch".to_string()),
                })
            }
        }
        StepKind::ApplyPatch => {
            let file_path = step.target_file.ok_or_else(|| "target_file is required for ApplyPatch".to_string())?;
            let p = clean(&file_path);
            check_scope(&p, &sandbox_root)?;

            if let Some(patch) = patch_content {
                let is_diff = patch.starts_with("diff ") || patch.contains("--- ") || patch.contains("+++ ");
                if is_diff {
                    let tmp_path = std::env::temp_dir().join(format!("haru_patch_{}.patch", uuid::Uuid::new_v4()));
                    if let Err(e) = fs::write(&tmp_path, patch.as_bytes()) {
                        return Ok(StepExecutionResult {
                            success: false,
                            output: String::new(),
                            error: Some(format!("Failed to write temporary patch file: {}", e)),
                        });
                    }
                    let out = crate::proc::hidden_cmd("git")
                        .args(["apply", "--ignore-whitespace", &tmp_path.to_string_lossy()])
                        .current_dir(&root_path)
                        .output();
                    let _ = fs::remove_file(&tmp_path);

                    match out {
                        Ok(o) if o.status.success() => {
                            Ok(StepExecutionResult {
                                success: true,
                                output: "Patch applied successfully to working tree.".to_string(),
                                error: None,
                            })
                        }
                        Ok(o) => {
                            let err_str = String::from_utf8_lossy(&o.stderr).trim().to_string();
                            Ok(StepExecutionResult {
                                success: false,
                                output: String::new(),
                                error: Some(format!("Failed to apply patch via git: {}", err_str)),
                            })
                        }
                        Err(e) => {
                            Ok(StepExecutionResult {
                                success: false,
                                output: String::new(),
                                error: Some(format!("git command not found or failed: {}", e)),
                            })
                        }
                    }
                } else {
                    if let Some(parent) = p.parent() {
                        if let Err(e) = fs::create_dir_all(parent) {
                            return Ok(StepExecutionResult {
                                success: false,
                                output: String::new(),
                                error: Some(format!("Failed to create parent directory: {}", e)),
                            });
                        }
                    }
                    match fs::write(&p, patch.as_bytes()) {
                        Ok(_) => Ok(StepExecutionResult {
                            success: true,
                            output: "File written successfully.".to_string(),
                            error: None,
                        }),
                        Err(e) => Ok(StepExecutionResult {
                            success: false,
                            output: String::new(),
                            error: Some(format!("Failed to write file: {}", e)),
                        }),
                    }
                }
            } else {
                Ok(StepExecutionResult {
                    success: false,
                    output: String::new(),
                    error: Some("patch_content is required to ApplyPatch".to_string()),
                })
            }
        }
        StepKind::RunCommand | StepKind::Validate => {
            let command = custom_command
                .or(step.check_command)
                .ok_or_else(|| "command string is required for RunCommand/Validate".to_string())?;

            let (risk, reason) = crate::db::classify_agent_command(&command);
            if matches!(risk, crate::db::CommandRisk::Blocked) {
                return Ok(StepExecutionResult {
                    success: false,
                    output: String::new(),
                    error: Some(format!("Blocked command: {}", reason)),
                });
            }

            let mut cmd = if cfg!(windows) {
                let mut c = crate::proc::hidden_cmd("cmd");
                c.args(["/C", &command]);
                c
            } else {
                let mut c = crate::proc::hidden_cmd("sh");
                c.args(["-c", &command]);
                c
            };

            match cmd.current_dir(&root_path).output() {
                Ok(o) => {
                    let out_str = String::from_utf8_lossy(&o.stdout).to_string();
                    let err_str = String::from_utf8_lossy(&o.stderr).to_string();
                    let combined = if err_str.is_empty() {
                        out_str
                    } else if out_str.is_empty() {
                        err_str
                    } else {
                        format!("STDOUT:\n{}\nSTDERR:\n{}", out_str, err_str)
                    };
                    Ok(StepExecutionResult {
                        success: o.status.success(),
                        output: combined,
                        error: if o.status.success() { None } else { Some("Command exited with non-zero code".to_string()) },
                    })
                }
                Err(e) => Ok(StepExecutionResult {
                    success: false,
                    output: String::new(),
                    error: Some(format!("Failed to spawn command process: {}", e)),
                }),
            }
        }
        StepKind::RetrieveMore => {
            Ok(StepExecutionResult {
                success: true,
                output: "Low confidence fallback active. Please refine search terms or select an alternative context.".to_string(),
                error: None,
            })
        }
        StepKind::Stop => {
            Ok(StepExecutionResult {
                success: true,
                output: "Execution stopped.".to_string(),
                error: None,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retrieval::planner::StepKind;

    fn temp_conn() -> rusqlite::Connection {
        let path =
            std::env::temp_dir().join(format!("haru_executor_test_{}.db", uuid::Uuid::new_v4()));
        let _ = std::fs::remove_file(&path);
        let conn = rusqlite::Connection::open(&path).expect("open temp db");
        crate::db::schema::initialize_all_tables(&conn).expect("init schema");
        conn
    }

    fn test_step(
        kind: StepKind,
        target_file: Option<&str>,
        target_symbol: Option<&str>,
    ) -> ExecutionStep {
        ExecutionStep {
            step_index: 1,
            kind,
            description: "test".to_string(),
            target_file: target_file.map(|s| s.to_string()),
            target_symbol: target_symbol.map(|s| s.to_string()),
            check_command: None,
        }
    }

    #[test]
    fn test_executor_read_file() {
        let conn = temp_conn();
        let dir = std::env::temp_dir().join(format!("haru_test_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();

        let file_path = dir.join("test.txt");
        fs::write(&file_path, b"Hello World from Nori Executor").unwrap();

        let step = test_step(StepKind::ReadFile, Some("test.txt"), None);

        let res = execute_step_core(
            Some(&conn),
            dir.to_string_lossy().to_string(),
            step,
            None,
            None,
            None,
            None,
        )
        .unwrap();

        assert!(res.success);
        assert_eq!(res.output, "Hello World from Nori Executor");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_executor_sandbox_violation() {
        let conn = temp_conn();
        let dir = std::env::temp_dir().join(format!("haru_test_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();

        let step = test_step(StepKind::ReadFile, Some("../outside.txt"), None);

        let res = execute_step_core(
            Some(&conn),
            dir.to_string_lossy().to_string(),
            step,
            None,
            None,
            None,
            None,
        );

        assert!(
            res.is_ok(),
            "expected sandbox violation to be caught gracefully"
        );
        let result = res.unwrap();
        assert!(!result.success, "expected sandbox violation to fail");
        assert!(result
            .error
            .unwrap()
            .contains("outside the project sandbox"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_executor_search_dependencies_uses_index_db() {
        let conn = temp_conn();
        let dir = std::env::temp_dir().join(format!("haru_test_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(dir.join("src")).unwrap();

        let target = dir.join("src/consumer.ts");
        fs::write(&target, "import { helper } from './utils';\n").unwrap();
        let target_str = target.to_string_lossy().to_string();

        let file_id = crate::indexer::db::insert_file(&conn, &target_str, 10, 1, "ts").unwrap();
        crate::indexer::db::insert_import(
            &conn,
            file_id,
            "./utils",
            "helper",
            Some("src/utils.ts"),
        )
        .unwrap();

        let step = test_step(StepKind::SearchDependencies, Some(&target_str), None);

        let res = execute_step_core(
            Some(&conn),
            dir.to_string_lossy().to_string(),
            step,
            None,
            None,
            None,
            None,
        )
        .unwrap();

        assert!(res.success);
        assert!(res.output.contains("Import 'helper' from './utils'"));

        let _ = fs::remove_dir_all(&dir);
    }
}
