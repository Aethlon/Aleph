---
name: code-review
description: Use when reviewing code changes, either your own or others'. Activates after implementation before commit, or when a review is requested.
user-invocable: true
---

# code-review

Reviews changes against a fixed checklist: correctness, security, and conventions.

1. Correctness: does the code do what the task asked, including edge cases and error paths?
2. Security: is any input untrusted? Check for injection, secrets, path traversal, and unsafe deserialization.
3. Performance: are there obvious quadratic loops, blocking calls on hot paths, or unbounded caches?
4. Conventions: does the code match the project's style, naming, and structure? Is there dead or duplicate code?
5. Design tokens: does any new UI hardcode colors, spacing, or type instead of using the design system?
6. Memory: does the change produce knowledge, decisions, or episodes that belong in project memory?
7. Secrets: confirm no API keys, tokens, or credentials were added, changed, or logged.
8. Tests: is the change covered where it matters? Are existing tests still meaningful?
9. Leave the code better than you found it — but only within the scope of the change.

## What this skill does not do

This skill does not fix the issues it finds (see one-shot-build and debugging), does not define git hygiene (see git-workflow), and does not replace running the checks yourself when you are the author.
