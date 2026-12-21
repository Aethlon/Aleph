---
name: refactoring
description: Use when restructuring code without changing behavior. Activates when refactor, cleanup, simplify, or restructure is requested.
user-invocable: true
---

# refactoring

Restructures code in small, behavior-preserving slices with verification at every step.

1. Take the smallest coherent slice you can complete and verify in one step.
2. Preserve behavior exactly: capture outputs or run the existing tests before the slice, and compare after.
3. Do not mix refactoring with feature work or bug fixes — one kind of change per slice.
4. Prefer mechanical, tool-supported transformations (renames, extract, inline) over hand-edits.
5. After each slice, run the tests and the project's type-check; stop and fix if anything broke.
6. Keep the public API stable unless the refactor explicitly changes it, and call that out.
7. Remove dead code you expose during the refactor, but nothing unrelated.
8. Commit each verified slice separately so history stays reviewable.

## What this skill does not do

This skill does not add features or fix bugs (see one-shot-build and debugging), does not change the design system or UI behavior (see design-system), and does not rewrite whole files at once.
