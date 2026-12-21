# @haru/ui — the shared design system

This folder is HARU's **logical** UI package (`packages/ui`). It owns the
theme contract, the canonical primitives, the composed patterns and the
component registry. `components/ui/*` now contains compatibility shims that
re-export the canonical primitive implementations from here.

The canonical visual reference is the **agent window (ADE)**. When the IDE and
the ADE disagree, the ADE's quieter, denser treatment wins. Read
`docs/UI_STYLE_GUIDE.md` before changing anything in this folder.

## Layout

```
packages/ui/
  tokens/        the theme contract, imported through tokens/index.css
    foundation.css    :root palette, surfaces, metrics, scales
    aliases.css       canonical semantic aliases (surface/ink/stroke/state)
    density.css       data-density compact | default | comfortable
    themes.css        20 built-in palettes + grouped light-only rules
    custom-themes.css derivation for user themes
    icon.css          --icon-* steps + stroke widths
    z-index.css       one ordered stacking ladder
    motion.css        durations + easings
    breakpoints.css   documented responsive cutoffs
  themes/        theme-mode attribute contract (data-theme-mode)
  primitives/    canonical primitives (moved from components/ui)
  patterns/      token-only composed patterns
  icons/         icon adapter + stroke/size constants
  registry.ts    inventory: name -> file, upstream, status
  MISSING.md     inventory names with no implementation (and aliases)
  docs/          token and structure notes
```

## Rules

- **Token-only.** Outside `tokens/` (the theme contract itself), no raw hex or
  rgba anywhere in this folder (enforced by `scripts/ui-audit.mjs`). Use
  `var(--…)`, `color-mix(in srgb, var(--…) …)`, or an `--overlay-*` wash.
- **Old paths stay importable.** Every moved primitive keeps a shim in
  `components/ui`; do not migrate another surface's imports for them.
- **Surface ladder, not borders.** Depth comes from `--bg-deep → --bg-surface →
  --bg-base`; hairlines are `--border-subtle`; hover/active are the
  `--overlay-*` washes. No nested bordered cards or dividers.
- **Icons** are `@phosphor-icons/react` through `components/PhosphorIcon`.
- **Running states** use the canonical `Loader` from `packages/motion`
  (`variant="dots"`, 1200ms pulse), never a spinner.
- **Motion** stays ≤ 240ms on `--motion-ease-standard`; micro-interactions
  120–180ms.
- Keep the root `index.ts` pattern + registry only. Importing it from the ADE
  must not pull the primitive surface into the agent entry chunk.

## Adoption map

`registry.ts` tracks what exists; this table tracks what a real surface
imports. A primitive with no consumer is inventory, not a design system, so
keep it current when a surface starts or stops using one. The vitest guard in
`__tests__/adoption.test.ts` enforces the wired rows below.

Wired (external consumers, ignoring `components/ui` shims and this package):

| Primitive | Consumers |
|---|---|
| Button | `settings/tabs/AppearanceTab`, `packages/settings/shared` |
| ButtonGroup | `settings/tabs/AppearanceTab` |
| Badge | `settings/ThemePicker` |
| Input | `settings/ThemePicker` |
| DropdownMenu | `settings/ThemePicker`, `settings/tabs/AppearanceTab` |
| ScrollArea | `components/ThemePicker` |
| Separator | `packages/settings/SettingsPage` |
| Tooltip | `packages/ui/primitives/toast` (the IDE toast host renders `ToastItem`) |
| Select | `settings/tabs/{Agent,Env,Mcp,SourceControl}`, `packages/settings/shared` |
| Popover | `settings/tabs/StorageTab`, `ai-elements/context`, `agent-window/canvas`, `agent-ui/composer/ModelPicker` |
| ContextMenu | `agent-window/rail/Rail`, `features/terminal/TerminalPanel` |
| HoverCard | `ai-elements/inline-citation` |
| Resizable | `components/SlidePanelViewer`, `workbench/layout/SplitPane`, `agent-window/canvas/ConversationView`, `features/terminal/TerminalSplitView` |
| Modal | `settings/tabs/{Servers,Storage}`, `sftp/SftpBrowser`, `agent-window/canvas/ProjectPickerDialog`, `agent-window/onboarding/FirstRunProviderSetup` |
| Table | `settings/tabs/SkillsTab`, `agent-window/tasks/SchedulesTab` |
| Toast / Toaster | `agent-window/boot`, `agent-window/SyncNoteToast`, `agent-window/useCompletionAlerts`, `components/Toasts` |
| ImageLightbox | `ai-elements/tool-trace`, `packages/markdown/MarkdownRenderer` |
| Item | `ai-elements/confirmation`, `packages/agent-ui/approval/ToolApproval` |
| Trace | `ai-elements/*`, `packages/agent-ui/reasoning/*` |
| Checkpoint | `agent-window/canvas/ChatCheckpoint` |
| Collapsible | `components/reasoning` |
| ProgressTracker | `agent-window/plan/PlanProgress` |
| StateBlock | `components/agents/AgentPanel`, `components/cost/PanelChrome`, `packages/agent-ui/*` |
| ErrorBoundary | `packages/markdown/*` |
| ThemeSwatches | `components/ThemePicker`, `components/settings/ThemePicker` |

Deliberately unwired right now, with the reason:

| Primitive | Why no consumer |
|---|---|
| Card | The shell is borderless: depth is the surface ladder plus hairlines, and a bordered card around a pane or setting group is exactly the nested chrome the style guide forbids. |
| Marker | Text-highlight affordance with no owned surface that needs it; markdown highlights go through the markdown package. |
| Progress | No determinate progress source in the owned surfaces; LSP installs report stage strings, and the guide mandates `Loader` (`variant="dots"`) for running agent states. |
| Spinner | Content loading uses skeletons; running agent/session/task states must use `Loader`. |
| Tabs | The tab-like surfaces (settings rail, editor tab strip) are vertical/closeable navigation, not an ARIA tablist; forcing `Tabs` there would lose behaviour. |

## Adding a theme

Two edits only:

1. Add a `ThemeEntry` to `apps/desktop/src/lib/theme/themes.ts` (id, label, mode,
   five swatch colours).
2. Add one `.theme-<id>` block to `tokens/themes.css` with the full surface
   ladder, five text tones and the accent pair.

Grouped light-only rules match `<html data-theme-mode="light">` first and keep
the historical class list as a fallback, so a new light theme needs no third
edit. `themes/mode.ts` publishes the attribute.

## Adding a component

1. Primitives: `primitives/MyPrimitive.tsx`, export from
   `primitives/index.ts`, add a shim at `components/ui/MyPrimitive.tsx`.
2. Patterns: `patterns/MyPattern.tsx`, export from `patterns/index.ts`.
3. Register it in `registry.ts` (or list it in `MISSING.md` if it has no real
   implementation yet).
4. Add a focused test under `__tests__/`.
