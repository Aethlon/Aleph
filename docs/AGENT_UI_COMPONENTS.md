# Agent UI component map

The standalone agent window follows the [shadcn AI Elements](https://ui.shadcn.com/docs/ai-elements)
patterns. AI Elements is a copy-in registry, not a package: each pattern is
composed from shadcn primitives (`Trace`, `Attachment`, …) and owned by this
repo. This page keeps the mapping honest.

## Installed / adapted

| shadcn AI Elements | HARU implementation | Notes |
|---|---|---|
| Attachment | `components/ai-elements/attachments.tsx` | Registry item `new-york-v4/attachment` adapted to tokens/Hugeicons; no Tailwind palette, cva or `radix-ui` dependency. |
| Sources | `components/ai-elements/sources.tsx` | Provider citations (OpenAI annotations, Anthropic citations, Gemini grounding) projected as `parts.sources`, with web-tool output as fallback. |
| Queue | `components/ai-elements/queue.tsx` | Trace-based section for follow-ups; cancel calls `harness_cancel_queued`. |
| Trace | `components/ui/trace.tsx` | Shared primitive for reasoning, tools, sources and queue. |
| Confirmation | `components/ai-elements/confirmation.tsx` | Tool approval queue. |
| Context | `components/ai-elements/context.tsx` | Context-window meter in the thread header. |
| Inline Citation | `components/ai-elements/inline-citation.tsx` | Used by web-search tool rows. |
| Reasoning | `components/ai-elements/reasoning.tsx` | Live + persisted thinking. |
| Tool | `components/ai-elements/tool-trace.tsx` | Tool call → output. |
| Terminal | `components/ai-elements/terminal.tsx` | Command trace row. |
| Suggestion | Home chips in `canvas/HomeView.tsx` | Seeds the composer. |
| Question | `components/ai-elements/question.tsx` | Model emits a `question` fence; answer sends the next turn. |
| Open in chat | `lib/windowAgent.ts` + code block/artifact actions | Seeds the agent composer from the IDE or the agent window. |
| Message + actions | `canvas/ConversationView.tsx` (`Bubble`, `MessageActions`) | Copy / Quote per reply. |
| Chat / scroller | `ConversationView` + jump-to-latest | Auto-follow only when at the bottom. |
| Prompt Input | `composer/ComposerShell.tsx` | Mentions, slash actions, attachments, model/worktree context, queue/steer. |
| Plan | Plan-approval card + `agent-window/plan/PlanEditor.tsx` | PlanReview editor with add/edit/reorder, planflow task persistence, approve/reject gate. |
| Code Block | `components/chat-code.tsx` | Highlighting, copy, run, line numbers, collapse. |
| Image | `chat/render-markdown.tsx` `InlineImage` | Local paths are contained to the checkout. |
| Web Preview | `agent-window/right/BrowserPanel.tsx` | Inline loopback iframe, sandboxed; a DevTools button opens the same URL in a capability-free preview webview. |
| Checkpoint | `packages/agent-ui/checkpoint/CheckpointBar.tsx` | Thread snapshots above the composer; the unused local rail/canvas copies were removed. |
| Task | `components/agents/shared/AgentRunViews` | Run/DAG detail dock. |
| Model Selector | shared `ModelPicker` in the composer | Provider + model. |
| Loader / Shimmer | `Loader` (`packages/motion`), `.haru-shimmer` | Running states; `dots` for agents, `lattice` for status matrices. |

## Deliberate gaps

- **Attachments** are files by reference plus real vision input for images:
  text files are read by the agent from their project-relative path; PNG,
  JPEG, WebP and GIF files are encoded as provider content parts (OpenAI
  `image_url`, Anthropic base64 blocks, Gemini `inlineData`) on the opening
  turn. The backend re-validates every path against the checkout, caps at four
  images / 5 MB each, and never persists image bytes in the chat row.
- **Queue** is the follow-up queue, not an agent-authored todo list.
- The inline browser remains the default. DevTools opens a separate loopback
  webview (`browser-preview`) with the WebView inspector enabled, because a
  sandboxed cross-origin iframe cannot host DevTools. It has no Tauri capability
  entry, and the URL is re-validated as loopback in Rust. Element picking still
  uses the detached `design-preview` window.
