---
name: one-shot-build
description: Use whenever the user asks to do something in a single shot without back-and-forth: read context first, plan, build, verify, reflect. Activates on any direct build or implement request.
user-invocable: true
---

# one-shot-build

Delivers a complete, verified result in one pass: understand, plan, build, verify, reflect.

1. Read the repo snapshot, project memory, and shared memory (including design guides like DESIGN_SYSTEM.md) before writing any code.
2. Write a plan artifact only when the change spans more than 3 files or more than 5 steps; otherwise plan in your head.
3. Build the smallest coherent change that satisfies the request — no speculative extras.
4. Verify with the project's commands: type-check (tsc), lint, and build; run tests when they exist.
5. Reflect: commit an episodic memory entry and update project memory with facts and decisions from this build.
6. Propose shared-memory updates (design guides, preferences, cross-project patterns) instead of auto-writing them.
7. Summarize what changed and how to run it, in a few sentences.

## What this skill does not do

This skill does not replace memory rules (see memory-steward), does not decide git hygiene by itself (see git-workflow), and does not parallelize work (see subagent-orchestration). It is a workflow, not a code generator.
