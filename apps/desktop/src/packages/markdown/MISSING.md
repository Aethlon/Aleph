# Missing / deferred markdown renderers

`registry.ts` is the source of truth for what exists. Everything below is a
known gap, kept here so a later pass does not rediscover it.

## Not implemented in this pass

| Name | Why it is deferred | Where it would go |
| --- | --- | --- |
| `ShikiCodeBlock` | Shiki is not a dependency; `CodeBlock.tsx` uses the existing lezer highlighter. | `CodeBlock.tsx` (alternate highlighter) |
| `StreamdownAdapter` | `streamdown` is installed at the app level but is not adopted here; `StreamingMarkdown` uses the owned parser. | `StreamingMarkdown.tsx` |
| `CompactGenUI` | The IDE may render GenUI more compactly, but that is a `compact` prop on `GenUIRenderer`, never a second renderer. | `GenUIRenderer.tsx` |

## Resolved in the markdown/chat sweep

- `GenUITerminal` - the GenUI `terminal` block now renders through
  `TerminalOutput` (with `copyable`), not its own markup.
- `GenUIRawJson` - the raw-source toggle now renders through `JsonViewer`
  with its own copy action.
- Payload caps - the parser stops nesting at `MAX_MARKDOWN_NESTING` and
  truncates tables past `TABLE_ROW_CAP` / `TABLE_COLUMN_CAP`; the GenUI parser
  refuses sources over `MAX_GENUI_SOURCE_CHARS` and caps `MAX_GENUI_BLOCKS`.
- Loaders - the pending report, lazy diagram, streaming widget and image
  preview states all use the canonical `Loader` from `packages/motion`.

## Consolidation still to do

- `render-markdown.css` and `genui.css` are now package-local, but
  `logic-canvas.css` and `MermaidDiagram.css` still style components that reach
  outside the package (cytoscape, mermaid). Keep them with their owners.
- `chat-code-lezer.ts` stays in `components/` because the file panel and review
  panel also use it; only the code-block renderer moved.
- `ComponentDiagram` and `ImageLightbox` remain outside the package (they are
  general UI, not markdown).

## Compatibility shims

`components/chat/*` re-exports that are still live because callers live outside
the markdown/chat area (migrate those callers, then delete the shim):

| Shim | Remaining callers |
| --- | --- |
| `render-markdown.tsx` | `packages/agent-ui/transcript`, `packages/agent-ui/artifacts`, `agent-window/canvas` |
| `GenUiRenderer.tsx` | `agent-window/tasks` |
| `copy.ts` | `agent-window/right`, `agent-window/canvas`, `components/ai-elements`, `components/settings` |
| `diff.ts` | `components/editor/gitDiffSource.ts` |
| `InlineDiff.tsx` | `components/message.tsx` |
| `markdown-ast.ts` | `components/ArtifactMarkdown.tsx` |
| `LogicCanvas.tsx` | `agent-window/right/RightPanel.tsx` (lazy) |
| `logicCanvasEvents.ts` | `agent-window/canvas/ConversationView.tsx` |

Deleted in this sweep (no callers left after the in-area tests were migrated to
`packages/markdown`): `agent-envelope.ts`, `citationLinks.ts`, `imageSource.ts`.
