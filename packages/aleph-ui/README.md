# aleph-ui

Shared Agent Window UI package for Aleph Desktop and the Aleph web dashboard.

- `AgentWindow` — rail (threads + Crew), thread transcript, composer, approvals,
  run activity and right context/sources panel.
- `Markdown` + `InlineCitation` + `SourcesList` — minimal shared renderer with
  inline citations (`[1](url)`, bare `[1]` / `【1】` resolved from `sources`).
- `types.ts` — shared contracts for threads, messages, runs, bots, approvals,
  PR links and citation sources.

The dashboard imports it through `@/packages/aleph-ui` and renders it over
`CloudTransport`. The same files are mirrored in HARU `packages/aleph-ui` for
the desktop side; keep both copies in sync until the repositories are merged
into one workspace.
