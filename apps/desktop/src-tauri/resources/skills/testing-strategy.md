---
name: testing-strategy
description: Use when writing or running tests, or when a change needs verification. Activates when tests, coverage, E2E, or CI verification is involved.
user-invocable: true
---

# testing-strategy

Covers the riskiest paths with fast, reliable tests instead of chasing coverage numbers.

1. Use Vitest for Vite projects and Playwright for E2E; follow whatever the project already has.
2. Test the riskiest paths first: auth, payments, data mutation, state transitions, and regressions — not getters and setters.
3. Write one assertion story per test; a failing test should name the broken behavior.
4. Keep tests fast: prefer component and unit tests, and keep E2E suites small and stable.
5. Run tests via the validator commands when they exist; do not invent new test entry points.
6. When fixing a bug, add a regression test that fails before the fix and passes after.
7. Do not skip or disable failing tests; either fix the code or delete the test with justification.
8. Check the suite is green before declaring work done, even for small changes.

## What this skill does not do

This skill does not debug the failures it finds (see debugging), does not define CI (see project-scaffold), and does not replace a manual review of behavior when tests are missing.
