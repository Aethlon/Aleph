---
name: subagent-orchestration
description: Use when parallelizing work across subagents, splitting tasks into independent chunks, or when a large task can run concurrently. Activates when multiple files or areas change independently.
user-invocable: true
---

# subagent-orchestration

Splits large work into independent subagent tasks and reassembles verified results.

1. Spawn subagents only for independent, parallelizable chunks — research, verification, and edits to disjoint files.
2. Keep each chunk small enough to finish in a few turns and large enough to be worth the overhead.
3. Design a DAG of tasks with a stage and dependsOn for each; never make a subagent depend on another's in-flight edits.
4. Give every subagent a context bundle: goal, target files, relevant memory excerpts, and constraints — no re-exploration.
5. Verify each subagent's result before merging: check the diff, run the project's checks, and reject output that does not match the task.
6. Merge file changes in dependency order, resolving conflicts at the boundary yourself.
7. Commit memory after the batch: one episodic entry summarizing the whole run, plus knowledge entries from verified findings.
8. If subagents would need to edit the same file, do the work serially instead.

## What this skill does not do

This skill does not write the tasks' content (that is the subagents' job), does not define memory rules (see memory-steward), and does not replace running the final verification yourself.
