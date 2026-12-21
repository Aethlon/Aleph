---
name: git-workflow
description: Use when committing, branching, or opening PRs. Activates on any git operation: commit, branch, PR, or when reviewing changes before commit.
user-invocable: true
---

# git-workflow

Keeps history clean and reviewable with atomic, well-described commits.

1. Write conventional commit messages: type(scope): description, e.g. fix(login): handle empty token.
2. Make atomic commits — one logical change per commit, never mixed refactors and features.
3. Stage only intended files; check `git status` and `git diff` before committing.
4. Review your own diff before commit: re-read every changed line, and reject accidental edits.
5. Never commit secrets, .env files, build artifacts, or generated output.
6. Create a branch per feature or fix and open a PR through the normal flow; keep branches short-lived.
7. Pull or rebase on the base branch before opening the PR to avoid conflicts.
8. Commit early and often in small steps; do not wait for a perfect, giant commit.

## What this skill does not do

This skill does not decide what work to do (see one-shot-build), does not review other people's changes (see code-review), and does not set up CI or repo scaffolding (see project-scaffold).
