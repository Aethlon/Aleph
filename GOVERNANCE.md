# Project Governance

## Model

HARU is currently led by a single maintainer (the project owner, under the
`Aethlon` GitHub organisation). Day-to-day decisions — roadmap, releases,
architecture and merges — rest with the maintainer. This is a
"benevolent dictator" model appropriate to a pre-1.0 project with one
maintainer today; as the contributor base grows, maintainer responsibilities
will be delegated by module (see Ownership) and this document updated.

<!-- TODO(owner): replace the model description above with the named maintainer
     team once maintainers beyond the owner are appointed. -->

## How decisions are made

- RFCs are GitHub issues/discussions: propose, discuss, then implement.
  Architecture-level changes should reference the relevant document in
  `docs/` and [`ARCHITECTURE.md`](ARCHITECTURE.md) (§4 placement, §3 ownership
  rules).
- Routine changes: a pull request requires owner/module-owner review before
  merge (see [`CODEOWNERS`](CODEOWNERS)).
- Disagreements are resolved by the maintainer after discussion; reasons are
  recorded on the issue/PR so the history is auditable.

## Roles

| Role | Responsibilities |
|---|---|
| Maintainer (owner) | Roadmap, releases, license and signing decisions, final merge authority, security disclosure |
| Module owners | Review and approve changes in their area (`CODEOWNERS`); may be appointed per subsystem |
| Contributors | Propose changes via issues/PRs under [`CONTRIBUTING.md`](CONTRIBUTING.md) |

Module ownership is recorded in [`CODEOWNERS`](CODEOWNERS). Ownership means
"review this area", not "block all other work": an owner who is unavailable
does not stall unrelated contributions intended for the maintainer.

## Becoming a maintainer

There is no formal ladder yet. Sustained, high-quality contributions in an
area, plus agreement to enforce [`CODE_OF_CONDUCT.md`](CODE_OF_CONDUCT.md) and
[`SECURITY.md`](SECURITY.md), are the practical path to module ownership.
Appointment is by the maintainer and recorded here and in `CODEOWNERS`.

## Changes to governance

Amendments to this document require maintainer approval and a note in the
change description. Governance changes are versioned with the repository.
