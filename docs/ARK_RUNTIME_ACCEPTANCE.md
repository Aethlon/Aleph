# ARK runtime acceptance

The production target is 10/10. Code coverage and replay scores alone cannot
establish that rating. Keep each result tied to its source revision, platform,
provider, model, prompt, tool schema, and budget.

## Runtime contracts

- Reserve output before fitting input. Known windows use at most 75% for
  input, estimated windows 70%. Reduce optional context and observation
  excerpts under pressure. Required instructions, user answers, security
  wrappers and truncation notices can exceed the excerpt allowance. The
  request clamp still runs before inference. Token counts are estimates.
- Pure reads with unchanged arguments and output provide evidence once per
  recent working set (64 fingerprints). A mutation or steer clears that set.
  At two consecutive turns without evidence, change strategy. At four, settle
  incomplete. Abort, steer and deadline take precedence. Existing exact-call
  and provider guards may intervene earlier.
- Read dependencies use `depends_on` or `dependsOn` arrays of earlier,
  zero-based call positions. They constrain order, not the success of the
  prerequisite. Malformed hints isolate the read. Commands and writes stay
  serial. Streamed speculative reads cannot declare a dependency.
- Check citations before validation and accept them only after validation and
  goal revision arbitration. `session.finish.verification` distinguishes
  `passed`, `skipped`, `unavailable`, and `not_required`. A validator pass
  only covers the checks it ran. A new mutation invalidates earlier results.
- `vanta_memory` feedback needs an active session, memory ID, original scope
  and boolean `useful`. It is a knowledge write. No feedback means unknown.
  Ranking changes after four observations and uses at most 32 sessions per
  memory. EVO replay uses bounded outcome adjustments; it does not overwrite
  approval policy or directly promote strategies.

## Release evidence

1. Run `cargo check` and `cargo test -p haru --lib` on supported hosts.
   Investigate failures including cross-module and persisted-state tests.
2. Launch the candidate desktop binary with a disposable profile and WebView2
   debugging restricted to loopback. Run the soft, hard, concurrent and
   crash-recovery evaluations from `apps/desktop/scripts`. Preserve raw traces
   privately. Inspect acceptance against independent hidden checks, including
   failed validation followed by a repair, cancellation and a superseding steer.
3. For comparative claims, use at least 100 distinct tasks and five repetitions
   per task on both harnesses. Pin model, permissions, checkout, timeout, and
   tool access. Count failures and timeouts in the denominator. Report missing
   usage separately. Compare tokens per solved task, including failed attempts.
4. Require at least 98% simple and 90% complex task success; below 1% false
   completions and unrecoverable loops; below 5% unproductive tool calls;
   at least 99% constraint retention across compaction; p95 steer delivery
   below one second; and token consumption within 10% of the matched baseline.
   Results without matching inputs or enough trials remain inconclusive.
5. Repeat with feedback disabled and enabled on isolated copies of the same
   memory snapshot. Check irrelevant recalls, cross-scope leakage, regression
   rollback and the effect on hidden-task correctness before claiming a gain.
