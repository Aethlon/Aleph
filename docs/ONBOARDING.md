# Onboarding setup

One resumable setup flow owns first run. The agent window is the launch
surface, so it runs there; the IDE window defers while setup is in progress.

## State

`~/.haru/setup.json`, written by the Rust backend (`first_run.rs`):

```json
{
  "version": 1,
  "steps": { "provider": "done", "capabilities": "skipped" },
  "completed_at_ms": 1730000000000
}
```

- Every step is written as it settles (`done` or `skipped`), so a crash or
  restart resumes at the first pending step.
- Writes are atomic (temp file + rename). An unreadable file is moved to
  `setup.json.bak` and setup restarts; it is never deleted.
- `completed_at_ms` is sticky. It is the single completion authority.
- `profile.hasOnboarded` and the `haru:first-run-provider:v1` localStorage
  outcome remain mirrors for migration and are written after the backend.
- Existing installs are migrated once: a legacy `hasOnboarded` profile or a
  saved first-run outcome marks setup complete instead of asking again.

Commands: `setup_state_get`, `setup_step_set`, `setup_complete`, `setup_reset`.

## Steps

| Step | Where | Required | Writes |
|---|---|---|---|
| Provider | Agent window first-run band | Only for agent chat | Encrypted provider store via `providerSet`; provider id in the profile |
| Capabilities | Same band | No | EVO cross-project sharing consent (`haru_evo_settings`) |
| Workspace | IDE overlay (fallback surface) | No | Project record via `addProject`, trust acknowledgement |
| Appearance | IDE overlay | No | Persisted UI slice |
| Sub-agents | IDE overlay | No | Per-role model defaults |

Skipping a step never blocks the app. Skipping the provider leaves agent chat
disabled with a visible connect banner.

## Cross-project learning consent

`cross_project_sharing` in `haru_evo_settings` is **off unless the person
opts in** during setup. While it is off:

- supported lessons are never promoted from a project scope to `global`;
- `global` and `model:` lessons are not injected into guidance.

Existing global lessons stay visible in the EVO inspector so they can be
reviewed, but they are not served. The setting is read/written through
`evo_cross_project_sharing`.

## Secrets

Provider keys go to the encrypted backend store. The Zustand profile keeps only
the provider id; `stripPersistedSecrets` drops any key before localStorage, and
the migration in `store/index.ts` scrubs older blobs.

## Verification

- Rust: setup round-trip, corrupted-file backup, atomic replace, sticky
  completion; sharing default off and gating of lesson transfer.
- Frontend: `src/lib/__tests__/setupState.test.ts`, the onboarding component and
  hook suites.
- Not yet covered: a live provider test call, a multi-window lease, and the
  clean-VM manual run.
