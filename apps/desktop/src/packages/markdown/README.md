# @haru/markdown

The one markdown and generative-UI surface for HARU. Chat, the ADE
conversation, artifacts and the IDE all render through this package; the old
paths under `components/` and `components/chat/` are re-export shims.

## Layout

```
packages/markdown/
  MarkdownRenderer.tsx   AST -> chat/document prose, tables, links, images
  StreamingMarkdown.tsx  partial-token renderer with a retrying boundary
  CodeBlock.tsx          fenced code (lezer highlight, copy, collapse)
  MarkdownCode.tsx       inline code + the code dispatcher
  CodePreview.tsx        live component-preview fences (lazy)
  DiffBlock.tsx          read-only unified/split diff
  MathBlock.tsx          KaTeX inline/block (trust disabled)
  MermaidDiagram.tsx     strict mermaid + Rust fallback
  TerminalOutput.tsx     command + output transcript
  JsonViewer.tsx         pretty JSON that never throws
  GenUIRenderer.tsx      declarative haru-ui widgets (shared by ADE + IDE)
  LogicCanvas.tsx        validated haru-flow plans
  markdown-ast.ts        pure block/inline parser
  diff.ts / copy.ts      diff engine and clipboard helper
  imageSource.ts         image-source safety policy
  citationLinks.ts       citation URL policy
  agent-envelope.ts      structured report envelope
  registry.ts            canonical name -> file -> status
  MISSING.md             deferred renderers
```

## Rules

- **Never throw on model output.** A bad fence or malformed `haru-ui` JSON
  degrades to its source; `RenderBoundary` is the last line of defence.
- **No literal colours.** Use `var(--…)` tokens; the package must work in all
  20 themes and in both the IDE and ADE documents.
- **One GenUI renderer.** The IDE may pass a compact flag; it does not get a
  second implementation.
- **Image sources stay bounded.** Remote images are never auto-fetched; local
  paths must stay inside the checkout; SVG/executable data URLs are refused.
- **Citations only for public URLs.** Loopback, private-network and
  credential URLs render as ordinary links.
- **Shims, not copies.** Old files re-export this package so a caller can move
  one path at a time.

## Verification

```powershell
cd apps/desktop
npx tsc --noEmit
npx eslint src/packages/markdown
npx vitest run src/packages/markdown --maxWorkers=1
```
