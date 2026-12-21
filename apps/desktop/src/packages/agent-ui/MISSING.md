# @haru/agent-ui — what is missing

The registry (`registry.ts`) is the source of truth. Current counts over the
100-name inventory:

| Status | Count |
|---|---|
| `exists` | 50 |
| `alias` | 50 |
| `missing` | 0 |

There are no `missing` names right now. `missing` would mean no implementation
exists yet; those are **not** stubbed - there is no file to import and no
placeholder component that pretends to work.

## Surface-specific duplicates that still exist

These are deliberate `alias` entries, not package code:

- `MessageList` (`components/agentic/MessageList.tsx`) still reads the legacy
  `pilotChatHistory` store projection. `ThreadTranscript` is the canonical
  thread rendering; the two should converge before `MessageList` moves. Its
  in-area imports already point at the package (`TaskSections`,
  `chatSuggestions`) and at `Loader` from `packages/motion`.
- `ConversationView` and `ComposerShell` remain ADE compositions in
  `agent-window/`. They consume package controls, but they own surface layout,
  not shared UI.
- `ProgressDots` and `LatticeLoader` remain in `components/agentic` as
  compatibility shims over `packages/motion`; every call site inside
  `packages/agent-ui`, `components/agentic` and `components/ai-elements` now
  imports `Loader` directly. `constants.ts`, `AgentBot` and `Shimmer` also stay
  in `components/agentic` because another owner (motion) owns them.

## Removed after proving no importer

- `packages/agent-ui/model-picker/index.ts` - no module imported it; the
  `ModelPicker` registry names all point at `composer/ModelPicker.tsx`.
- `packages/agent-ui/fixtures/thread.ts` - no test or module imported it.
- `components/agentic/QuestionWidget.tsx` - old-path shim; no module imported
  it, and `@haru/agent-ui` exports the canonical
  `composer/QuestionWidget.tsx` directly.

## Known boundary debt

- `composer/ModelPicker.tsx` imports `agent-window/agentStore` to open Settings
  from the blocked-provider row. A package should not import a surface; the
  fix is an injected `openSettings` callback at the two composition sites.
  Until then the import is explicit here rather than hidden.
