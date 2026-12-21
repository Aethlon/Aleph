---
name: debugging
description: Use when a bug, error, or unexpected behavior needs investigation. Activates when something is broken, failing, or not working as expected.
user-invocable: true
---

# debugging

Finds root causes systematically instead of guessing and patching symptoms.

1. Reproduce the bug reliably first; if you cannot reproduce it, you cannot fix it.
2. Read the actual error — the full stack trace and the failing line — before forming a theory.
3. Isolate with binary search: bisect the input, the code path, or the recent commits to narrow the cause.
4. Form a hypothesis that explains all observed symptoms, then test it with the smallest experiment.
5. Fix the root cause, not the symptom; a correct fix removes the condition that made the bug possible.
6. Add a regression test that fails on the old code and passes on the fix.
7. Verify the fix in the original reproduction, then run the surrounding tests.
8. If a fix does not work, backtrack to the last verified state instead of stacking more changes.

## What this skill does not do

This skill does not define how tests should be written (see testing-strategy), does not restructure healthy code (see refactoring), and does not review code (see code-review).
