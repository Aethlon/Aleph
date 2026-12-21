//! Planflow spec artifacts: requirements, system design, design guide, and
//! the task.md breakdown with a queueable task list. Artifacts live under the
//! OS appdata dir (keyed by project hash) - never in the project root.

use serde::{Deserialize, Serialize};
use std::path::Path;
use tauri::AppHandle;

use super::{haru_dir_for_app, haru_dir_local};

const TASK_MD: &str = "task.md";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskEntry {
    pub index: usize,
    pub title: String,
    pub status: String,
    pub requirements: String,
    pub depends: Vec<usize>,
}

/// Strip synthetic attachment preambles prepended by the UI before building a
/// human-readable plan title or artifact heading.
pub fn strip_attachment_preamble(raw: &str) -> String {
    let mut kept = Vec::new();
    let mut in_attach_block = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("attached images") || lower.starts_with("attached files") {
            in_attach_block = true;
            continue;
        }
        if in_attach_block {
            if trimmed.starts_with("- ") || trimmed.is_empty() {
                if trimmed.is_empty() {
                    in_attach_block = false;
                }
                continue;
            }
            in_attach_block = false;
        }
        kept.push(line);
    }
    let cleaned = kept.join("\n").trim().to_string();
    if cleaned.is_empty() {
        raw.trim().to_string()
    } else {
        cleaned
    }
}

/// Write the spec artifact set. Existing files are never overwritten so a
/// running plan survives restarts and agent turns. Production path - appdata.
pub fn generate_artifacts(
    app_handle: &AppHandle,
    dir: &str,
    goal: &str,
) -> Result<Vec<String>, String> {
    generate_artifacts_with_tasks(app_handle, dir, goal, &[])
}

/// Write the spec artifact set with an optional caller-drafted list of
/// task-specific steps instead of the static fallback breakdown.
pub fn generate_artifacts_with_tasks(
    app_handle: &AppHandle,
    dir: &str,
    goal: &str,
    custom_tasks: &[TaskEntry],
) -> Result<Vec<String>, String> {
    let haru = haru_dir_for_app(app_handle, dir)?;
    let clean_goal = strip_attachment_preamble(goal);
    generate_artifacts_into_with_tasks(&haru, &clean_goal, custom_tasks)
}

/// Legacy path used by the verification binary only - writes into a local
/// `.haru/` under the given dir (a temp fixture, never a real project).
pub fn generate_artifacts_dir(dir: &str, goal: &str) -> Result<Vec<String>, String> {
    let haru = haru_dir_local(dir)?;
    let clean_goal = strip_attachment_preamble(goal);
    generate_artifacts_into(&haru, &clean_goal)
}

fn extract_feature_header(content: &str) -> Option<String> {
    content
        .lines()
        .find_map(|line| line.trim().strip_prefix("**Feature:**"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn is_untouched_or_stale(haru: &Path, goal: &str, has_custom_tasks: bool) -> bool {
    let task_path = haru.join(TASK_MD);
    let Ok(existing) = std::fs::read_to_string(&task_path) else {
        return true;
    };
    let parsed = parse_tasks(&existing);
    let all_pending = parsed.is_empty() || parsed.iter().all(|t| t.status == "pending");
    if !all_pending {
        return false;
    }
    if has_custom_tasks {
        return true;
    }
    let prev_goal = extract_feature_header(&existing).unwrap_or_default();
    prev_goal != goal.trim()
}

#[cfg(test)]
fn should_refresh_untouched_plan(haru: &Path, goal: &str) -> bool {
    is_untouched_or_stale(haru, goal, false)
}

fn generate_artifacts_into(haru: &Path, goal: &str) -> Result<Vec<String>, String> {
    generate_artifacts_into_with_tasks(haru, goal, &[])
}

fn normalize_custom_tasks(custom_tasks: &[TaskEntry]) -> Vec<TaskEntry> {
    custom_tasks
        .iter()
        .enumerate()
        .filter(|(_, task)| !task.title.trim().is_empty())
        .map(|(idx, task)| {
            let max_dep = idx;
            let depends = task
                .depends
                .iter()
                .copied()
                .filter(|&d| d >= 1 && d <= max_dep)
                .collect::<Vec<_>>();
            let depends = if depends.is_empty() && idx > 0 {
                vec![idx]
            } else {
                depends
            };
            TaskEntry {
                index: idx + 1,
                title: task.title.trim().to_string(),
                status: if task.status.trim().is_empty() {
                    "pending".to_string()
                } else {
                    task.status.trim().to_string()
                },
                requirements: task.requirements.trim().to_string(),
                depends,
            }
        })
        .collect()
}

fn generate_artifacts_into_with_tasks(
    haru: &Path,
    goal: &str,
    custom_tasks: &[TaskEntry],
) -> Result<Vec<String>, String> {
    let clean = strip_attachment_preamble(goal);
    let goal = if clean.is_empty() {
        "Current task"
    } else {
        clean.as_str()
    };
    let normalized = normalize_custom_tasks(custom_tasks);
    let refresh = is_untouched_or_stale(haru, goal, !normalized.is_empty());
    let task_content = if normalized.is_empty() {
        task_md(goal)
    } else {
        render_tasks(goal, &normalized)
    };
    let docs: Vec<(&str, String)> = vec![
        ("requirements.md", requirements_md_for(goal, &normalized)),
        ("system_design.md", system_design_md_for(goal, &normalized)),
        ("design_guide.md", design_guide_md()),
        (TASK_MD, task_content),
    ];
    let mut written = Vec::new();
    for (name, content) in docs {
        let path = haru.join(name);
        let overwrite = refresh && name != "design_guide.md";
        if !path.exists() || overwrite {
            std::fs::write(&path, content).map_err(|e| format!("write {name} failed: {e}"))?;
        }
        written.push(format!("planflow/{}", name));
    }
    Ok(written)
}

fn requirements_md_for(goal: &str, tasks: &[TaskEntry]) -> String {
    if tasks.is_empty() {
        return requirements_md(goal);
    }
    let criteria: String = tasks
        .iter()
        .map(|t| {
            format!(
                "- [ ] {}: {}",
                t.title,
                t.requirements.lines().next().unwrap_or("Complete step")
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "# Requirements\n\n**Goal:** {goal}\n\n## Tailored Acceptance Criteria\n{criteria}\n\n## Out of scope (explicitly)\n- Changes unrelated to this request\n"
    )
}

fn system_design_md_for(goal: &str, tasks: &[TaskEntry]) -> String {
    if tasks.is_empty() {
        return system_design_md(goal);
    }
    let steps: String = tasks
        .iter()
        .map(|t| {
            format!(
                "- Step {}: {} — {}",
                t.index,
                t.title,
                t.requirements.replace('\n', "; ")
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("# System Design\n\n**Feature:** {goal}\n\n## Planned Steps\n{steps}\n")
}

fn requirements_md(goal: &str) -> String {
    format!(
        "# Requirements\n\n**Goal:** {goal}\n\n> Short and simple. The agent refines these into\n> concrete acceptance criteria before building.\n\n## Must-have\n- [ ] Scope the feature end to end\n- [ ] Core behavior works for the happy path\n- [ ] Errors and edge cases handled\n- [ ] Covered by tests where a contract exists\n\n## Nice-to-have\n- [ ] Polish and documentation\n\n## Out of scope (explicitly)\n- (Add here anything this task must NOT do)\n"
    )
}

fn system_design_md(goal: &str) -> String {
    format!(
        "# System Design\n\n**Feature:** {goal}\n\n## Architecture\n- (Sketch the modules / files this touches)\n\n## Data flow\n- (Inputs -> processing -> outputs)\n\n## Integration points\n- (Existing APIs, LSP, indexer, memory, UI panels)\n\n## Risks\n- (What could break; how to verify)\n"
    )
}

fn design_guide_md() -> String {
    "# Design Guide\n\n## Component reuse mandate (UI work)\n- Prefer existing primitives in `apps/desktop/src/components/ui/*` (shadcn-style).\n- When a requirement maps to a standard shadcn/ui component (button, dialog, sheet, tabs, dropdown-menu, command palette, popover, tooltip, etc.), install it via `npx shadcn@latest add <name>` instead of hand-building.\n- Prefer ReactBits (reactbits.dev) animation and pattern components for motion-heavy UI instead of hand-rolled effects.\n- Never hand-build a primitive that already exists in shadcn/ui or in this repo.\n- Match the existing TYDL design tokens (`apps/desktop/src/styles/tokens.css`) and theme system.\n\n## Rules\n- Keep components small and typed (strict TypeScript).\n- No comments unless the surrounding code already uses them.\n- Reuse the existing zustand stores; add new store slices only when needed.\n".to_string()
}

fn task_md(goal: &str) -> String {
    format!(
        "# Task Breakdown\n\n**Feature:** {goal}\n\n> Queued tasks start with `- [ ]` and are worked one at a time.\n> Update status to `- [x]` when done. Tasks can be queued with\n> requirements while others are running.\n\n## Task 1: Understand and verify current state\nStatus: pending\nDepends: (none)\nRequirements:\n- Read the affected code paths and confirm the current behavior\n- Note existing tests and conventions\n\n## Task 2: Design and scaffold\nStatus: pending\nDepends: 1\nRequirements:\n- Finalize the design from system_design.md\n- Prepare the files / components to touch\n\n## Task 3: Implement core\nStatus: pending\nDepends: 2\nRequirements:\n- Implement the core behavior per requirements.md\n- Prefer existing ui/ components and shadcn/reactbits for any UI\n\n## Task 4: Tests and verification\nStatus: pending\nDepends: 3\nRequirements:\n- Add or update tests\n- Run the relevant test and build commands\n\n## Task 5: Polish and final review\nStatus: pending\nDepends: 4\nRequirements:\n- Clean up, verify against requirements.md acceptance criteria\n- Update .haru docs where behavior changed\n"
    )
}

fn parse_tasks(content: &str) -> Vec<TaskEntry> {
    let mut tasks = Vec::new();
    for block in content.split("\n## ") {
        if !block.trim().is_empty() && block.contains("Status:") {
            let lines: Vec<&str> = block.lines().collect();
            let raw_title = lines.first().map(|l| l.trim()).unwrap_or("");
            // The heading is `Task <n>: <title>`; store the title itself so a
            // re-render does not produce `Task 4: Task 4: ...`.
            let title = raw_title
                .strip_prefix("Task ")
                .and_then(|rest| rest.split_once(": ").map(|(_, title)| title))
                .unwrap_or(raw_title)
                .to_string();
            let mut status = "pending".to_string();
            let mut requirements = String::new();
            let mut depends: Vec<usize> = Vec::new();
            let mut in_reqs = false;
            for line in &lines[1..] {
                let l = line.trim();
                if l.starts_with("Status:") {
                    status = l.trim_start_matches("Status:").trim().to_string();
                } else if l.starts_with("Depends:") {
                    let rest = l.trim_start_matches("Depends:").trim();
                    if rest != "(none)" && !rest.is_empty() {
                        depends = rest
                            .split(|c: char| !c.is_ascii_digit())
                            .filter_map(|s| s.parse::<usize>().ok())
                            .collect();
                    }
                } else if l == "Requirements:" {
                    in_reqs = true;
                } else if in_reqs {
                    if l.starts_with('-') {
                        requirements.push_str(l.trim_start_matches('-').trim());
                        requirements.push('\n');
                    } else {
                        in_reqs = false;
                    }
                } else if l.starts_with("- [x]") {
                    status = "done".to_string();
                } else if l.starts_with("- [ ]") && status == "pending" {
                    status = "queued".to_string();
                }
            }
            tasks.push(TaskEntry {
                index: tasks.len() + 1,
                title,
                status,
                requirements: requirements.trim().to_string(),
                depends,
            });
        }
    }
    tasks
}

fn render_tasks(goal: &str, tasks: &[TaskEntry]) -> String {
    let mut out = format!("# Task Breakdown\n\n**Feature:** {goal}\n\n");
    for t in tasks {
        out.push_str(&format!(
            "## Task {}: {}\nStatus: {}\nDepends: {}\nRequirements:\n",
            t.index,
            t.title,
            t.status,
            if t.depends.is_empty() {
                "(none)".to_string()
            } else {
                t.depends
                    .iter()
                    .map(|d| d.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        ));
        for req in t.requirements.lines().filter(|l| !l.trim().is_empty()) {
            out.push_str(&format!("- {}\n", req.trim()));
        }
        out.push('\n');
    }
    out
}

/// Rewrite the plan after edits or a reorder.
///
/// Dependencies are remapped through the old index -> new index map, so dragging
/// a task does not silently point it at the wrong predecessor. Dependencies on
/// removed tasks are dropped.
pub fn save_tasks(
    app_handle: &AppHandle,
    dir: &str,
    goal: &str,
    mut tasks: Vec<TaskEntry>,
) -> Result<Vec<TaskEntry>, String> {
    let goal = if goal.trim().is_empty() {
        "Current plan"
    } else {
        goal.trim()
    };
    let mut old_to_new = std::collections::HashMap::new();
    for (i, task) in tasks.iter().enumerate() {
        old_to_new.insert(task.index, i + 1);
    }
    for (i, task) in tasks.iter_mut().enumerate() {
        task.index = i + 1;
        task.depends = task
            .depends
            .iter()
            .filter_map(|old| old_to_new.get(old).copied())
            .collect();
    }
    let content = render_tasks(goal, &tasks);
    let path = haru_dir_for_app(app_handle, dir)?.join(TASK_MD);
    std::fs::write(&path, &content).map_err(|e| format!("write {TASK_MD} failed: {e}"))?;
    Ok(parse_tasks(&content))
}

pub fn list_tasks(app_handle: &AppHandle, dir: &str) -> Result<Vec<TaskEntry>, String> {
    let path = haru_dir_for_app(app_handle, dir)?.join(TASK_MD);
    let content = std::fs::read_to_string(&path).unwrap_or_default();
    Ok(parse_tasks(&content))
}

pub fn queue_task(
    app_handle: &AppHandle,
    dir: &str,
    title: &str,
    requirements: &str,
    depends: &Option<String>,
) -> Result<Vec<TaskEntry>, String> {
    let mut tasks = list_tasks(app_handle, dir)?;
    let depends_idx: Vec<usize> = depends
        .as_deref()
        .unwrap_or("")
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|s| s.parse::<usize>().ok())
        .collect();
    tasks.push(TaskEntry {
        index: tasks.len() + 1,
        title: title.to_string(),
        status: "queued".to_string(),
        requirements: requirements.to_string(),
        depends: depends_idx,
    });
    let path = haru_dir_for_app(app_handle, dir)?.join(TASK_MD);
    write_tasks(&path, tasks)?;
    list_tasks(app_handle, dir)
}

pub fn set_task_status(
    app_handle: &AppHandle,
    dir: &str,
    index: usize,
    status: &str,
) -> Result<Vec<TaskEntry>, String> {
    let mut tasks = list_tasks(app_handle, dir)?;
    if index == 0 || index > tasks.len() {
        return Err(format!("no task at index {}", index));
    }
    tasks[index - 1].status = status.to_string();
    let path = haru_dir_for_app(app_handle, dir)?.join(TASK_MD);
    write_tasks(&path, tasks)?;
    list_tasks(app_handle, dir)
}

fn write_tasks(path: &Path, tasks: Vec<TaskEntry>) -> Result<(), String> {
    let goal = tasks
        .first()
        .map(|_| "ongoing feature".to_string())
        .unwrap_or_default();
    let content = render_tasks(&goal, &tasks);
    std::fs::write(path, content).map_err(|e| format!("write {} failed: {}", TASK_MD, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_small_vs_large() {
        assert_eq!(
            super::super::classify_task("fix the typo in button"),
            super::super::TaskScale::Small
        );
        assert_eq!(
            super::super::classify_task("change the color of the header"),
            super::super::TaskScale::Small
        );
        assert_eq!(
            super::super::classify_task(
                "create a new landing page website with auth and a backend api"
            ),
            super::super::TaskScale::Large
        );
        assert_eq!(
            super::super::classify_task(
                "implement a full dashboard module with database and design system"
            ),
            super::super::TaskScale::Large
        );
    }

    #[test]
    fn task_md_round_trip() {
        let md = task_md("test feature");
        let tasks = parse_tasks(&md);
        assert_eq!(tasks.len(), 5);
        assert_eq!(tasks[0].status, "pending");
        assert_eq!(tasks[2].depends, vec![2]);
        let rendered = render_tasks("test feature", &tasks);
        let reparsed = parse_tasks(&rendered);
        assert_eq!(reparsed.len(), 5);
        assert_eq!(reparsed[3].title, "Tests and verification");
    }

    #[test]
    fn untouched_stale_plan_refreshes_for_new_goal() {
        let dir = std::env::temp_dir().join(format!("haru-plan-refresh-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        generate_artifacts_into(&dir, "First prompt goal").unwrap();
        assert!(should_refresh_untouched_plan(&dir, "Second prompt goal"));
        generate_artifacts_into(&dir, "Second prompt goal").unwrap();
        let content = std::fs::read_to_string(dir.join(TASK_MD)).unwrap();
        assert!(content.contains("**Feature:** Second prompt goal"));

        // Mark one task queued -> active plans must NOT be overwritten
        let mut tasks = parse_tasks(&content);
        tasks[0].status = "queued".to_string();
        std::fs::write(
            dir.join(TASK_MD),
            render_tasks("Second prompt goal", &tasks),
        )
        .unwrap();
        assert!(!should_refresh_untouched_plan(&dir, "Third prompt goal"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tailored_tasks_persist_and_strip_attachment_preamble() {
        let dir = std::env::temp_dir().join(format!("haru-plan-tailored-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let raw_goal = "Attached images (included with this message as vision inputs):\n- .haru/attachments/img.png\n\nRedesign the browser navigation bar";
        let custom = vec![
            TaskEntry {
                index: 1,
                title: "Inspect BrowserPanel navigation markup and CSS tokens".to_string(),
                status: "pending".to_string(),
                requirements: "Read frontend browser panel toolbar and URL input layout"
                    .to_string(),
                depends: vec![],
            },
            TaskEntry {
                index: 2,
                title: "Build updated address pill and tab controls".to_string(),
                status: "pending".to_string(),
                requirements: "Implement sleek tab strip, SSL badge, and quick actions".to_string(),
                depends: vec![1],
            },
        ];
        generate_artifacts_into_with_tasks(&dir, raw_goal, &custom).unwrap();
        let content = std::fs::read_to_string(dir.join(TASK_MD)).unwrap();
        assert!(content.contains("**Feature:** Redesign the browser navigation bar"));
        assert!(!content.contains(".haru/attachments/img.png"));
        let parsed = parse_tasks(&content);
        assert_eq!(parsed.len(), 2);
        assert_eq!(
            parsed[0].title,
            "Inspect BrowserPanel navigation markup and CSS tokens"
        );
        assert_eq!(parsed[1].depends, vec![1]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
