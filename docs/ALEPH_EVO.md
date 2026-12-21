# EVO — the Evolutionary layer of Aleph

EVO is not a new runtime. It is the **learning layer over the ARK kernel** we
already run: it observes executions, validates what worked, and changes future
execution strategy — without retraining any model. One sentence per part:

- **Vanta** learns the repository (structure, symbols, provenance).
- **Memory (L1/L2/L3)** remembers facts and experience.
- **EVO** learns better *ways to accomplish tasks*.
- **The kernel (ARK)** executes, decides, and settles.

---

## 1. Components mapped onto existing code

| EVO component | Responsibility | Exists today as | Gap to close |
|---|---|---|---|
| Agent Genome | Mutable execution behavior | `agent/kernel/profile.rs` (`KernelProfile`: capabilities, permissions, write scope) + guidance sections in `run_loop.rs` | Persist per-bot/per-role genome snapshots; version them |
| Observer | Tool calls, errors, progress, resources | `agent/action_tracker.rs` (typed outcomes, ineffective ledger), `agent/kernel/continuation.rs`, telemetry | Emit one durable **episode record** per run (already partially: episodes/reflection) |
| Failure Analyzer | Recurring mistakes | Ledger failure history, adjacent-signature guard | Cross-run pattern mining: "this tool fails N× on this repo shape" |
| Adaptive Planner | Strategy change when stuck | Unproductive-turn escalation (2/4), verification repair cycles, kernel replan | Let the escalation message **propose a plan variant**, not just "try differently" |
| Mutation Engine | Alternative workflows | `agent/kernel/dispatch.rs` batch strategies (parallel reads / serial writes) | Candidate genomes: tool order, batch size, Code-Mode-first, delegate-first |
| Skill Acquisition | Success → reusable skill | Memory L2 + skills block in system prompt | Convert validated episode → skill file with provenance + confidence |
| Evaluation Engine | Test improvements | `benchmarks/ark/` (10 deterministic scenarios) + `validator/` | Run candidate genome on replayed episodes before promoting |
| Selection Engine | Promote/reject | Goal revision gates (`goals.rs`), evidence citations in `ledger.rs` | Promotion rule: benchmark win + N validated episodes, else revert |
| Evolution Registry | Versioning + rollback | Requirement revisions, ledger snapshots (`to_json`/`from_json`) | `evo_genome` table: version, diff vs previous, source episodes, verdict |

## 2. The two loops

**Fast loop (this run, already live):**
observation → typed outcome → continuation frame → unproductive escalation →
replan/repair → verification. Nothing here needs building; EVO feeds it better
inputs (genome hints, mined failure patterns).

**Slow loop (to build):**
1. Run settles → episode record (tools, outcomes, duration, tokens, verdict).
2. Failure Analyzer clusters episodes (same tool + same error class + same
   repo area).
3. Mutation Engine proposes a genome delta ("in this repo, prefer batch_read
   before run_command in Pilot mode", "route bug hunts to Muse, refactors to
   SubQ").
4. Evaluation Engine replays the affected episodes / benchmark scenarios with
   the delta active.
5. Selection Engine promotes on measured win; the Registry versions it and any
   regression auto-reverts to the previous genome.

Recursion ("recursive self-improvement") comes from the slow loop consuming
its own promoted genomes as the baseline for the next mutation round — bounded
by the Evaluation Engine, never by self-reported success.

## 3. Hard rules

- Every mutation is **evidence-backed**: an episode id or benchmark run, never
  a model's self-assessment.
- Every genome is **versioned and revertible**; regressions auto-rollback.
- Learning is **scoped** (per project, per bot persona, per provider) — a trick
  that works on one monorepo must not silently apply everywhere.
- Memory stays three separate systems (L1/L2/L3, Vanta, key/value). EVO adds a
  fourth, orthogonal artifact: genomes.
- The kernel remains the only executor; EVO never dispatches anything itself.

## 4. Ground-truth outcome ledger, lessons and cross-project transfer

EVO's belief about an episode is its `outcome`, not the agent's completion
claim. Independent checks (hidden tests, a reviewer, a user correction) report
through `evo_record_outcome` / `record_outcome_evidence`:

- Evidence is idempotent by `evidence_key`, so a re-run verifier can never
  double-count. Rows are append-only in `haru_evo_outcomes`.
- A failed check on a claimed success becomes `false_completion`; a verified
  episode that later fails becomes `regression`. Those outcomes are sticky:
  a later pass cannot erase a disproved claim. Infrastructure errors and
  cancellations are recorded but never attributed to the agent, and never
  demote an already verified result.
- Only `verified_success` episodes count as wins or support promotion. Legacy
  validated rows were backfilled as `verified_success` during the additive
  migration.

Failures are classified into a fixed taxonomy (`boundary_condition`,
`concurrency`, `state_management`, `premature_completion`, ...) and mined into
lessons in `haru_evo_lessons`. Lesson text comes only from a curated catalog:
episode text, prompts, code, paths and hidden-test output are never stored.
Evidence is counted per independent session. Lessons stay provisional with one
session, become supported with two and validated with three, and only
supported/validated lessons are injected into bounded guidance.

Scopes: project and Crew bot scopes learn locally; a lesson seen in at least
two independent project scopes is promoted to `global` with no source episode
ids, and global lessons are the only cross-project transfer path. Independent
evidence also carries the model that produced the work: failures seen in at
least two projects under the same model become a `model:<id>` lesson that is
only attached to runs of that model. Model lessons keep no source ids either.

## 5. Implementation order (inside the Aleph priorities)

| When | Work |
|---|---|
| Now (P0, mostly done) | Durable goals + revisions, ledger with evidence citations, loop detection + escalation, unproductive-turn settling, benchmarks/ark |
| Next (P1) | Episode records unified; Failure Analyzer v1 (cluster by tool+error class); genome table + guidance injection from the active genome |
| Then (P1) | Evaluation on replayed episodes; promotion/revert rules in the Selection Engine |
| Later (P2) | Skill acquisition from validated episodes; model-routing per task complexity (per-persona/provider genomes); cloud-bot experience feeding the same slow loop |

## 6. Phase 4: contextual Thompson sampling

Selection is a Bernoulli bandit over the strategies in one scope. A decisive
ground-truth outcome is a win (`verified_success`) or a loss (verification
failure, false completion, regression, user correction, timeout);
infrastructure failures, cancellations and unverified runs are excluded from
the denominator. `agent/evo/selection.rs` owns the math:

- **Posterior.** Each arm has a Beta posterior. The prior is centred on the
  active strategy's observed rate (`PRIOR_STRENGTH` pseudo-observations), so an
  untouched arm is explored in proportion to demonstrated quality rather than
  assumed average. Per-context-bucket counts (`repair`, `refactor`,
  `verification`, `investigation`, `feature`, `general`) are shrunk toward the
  arm's overall rate with `SHRINKAGE_PRIOR_TRIALS` pseudo-observations, so one
  lucky bucket cannot promote an arm.
- **Decision.** `decide` Thompson-samples every arm and keeps the active
  strategy on ties. Exploration only starts after `MIN_EVIDENCE_TO_EXPLORE`
  decisive outcomes in the scope. The sample is a shadow recommendation:
  the persisted active pointer is never moved by exploration, and each
  decision is logged in `haru_evo_selections` (pruned to 500 per scope).
- **Bayesian confidence.** Promotion of an explored arm goes through
  `evo_promote_arm`, which requires at least `MIN_CONFIDENCE_TRIALS` decisive
  runs and `P(challenger > active) >= PROMOTION_CONFIDENCE` (0.95), computed
  by integrating the two Beta posteriors. A successful promotion updates
  `haru_evo_active`, records a `promoted` registry row with the posterior
  comparison, and demotes the previous active strategy to candidate.
- **Failure-driven verification.** At selection time the two most frequent
  verified failure categories in the project are turned into verification
  hints (for example inclusive-boundary checks for `boundary_condition`) and
  added after curated lessons when guidance slots remain.
- **Observability.** `evo_bandit_report` returns each arm's trials, wins,
  bucket record, posterior mean and central 90% credible interval, plus the
  sampled decision. `evo_promote_arm` refuses with the measured probability
  when confidence is short.

Simulator scores alone never authorize promotion: the live Iceman benchmark
showed the highest simulated strategy performing worse than the baseline, so
only ground-truth outcomes move the pointer.

## 7. Phase 5: adaptive recovery

`agent/evo/recovery.rs` derives a bounded plan from the verified failure
history of one scope and feeds it into the existing ARK recovery machinery:

- **Extra continuation nudges** (at most two, hard ceiling five) when
  premature completions, verification failures, recoveries or context loss
  recur, so a truncated or blank turn gets one more attempt before the run
  settles incomplete.
- **Approach change** when boundary, concurrency, state or planning failures
  repeat: retrying the same approach is known to fail there.
- **Targeted verification checks** (at most three) that name the concrete
  defect class, for example inclusive-boundary checks after repeated
  `boundary_condition` failures.

The stream idle timeout, unproductive-turn escalation and durable turn-claim
recovery already live in ARK; EVO only supplies project-specific inputs. The
plan never changes permissions, budgets or security limits.

## 8. Phase 6: evolutionary operators

- **Crossover** (`engine::crossover_genomes`): uniform per-field inheritance
  with a normalized child and the union of both parents' skills. It is exposed
  as `evo_crossover`, which creates a candidate from two strategies of one
  scope; with no ids it crosses the active strategy with the best-evidenced
  sibling. Crossing is explicit so `evolve` stays deterministic.
- **Negative selection**: the bandit report marks an arm `dominated` when its
  entire 90% credible range lies below the best challenger's lower bound with
  enough trials. This is diagnostic; it does not exclude arms from sampling.
- **Elitism and rollback** already exist: only the best eligible candidate is
  promoted, the previous active strategy is retained for rollback, and a
  degraded active strategy is auto-rolled back.

## 9. Canary promotion and observability

Shadow selection (logging a Thompson choice without acting on it) is the
default. A **canary** is the only way a challenger receives real traffic before
promotion:

- `evo_canary_start` routes a bounded fraction (5-25%, default 5%) of sessions
  to one candidate, refuses the incumbent and arms that are credibly worse
  (P(better) < 0.25), and never moves the active pointer. Automatic
  recommendations are advisory. Only an explicit start routes traffic.
  Existing in-range rollouts remain active until stopped or expired.
- A canary stops itself lazily at the next selection when it has at least four
  decisive runs and P(better than the incumbent) < 0.10, or after 14 days.
- `evo_promote_arm` requires
  at least four decisive runs on both sides, P(challenger > active) >= 0.95,
  and a passing benchmark veto. Evolution and rollback can also change the pointer.
- `evo_bandit_report` exposes posteriors, credible intervals and the sampled
  decision; `evo_selections` returns the persisted sample ledger. Use the
  episode strategy ID for actual execution. Older rows may mix both meanings.

## 10. Remaining phases and their gates

| Phase | State | Gate before it is claimed |
|---|---|---|
| 7. VANTA-powered context | Experimental | A nonblocking cache lookup splits repair/refactor buckets at 1,000 indexed files. Missing or busy cache uses ordinary buckets. Measure sparse-history effects and held-out accuracy before extending this heuristic. |
| 9. Production benchmark | Harness ready | `scripts/loop-eval-hard.mjs` plus `evo-compare.mjs`; needs repeated matched runs against the 100-task target |

No phase may be described as production-proven from simulator or unit-test
evidence alone.

## 11. Measured implementation status

Scores are an engineering self-assessment against each phase's stated goal,
not a benchmark result. "Evidence" lists what actually backs the score.

| Phase | Score | Evidence | Main gap |
|---|---:|---|---|
| 1. Ground-truth outcomes | 8/10 | Append-only idempotent ledger, sticky false completion/regression, scope-ownership checks, 111 EVO tests | Live outcome coverage depends on the caller reporting every verdict |
| 2. Failure lessons | 7.5/10 | Curated taxonomy, confidence thresholds, model-aware transfer, cross-project promotion | Lesson relevance is not measured on unseen tasks |
| 3. Cross-project/model learning | 7/10 | Global and `model:` scopes, no source ids retained, migration tests | Promotion volume is small; no demonstrated task improvement |
| 4. Contextual Thompson sampling | 7/10 | Beta posteriors, empirical-Bayes shrinkage, shadow decisions, confidence-gated promotion, deterministic seeds | Six paired live runs showed no gain (0 gains, 1 loss, sign-test p=1) |
| 5. Adaptive recovery | 6.5/10 | Bounded recovery plan, extra nudges, approach change consumed by the run loop, targeted checks | No live A/B of recovery outcomes yet |
| 6. Evolutionary operators | 7/10 | Crossover command, dominance report, Pareto population summary, elitism, auto-rollback | No multi-generation population loop |
| 7. VANTA context | 3.5/10 | Index size in selection; `vanta_impact` (dependency ranking, test mapping, retrieval feedback) exposed as a command | Impact is not yet fed into strategy selection; no measured benefit |
| 8. Shadow/canary promotion | 7/10 | Shadow logging, bounded 5-25% canary, lazy auto-stop, confidence gate, registry and rollback | Canary policy not exercised live |
| 9. Production benchmark | 4/10 | Incident suite, paired comparison script, matched-report checks | No 100-task, five-repetition production run |
| 10. Observability | 7/10 | `evo_bandit_report`, `evo_selections`, `evo_intelligence`, supervisor reports, EVO panel intelligence section | No live selection-ledger UI |

Overall: the learning core (Phases 1-5) is implemented and test-backed, but
measurable improvement over the baseline is still unproven. The next honest
step is a repeated, matched live benchmark with isolated EVO state, not more
algorithm surface area.

## 11b. Supervisor loop (Phases 13-19)

The supervisor is a durable job queue with a bounded, deterministic tick, not
a second runtime. It runs after foreground work settles, owns no execution
authority, makes no model calls by default (`ResourcePolicy::allow_model_calls`
is `false`) and never changes an outcome, the active pointer or a genome.

Data flow:

1. An independent verdict is applied to an episode.
2. After the evidence commits, `supervisor::enqueue_for_episode` queues a
   `diagnose` job and `supervisor::tick` runs at most three jobs, at most once
   per 30 seconds per scope.
3. `diagnose` reads the episode plus its independent failure categories,
   writes idempotent rows to `haru_evo_diagnostics` and, when a cause repeats,
   queues `propose`.
4. `propose` creates a deduplicated pending proposal (`strategy`, `harness` or
   `vanta`). Approval only records a review; nothing is applied.
5. `population` recomputes ground-truth success, duration and tool cost per arm
   and stores the non-dominated frontier.
6. `experiment_eval` scores aggregate arm results. It cannot independently
   establish matching from counts. Its numerical gates require at least four
   decisive runs per arm, `P(better) >= 0.95`, no token regression beyond 10%,
   and a strict win over the baseline arm.
7. `knowledge_refresh` records VANTA's indexed-file count from the nonblocking
   cache; it never opens a project or waits on indexing.

The queue, reports and proposals persist in SQLite and survive restarts.
Failed jobs retry three times, then stop. Commands: `evo_supervisor_tick`,
`evo_intelligence`, `evo_proposals`, `evo_proposal_decide`; the EVO panel shows
the population, diagnoses and pending proposals; `vanta_impact` returns the
dependency-ranked files, related tests and risk for a change.

Still open: model-driven investigation, automatic application of an approved
proposal, and live measurement of whether any of this improves task success.


## 12. Release decision: hold

The six Iceman pairs predate the new selector and recovery policy. Standard
solved 4/6; careful-repair solved 3/6. Across both arms there were two false
completions and three timeouts. Neither the sign test nor simulator rankings
establish a gain. Keep standard as the default. Run the acceptance matrix in
`ARK_RUNTIME_ACCEPTANCE.md` with isolated histories, unseen fixtures, and
independent verdicts for disabled, baseline and evolved policies. Check that
repeated fixture paths cannot masquerade as independent projects.

Before distribution, triage the desktop dependency audit (including Vite,
DOMPurify and Mermaid), verify the signed installer on a clean VM, and rehearse
upgrade and restore on a copy of the SQLite data. Review the exact release file
list including untracked dependencies. Keep the dev server on loopback.

For a regression, stop the project canary, restore the prior strategy through
the registry rollback path, and confirm subsequent episode IDs reference the
expected strategy. If application rollback is needed, stop writes, preserve
the current database, restore the previous signed build and compatible backup,
then verify startup, permissions and a known task before resuming traffic.

## 13. Enhancement phases (20-47) status

Verified in the EVO suite unless noted. "Partial" means real code exists but
the phase's full outcome is not achieved.

| Phase | Deliverable | Status | Evidence / remaining work |
|---|---|---|---|
| 20 | Persistent supervisor scheduler | Partial | Desktop startup launches one 30-second worker. Immediate transactions and per-job savepoints serialize drains. `evo_supervisor_control` supports pause, resume and pending cancellation. Foreground runs interrupt between jobs. No autonomous model calls. |
| 21 | Structured execution tracing | Partial | At settlement, asynchronously save up to 128 accepted turns per run and 500 sessions per scope. Capture interval, system and impact bytes, compaction, tool counts, usage and no-progress count. In-flight crashes may lose traces. |
| 22 | Automatic VANTA context injection | Partial | First-turn runtime guidance can include four existing paths from a warm snapshot. Skip worktrees, superseded goals and lookups taking over 40 ms. Cold cache coverage remains unmeasured. |
| 23 | Persistent retrieval feedback | Partial | Project-salted path hashes record edit overlap. Only independently successful sessions inform reranking. No edit does not prove irrelevance; read-only use and causal benefit remain unmeasured. |
| 24 | Independent benchmark runner | Partial | `scripts/evo-bench.mjs` parses live reports, checks paired identities and groups repetitions for the sign test. Full four-arm orchestration remains open. |
| 25 | Background failure investigator | Done | `supervisor::investigate` joins diagnoses to episode evidence and attaches a recommended check to proposals |
| 26 | Counterfactual experiments | Partial | Experiment model, acceptance gate and supervisor evaluation; live isolated execution is external |
| 27 | Multi-generation population | Partial | Pareto population and a deterministic generation plan; candidate creation is still one mutation or crossover at a time |
| 28 | Confidence-gated deployment | Partial | Reuse `evo_promote_arm` for explicit promotion with a 95% threshold, benchmark veto and transactional canary cleanup. Full live matching remains open. |
| 29 | Failure-injection testing | Partial | Idempotent diagnosis retries, corrupted setup backup, canary expiry/regression, LAN refusal; no full injected-fault matrix |
| 30 | Intelligence dashboard | Partial | EVO panel refreshes every 30 seconds while open, offers pause/resume and expands judged counts into session evidence. No trend charts. |
| 31 | Harness self-engineering | Partial | `node apps/desktop/scripts/evo-review.mjs SHA PATCH` checks an existing diff in a disposable detached worktree and emits a review record. No patch synthesis, execution or integration. |
| 32 | Continuous production evaluation | Partial | Independent evidence queues a coalesced population update with two windows of up to 50 judged sessions. No scheduled live benchmark. |
| 33 | Structured acceptance contracts | Partial | `agent/acceptance.rs` extracts functional, test, performance, compatibility, security, workspace and edge-case requirements with cue matching. Statuses come only from observed evidence. Not yet user-editable. |
| 34 | Language-aware verification | Partial | Changed Python files are parsed with `ast`, and the project's unittest discovery runs only when a test file changed. Rust, TypeScript and JavaScript keep their validators. Go, Java, Kotlin and C/C++ remain open. |
| 35 | Completion evidence gates | Partial | A critical workspace or requested-test failure vetoes completion; skipped verification is reported unknown. Security and edge-case requirements are not independently checkable yet. |
| 36 | Complexity analysis and scaling tests | Partial | `agent/complexity.rs` flags loops containing scans, queries, file reads, sorts and concatenation, and classifies measured growth from two sizes. Static suspects are advisory; no automatic scaling test is generated. |
| 37 | Adversarial regression testing | Partial | The strict evaluator requires agent-written tests, checks them green, and requires an assertion failure against the original defect. Property and fault-injection suites are not built into ARK. |
| 38 | Dynamic tool-schema loading | Partial | Deferred tools load on demand and the full schema set is recorded per turn. Phase-based pruning is not enabled: it would trade capability for tokens before it is measured. |
| 39 | Demand-driven skill selection | Partial | `format_skills_block_bounded` ranks skills by prompt relevance within a character budget; full instructions are loaded through the skill tool. Ranking quality is unmeasured. |
| 40 | Incremental context cleanup | Partial | Progressive compaction keeps a pinned segment and the recent window. Per-turn incremental cleanup before the 75% threshold is not implemented. |
| 41 | Content-addressed tool results | Open | Repeated reads are not yet replaced with references. A wrong reference is worse than a repeated read, so this needs the retention check first. |
| 42 | Provider caching telemetry | Done | Every traced turn records prompt and cached input tokens. `evo_intelligence` aggregates the cached share and the EVO panel shows it. Whether a provider caches a prefix is the provider's decision. |
| 43 | Multi-dimensional classification | Partial | `TaskProfile` keeps intent, domain, complexity, languages, required work, risks and confidence, and is published in the context snapshot. It does not route tools yet. |
| 44 | Evidence-driven reclassification | Partial | Changed files, failure categories and tool names refine the profile; complexity never decreases. Live routing is unchanged. |
| 45 | Classification learning and calibration | Done | Each settled run records predicted complexity, risks and confidence beside observed effort. Independent failure categories materialize predicted risks. `evo_intelligence` reports exact/over/under complexity, risk precision and hit rate. Policy stays human-reviewed by design. |
| 46 | EVO efficiency optimization | Partial | Measured tokens per session enter the Pareto frontier and the population report; unmeasured cost never ranks better than measured. Bandit selection still optimizes success first. |
| 47 | Independent comparative evaluation | Partial | `evo-bench.mjs`, `evo-screen.mjs` and the strict screen provide matched, multi-arm evidence with fixture hashes. The 200-task evaluation has not run. |

`node apps/desktop/scripts/evo-screen.mjs --dry-run 9222 9224` schedules two
desktops against the six incidents. Live mode requires separately configured
loopback CDP desktops, `HARU_EVAL_PROVIDER=opencode-go` and
`HARU_EVAL_MODEL=iceman-contributor-free`. Each attempt uses a new fixture
repository. The runner rotates order, limits repetitions to five and compares
tree and prompt hashes. A port identifies a desktop only; the runner cannot
attest its feature flags or history isolation. Do not use a port label as
evidence of a strategy assignment.

The 200-task, four-configuration evaluation described in the roadmap has not
been run. No score in this document should be raised on the strength of the
enhancement phases alone.

## 14. Dynamic harness policy

The run loop no longer reads fixed constants for the levers the genome
declares. `agent/harness_policy.rs` compiles the active EVO strategy into a
`HarnessPolicy` before the opening context is built:

- planning strategy (plan-first flag), investigate-first, verify-before-done;
- continuation nudge limit (clamped by the recovery ceiling);
- concurrent read fan-out (`parallel_tools` → 4 or 1);
- context section budget ceiling (`context.max_tokens`);
- code-mode preference, recovery retries, verification strategy and skills.

The policy caps the opening context section budget, drives read prestart/drain
concurrency, feeds the recovery policy, and appends a **purpose-first preflight**
to the first-turn guidance of a new task: state the purpose, use the EVO
strategy, memory and VANTA context already in the prompt, and write a todo
checklist before acting. Hard safety limits (permissions, write scope,
deadlines, cancellation) remain outside the genome.



