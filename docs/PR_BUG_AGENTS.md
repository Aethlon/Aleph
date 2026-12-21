# PR and bug agents

HARU ships two built-in background specialists that cover the CodeRabbit-style
review loop and the reproduce-then-fix loop:

| Specialist | `kind` | Role | May edit |
|---|---|---|---|
| `pr-review` | `pr` | Reviews the working-tree diff and reports findings | Nothing (read-only) |
| `bug-hunter` | `bug` | Reproduces a defect, isolates the root cause, fixes it minimally, and proves it | Source and tests only |

The full procedures behind those runs are:

- `apps/desktop/src-tauri/resources/skills/pr-review/SKILL.md`
- `apps/desktop/src-tauri/resources/skills/bug-hunter/SKILL.md`

## Skill discovery and frontmatter

Builtins are compiled into the binary from `apps/desktop/src-tauri/resources/skills` (see
`apps/desktop/src-tauri/src/agent/skills/embedded.rs`), so a clean desktop install has the full
library even though its compile-time manifest path does not exist. The same
embedded catalog backs `haru-server` and the CLI. Adding a markdown file under
`apps/desktop/src-tauri/resources/skills` also means adding it to `embedded.rs`; a test fails
if the two drift.

`apps/desktop/src-tauri/src/agent/skills/loader.rs` discovers every `*.md` directly under a
skills root plus every nested `**/SKILL.md`. Roots, in order:

1. builtin (embedded)
2. user: `~/.haru/skills`, then `~/.agents/skills`
3. workspace: `.haru/skills`, `.agents/skills`, `.opencode/skills`,
   `.claude/skills` under the project root

A harness run indexes the worktree checkout instead of the project root when
one is set: the checkout is what the tools read and write, so it is also the
catalog the run can actually load from. With no worktree, the project root is
the checkout.

Trust is source-based: builtin is trusted and read-only, user skills are trusted
local installs, and workspace skills are untrusted repository content. Later
roots win on a duplicate name **except** when the incoming skill has lower
trust: a user skill colliding with a builtin, or a workspace skill colliding
with a builtin or user skill, is indexed as `<name>__<source>` (for example
`code-review__workspace`) and marked as shadowing the existing skill, so
replacement is visible rather than silent. Load it by its qualified name.

The portable Agent Skills shape and the legacy flat file shape are both read.
Frontmatter fields:

```yaml
---
name: pr-review
description: Use when reviewing a working-tree diff or PR for defects, security, regressions, API breaks, tests, and repo conventions.
user-invocable: true
# Portable fields, optional:
license: MIT
allowed-tools: Read, Grep, Bash
metadata:
  triggers: [pull request, code review]
  when-to-use: A diff is ready for review.
---
```

- `name` is the lookup key for the `skill` tool and should match the directory.
- `description` is what the `<available_skills>` index shows. `when-to-use` and
  `triggers` (top-level or under `metadata`) are appended to it, and the base
  description gives up characters first so trigger phrases survive the 400
  character cap.
- `user-invocable: true` puts the skill in the composer's `/skill:` menu.
  `false` hides it from users but it is still loadable by an agent.
- `license` is informational.
- `allowed-tools` is **never** consulted. Skill frontmatter is metadata, not a
  permission grant: it cannot add tools, approve actions, or widen the session's
  tool boundary. Workspace skills inherit the same boundary as any other
  repository content.

## Progressive disclosure and on-demand search

The `<available_skills>` block is a bounded index, not the whole catalog. It is
capped at 6,000 characters (`SKILL_INDEX_MAX_CHARS`) and ordered deterministically:
explicit `/skill:` selections first, then workspace skills, then prompt/metadata
token overlap with the description and its trigger phrases. Advertised entries
keep name, description/triggers, source, short trust, and any shadow marker;
locations and bodies load only when the skill is used.

Skills omitted from the index remain available. The `skill` tool accepts an
optional `query` when `name` is absent:

```
skill({ "query": "postgres query plan" })
```

It searches the full catalog by name and description, returns metadata only
(source and trust included, workspace still untrusted), and the model then loads
a result with `skill({ "name": "..." })`. This adds no extra mandatory turn — it
is a normal tool call made only when the bounded index does not cover the task.

## How `/pr` and `/bug` start a run

1. Both commands are builtin composer actions
   (`apps/desktop/src/components/composer/useSlashActions.ts`). Selecting one
   inserts `/pr ` or `/bug ` into the composer.
2. The agent-window composer handles the submitted text
   (`apps/desktop/src/agent-window/composer/ComposerShell.tsx`). It matches
   `^/(pr|bug)(?:\s|$)`, takes the rest of the line as the goal, and requires
   an open project and a non-empty goal.
3. It calls `runSubAgent` (`apps/desktop/src/lib/api/swarm.ts`), which invokes the
   Tauri command `swarm_run_sub_agent` (`apps/desktop/src-tauri/src/swarm/commands.rs`) with:
   - `dir`: the active project root
   - `parentSessionId`: the current thread id, or a generated background id
   - `goal`: the text after `/pr` or `/bug`
   - `kind`: `"pr"` or `"bug"`
   - `provider` / `model`: the user's current profile
   - `maxTurns`: `12`, `buildContext`: `true`
4. The command builds the sub-agent context bundle (repo snapshot plus project
   memory) and calls `swarm::runner::run_sub_agent`
   (`apps/desktop/src-tauri/src/swarm/runner.rs`). It returns a `sub_agent_id` immediately;
   the run continues as a background Tokio task. The default run timeout is
   180 seconds.
5. The runner picks the kind's prompt rules in
   `build_sub_agent_system_prompt` (`apps/desktop/src-tauri/src/swarm/context.rs`) and the
   tool allowlist in `sub_agent_tool_names` (`apps/desktop/src-tauri/src/swarm/llm.rs`).
6. Progress streams over `agent-stream:subagent_progress` and
   `session.subagent.*`. The final result is persisted and can be read with
   `swarm_get_sub_agent_result`; the composer flashes the new
   `sub_agent_id`.

The two paths do not pass a `worktree` override, so the specialist runs in the
project root it was given. If the project is worktree-isolated, start the
specialist from the worktree you want reviewed or fixed.

## Prompt and tool wiring per kind

`kind` is the switch for both behavior and permissions:

| | `pr` | `bug` |
|---|---|---|
| Prompt block | Read-only reviewer rules | Reproduce, isolate, minimal fix, verify rules |
| Read/search | yes | yes |
| `git_status` / `git_diff` | yes | yes |
| `run_command` | yes (checks only) | yes |
| Editing tools | **none** | `apply_patch`, `edit_lines`, `write_to_file` |
| `check_diagnostics` | yes | yes |
| `world_board` | yes | yes |

The `pr` allowlist deliberately omits every edit tool, so a reviewer cannot
change the tree through the tool layer. It still has `run_command` for checks,
which is why the skill forbids mutating commands.

The `bug` allowlist includes the edit tools, so the skill and this document are
the edit contract: a minimal source fix plus a regression test.

The skill files are the canonical long-form procedures. The Rust runner carries
a compact, prompt-side mirror of each procedure in `context.rs` and enforces the
tool boundary in `llm.rs`. Because the `pr` and `bug` allowlists do not include
the `skill` tool, that mirror is what a background specialist sees; a normal
harness turn with the full tool set can load the full skill by name. When a
procedure changes, update the skill, the `context.rs` rules, and this document
together.

## What each may edit

| Surface | `/pr` | `/bug` |
|---|---|---|
| Review or report text | yes | yes |
| Production source (Rust, TS, CSS, config code) | no | yes, minimal fix only |
| Tests | no | yes, regression test only |
| Manifests and lockfiles | no | only when the fix requires it; explain why |
| DB migrations | no | only additive and transactional when the cause requires it |
| Generated files (`apps/desktop/src-tauri/gen/`, `target*/`) | no | no — fix the generator or source |
| Vendored/reference trees (`opencode/`, `zed/`, `reference code/`, `ref/`) | no | no |
| Release artifacts (`dist-release/`) | no | no |
| Secrets, credentials, local env files | no | no |

Additional rules for both:

- Preserve unrelated uncommitted work. Never run `git reset --hard`,
  `git checkout -- .`, `git clean -fd`, or a force push.
- The PR reviewer never edits, stages, commits, or posts PR comments. Reporting
  is its entire output.
- The bug hunter may not weaken, delete, or skip a test to get green. A test
  change must preserve or strengthen the assertion.
- The bug hunter edits only inside the project root it was given. Keep `dir`
  (project root) and `worktree` (checkout) distinct; never key DB, memory, or
  queue state by a worktree path.
- Neither specialist may change event names (`agent-stream:*`, `session.*`,
  `swarm.dag.*`, `world.*`, `lsp-*`, `indexing-*`, `diagnostics-updated`,
  `sys-metrics`), Tauri command shapes, or skill frontmatter contracts.

## Verification contract

### `/pr`

Before judging, the reviewer must:

1. Read `git_status` and the full patches. The `git_diff` tool is diffstat-only;
   fetch the patch with `git diff HEAD -- <path>` for staged plus unstaged
   changes, or `git diff -- <path>` for the unstaged part alone.
2. Read every changed file, including untracked files listed by status.
3. Run the relevant checks: `cargo check` for Rust; `npx tsc --noEmit`,
   `npm run lint`, and targeted `npm run test` for TypeScript. Run
   `npm run build` only when build, config, or assets changed.

Findings must carry `file:line`, a severity (`BLOCKER`, `MAJOR`, `MINOR`,
`NIT`), why it matters, and a concrete fix. The report ends with exactly one
verdict:

- **APPROVE** — no BLOCKER or MAJOR findings, and relevant checks passed.
- **REQUEST CHANGES** — at least one BLOCKER or MAJOR finding.
- **BLOCKED** — the diff or checks could not be inspected. Say what is missing.

A check that was not run is not green. If approval is denied, the command times
out, or the toolchain is absent, report that gap and do not upgrade the verdict.

### `/bug`

The bug hunter must produce, in order:

1. **Reproduction** — the exact command, working directory, full output, and
   observed vs expected behavior. Intermittent defects need repeated runs, not
   one observation.
2. **Root cause** — the smallest cause that explains every symptom, with
   `file:line`. Experiments are reverted before the fix.
3. **Regression test** — fails on the old code for the right reason and passes
   after the fix. If no test seam exists, say why and use the narrowest
   available harness or CLI check.
4. **Minimal fix** — only the code and test required to remove the cause. No
   refactor, reformat, dependency bump, or unrelated cleanup.
5. **Verification** — the original failing command, the regression test, the
   nearest existing suite, and `cargo check` or `npx tsc --noEmit`. Build only
   when build, config, or assets changed.

The report ends with **FIXED** or **BLOCKED**. `BLOCKED` is the honest result
when the defect cannot be reproduced, a credential or service is missing, the
fix needs a destructive migration, the cause is in vendored code, or the turn
or time budget runs out. Include what was ruled out and the exact next input
needed. A speculative patch is not a fix.

## Failure modes

- No open project or empty goal: the composer rejects the command before a run
  starts.
- Unreproducible defect: `/bug` returns BLOCKED with the attempts; it does not
  patch by intuition.
- Empty or unavailable diff: `/pr` returns BLOCKED rather than approving blind.
- Approval gate or timeout: the specialist reports the blocked check; it does
  not relabel it as passing.
- Context overrun: both run with 12 turns and a 180-second default timeout, so
  they must inspect narrowly and report gaps instead of exploring forever.
