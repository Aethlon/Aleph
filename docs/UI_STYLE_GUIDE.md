# HARU UI Style Guide

The canonical reference for HARU's frontend design system. Read this before
touching any UI. Violating these rules is the #1 cause of regressions.

The **agent window (ADE)** is the canonical visual reference: when the IDE and
the ADE disagree, the ADE's quieter, denser treatment wins.

---

## 1. Design philosophy

HARU's shell is **borderless**. There is no app-drawn outer frame and no nested
card chrome around the header, footer or work panes. Three techniques replace
borders (borrowed from opencode v2, Zed, and Atrium):

1. **Surface ladder** — depth comes from background lightness steps:
   `--bg-deep` (window) → `--bg-surface` (sidebar/chat) → `--bg-base`
   (editor canvas / expanded view). The header and footer sit on `--bg-deep`.
2. **Hairlines** — the only visual separators in the shell are a 1px
   `--border-subtle` line under the header, above the footer and between
   panes. They live on the resize handles or in a single inset shadow; never
   draw a box around a bar or a pane.
3. **Alpha overlays** — hover/active states are translucent text-colored washes:
   `--overlay-hover` (5%), `--overlay-active` (9%), `--overlay-pressed` (13%).
   Never add a border for a hover state.

Elevation (`--dock-shadow`, `--elevation-modal`) is reserved for **transient
surfaces**: popovers, menus, dialogs and tooltips. No shell pane is a floating
card. The one deliberate exception is the ADE's rounded workspace canvas
(§4), which is the content frame inside the window rather than a floating
panel.

## 2. Theme system (dynamic, always)

- **20 built-in themes** live in `apps/desktop/src/styles/tokens.css` as
  `.theme-*` classes on `<html>`, registered with labels and swatches in
  `apps/desktop/src/lib/theme/themes.ts` (`THEMES`). They are **10 dark / 10 light
  pairs of flavour**, not strict one-to-one pairs:

  | Dark | Light |
  |---|---|
  | `dark` (Ashen) | `light` (Porcelain) |
  | `midnight` (Midnight Blue) | `sand` (Warm Sand) |
  | `opencode-dark` (Graphite) | `opencode-light` (Paper) |
  | `dracula` | `nord-light` |
  | `nord` | `solarized-light` |
  | `tokyo-night` | `github-light` |
  | `catppuccin` | `catppuccin-latte` |
  | `obsidian` | `tokyo-day` |
  | `rose-pine` | `rose-pine-dawn` |
  | `github-dark` | `gruvbox-light` |

- Two extra user-created slots, `.theme-custom-dark` / `.theme-custom-light`,
  are written inline by `applyCustomTheme()`; they are not part of the 20.
- **Theme ids are stable and persisted.** The active mode (`themeMode`:
  `dark` | `light` | `system`) and the legacy `theme` id are stored in the
  `haru-storage` Zustand blob (`uiStore`). `resolveEffectiveTheme()` turns that
  into an id + mode; `applyHaruTheme()` applies it in both documents. Do not
  rename an id.
- **Every** style must use `var(--...)` tokens — hardcoded hex colors break
  theme switching. The only exceptions: syntax highlighting palettes and
  theme-independent brand constants.
- Semantic tokens derive from `--text-main` via `color-mix()` so all themes
  stay in sync automatically (`--overlay-hover`, `--dock-ring`, etc.).
- Dark/light: `color-scheme` + the `theme-*` class are set on `<html>`. If you
  add a color, add it for BOTH light and dark flavors.
- The agent window is a separate document and imports the design system
  itself (`agent-window.css` starts with `@import '../index.css'`). A new
  token is not visible there until it exists in `tokens.css`.

## 3. Two windows, one surface each

HARU runs two native Tauri windows, each hosting exactly one surface:

- **`agent` window** (`agent.html` → `src/agent-window/boot.tsx` →
  `SurfaceHost` → `AgentWorkspace`): the ADE. It is the only window created at
  startup (`apps/desktop/src-tauri/tauri.conf.json`).
- **`main` window** (`index.html` → `src/main.tsx` → `AppShell`): the IDE. It is
  declared with `create: false` and created on demand.

Rules:

- **Never hide, inert or unmount the other surface to switch.** The window
  switch (`WindowSwitch`) focuses or launches the other window through
  `lib/windowAgent` (`openMainWindow` / `openAgentWindow`); no window is
  closed.
- Each window keeps its own state naturally: IDE tabs, unsaved Monaco buffers
  and terminal PTYs live in the IDE webview; the ADE thread, draft and run live
  in the agent webview.
- A project handoff rides `PENDING_OPEN_PROJECT_KEY` plus
  `haru-xw:open-project`. An `ifEmpty` handoff (the window switch) only fills an
  IDE hub with no project; explicit opens (file links, review notes) may replace
  the workspace.
- The **window switch is icon-only at every width** (`WindowSwitch`): two
  slots, the current window as a non-interactive marker and the other as a
  button, both 15px icons with 1.5px strokes. Never add text labels.
- The ADE entry must never import the IDE entry (`src/main.tsx` / `App`); the
  chunk-graph check enforces this.

## 4. Layout contract (do not break)

### ADE (`agent.html` → `AgentWorkspace`)

```
CHROME (h 46px = --chrome-h, flat on --bg-deep; one hairline below)
  [⌂ Home] [◧ sidebar] ── drag region ── [window switch] [_ □ ×]
WORKSPACE ROW (full-bleed)
  RAIL SHELL (312px; 276px ≤1120px; 248px ≤960px; collapses to 0)
    New session
    Vanta Graph · Source Control · Automations
    Search sessions · Sessions list (project-toned rows)
    footer: utility nav + Settings
  CANVAS (fills the rest; rounded workspace card)
    Home dashboard / Home composer / conversation /
    Vanta / Source Control / Automations / Settings (embedded)
  RIGHT DOCK (optional, max 6 tabs; see §7)
```

- The **rail is flat and borderless**: `background: var(--bg-deep)`, no
  border, no gradient panel, no floating pill. Section labels are uppercase
  12px; conversation titles use `--haw-fs-md` (≈14.5px); timestamps 11px.
- The rail element itself is authored at 340px, but the `.haw-rail-shell`
  clips it to **312px expanded**. `rail.css` also defines a 64px collapsed
  strip, but the current workspace collapses the shell to **0 width** (with
  `inert` and `aria-hidden`) via the chrome toggle; do not describe the
  collapsed rail as a visible 64px strip unless that wiring changes.
- The **canvas is the one rounded card** in the ADE: 18px radius, 1px
  `color-mix` edge, inset highlight and soft shadow, inset `2px 10px 10px 4px`.
  It is the content frame, not a floating overlay.
- Settings replaces the canvas and hides the rail (`.is-settings-open`) while
  the thread stays mounted underneath; Back to chat restores it.

### IDE (`AppShell`)

```
TITLEBAR (h 3rem, flat on --bg-deep; one hairline below)
  [▾ project switcher] [Agent] ── (file search) ── [◧] [▤] [◫] [_ □ ×]
  (◧ side panel · ▤ terminal · ◫ agent panel. Session tabs are gone; open
   files live in the editor tab strip below, not up here.)
WORKSPACE ROW (full-bleed; no outer frame)
  RAIL (60px) │ SIDE VIEW (fills the rest) │ EDITOR │ CHAT (380–760, optional)
  Agent · Files │ header + active view        │ tab strip + Monaco + terminal
  Git · Memory  │                             │
   ─ bottom ─
   History · Settings
FULL VIEW (Git and Memory only; sidebar views never expand)
  RAIL (60px) │ EXPANDED VIEW (covers the editor/terminal) │ CHAT (optional)
SETTINGS (full page, no rail/header/footer)
  [< Back] [Settings]
  SETTINGS LIST (236px) │ SETTING DETAIL (fluid)
STATUS BAR (1.75rem, flat on --bg-deep; one hairline above)
  branch · indexing · agents · runtime · shell
```

- **All shell panes are flat.** Header, footer, rail/sidebar, editor and chat
  share one window surface and are separated by hairlines only. The IDE rail
  is **60px** (`--rail-w: 4.25rem`) at the default text scale; icons are
  **21px with 1.5px strokes**. The active item is one quiet text-coloured
  disc (no accent ring).
- Primary rail views are Agent window, Files, Git and Memory; the grid button
  opens secondary views (Insight, Database, Docker, Vanta); History and
  Settings sit in the bottom group, with Settings always last.
- **Panel toggles live in the titlebar** for the IDE. In the ADE, the chrome
  holds Home and the sidebar toggle, and the window switch.
- **The side view has no close button.** Clicking the active rail item (or its
  shortcut) collapses the pane to the 60px rail. A collapsed pane renders no
  side content, and the rail tile is no longer marked active.
- **Placement is fixed per view.** Files, Insight, Debug, Artifacts and History
  are sidebar-only and never expand. Git, Memory, Database and Docker are
  full-view-only: they cover the editor/terminal, keep the workspace
  header/footer, and sit beside chat when chat is open.
- Resizable panels use `src/components/ui/resizable.tsx` (shadcn-style
  wrapper over react-resizable-panels v4 `Group/Panel/Separator`). Layout sizes
  persist via `useDefaultLayout({ id, storage })`; keep `haru-main-layout` and
  `haru-center-layout` stable.

### Shared Home and Settings

Both windows render the **same components**:

- **Home**: `components/home/HomeDashboard.tsx` is the hub in both. The ADE
  opens it from `HomeView.tsx`; the IDE hub opens it from
  `components/ProjectSelector.tsx`. Per-surface difference: the ADE adds its
  composer, project scope bar, worktree/remote target and suggestions below
  the dashboard when composing; the IDE hub is the dashboard alone.
- **Settings**: `components/settings/SettingsOverlay.tsx` is one component.
  The IDE renders it as a fixed full page (`onClose`); the ADE renders it
  `embedded` inside the canvas. Both use the same 236px rail, the same grouped
  nav (`settingsNav.ts`) and the same tab bodies. `HIDDEN_SETTINGS_TABS`
  currently hides `extensions` from navigation while its body stays compiled.

## 5. Navigation and hidden surfaces

- **Artifacts and Debug are hidden from navigation for now.** Their code,
  union members, panel registry entries and restored tabs still resolve:
  Artifacts has no rail affordance (`LeftSidebar` comment) and Debug is
  filtered out of the "More views" menu (`moreEntries`). Do not delete them.
- In the ADE, the rail is the only navigation; there is no "Conversation
  History" item. `Ctrl K` and the search field open the session history
  window. The collapsed state hides the whole rail, not just its labels.
- The Orbit agents console opens from the status-bar chip as a centre view
  tab (`view:agents`).

## 6. Chat and thread model

- **There is one canonical thread in both windows.** The IDE chat panel and
  the ADE conversation are projections of the same data
  (`lib/agent/thread/useCanonicalThread.ts`), sharing selection, the live
  stream, queue/steer, history and drafts. Do not add a second chat path or
  read chat state from the legacy `pilotChatHistory` store field; it is a
  compatibility projection, and `threadActivity.ts` exists so the status bar
  cannot drift back into it.
- **Status rows show only authoritative terminal outcomes.** A row may say
  running, queued or unread; do not render a confident "done"/"failed" from an
  optimistic state. Pending runs are labelled pending.
- **Quote cards are context, not messages.** A quoted selection renders as a
  compact card above the composer; Enter in the comment field saves the quote
  and moves focus to the composer, never sends a quote-only prompt.
- **Chat has one copy action**, at the end of the final assistant turn.
  Per-code-block, per-diagram and selection-popup copy controls are removed
  from the transcript; document/artifact surfaces keep their own.
- **Widgets sit in the prose flow**: mermaid fences become a compact
  `Diagram` widget, Thinking is a borderless expandable trace line, browser
  screenshots render inline under the tool line.
- **The run check-in is two words** ("Did HARU get the work done? Yes / No"),
  borderless, once per run.
- Clipboard files become attachment chips under `.haru/attachments`; the
  prompt carries the project-relative path, never base64.
- Assistant prose uses `--font-assistant` (Geist Sans); code stays on
  `--font-mono`.

## 7. Right dock

`agent-window/right/RightPanel.tsx` owns a real tabbed dock (max 6 tabs,
`RightPanelKind` in `right/types.ts`):

| Tab | Component | Notes |
|---|---|---|
| Review | `ReviewPanel` | default; checkpoints, design, runs |
| Browser | `BrowserPanel` | embedded browser |
| Terminal | `TerminalPanel` | shell jobs |
| Open file | `FilePanel` | file preview + LSP (worktree-scoped) |
| Graph | `GraphPanel` | lazy Cytoscape stack |
| Git | `CheckoutGitPanel` | checkout-scoped |
| Supervisor | `SupervisorPanel` | Task → Dispatch → Gate board |
| Server files | `SftpBrowser` | **saved SSH profiles only; no auto-connect** |
| Canvas | `ComponentCanvas` / plan canvas | component preview |

- **Server files (SFTP)** reads the saved-server vault and connects only
  after the person presses "Browse files". Uploads/downloads go through the OS
  picker, credentials are never rendered, and host-key trust stays in
  Settings.
- The dock launcher advertises `Ctrl+Alt` chords (`R` review, `B` browser,
  `T` terminal, `P` files, `G` graph, `S` git, `U` supervisor, `F` sftp,
  `C` canvas); `Ctrl+Shift+T` reopens the last closed tab. Keep the map and
  the hints in sync.
- Closing the last tab collapses the dock.

## 8. Dictation

`components/dictation/*` is optional local voice input:

- Engine is **whisper.cpp with the English `ggml-base.en` model**, running on
  this device. Setup is **explicit**: nothing downloads until the person asks;
  the button then reports the engine/model download (the base.en model is
  ≈148 MB, as reported by the backend) with progress, and already-verified
  files are skipped on retry. Audio never leaves the device.
- Shortcut: **Ctrl+Shift+Space** (Windows/Linux) / **Cmd+Shift+Space**
  (macOS), handled only while the composer is the focused context. Escape
  cancels while listening or transcribing.
- A transcript **inserts at the caret** in the composer (replacing a
  selection) and **never auto-sends**. Empty or non-speech output leaves the
  draft unchanged.
- Capture is bounded (16 kHz mono, 60 s max, 350 ms minimum) and is torn down
  on cancel, unmount and error.

## 9. Providers

Providers are **API-key/account connections**, not external harnesses:
Settings → Providers, or the first-run provider gate (`FirstRunProviderSetup`).
HARU uses model providers only (OpenAI, Anthropic, Google, DeepSeek, OpenCode
Go, custom endpoints). **OpenCode Zen free models are separate from OpenCode
Go**: Zen is a free-model catalog, Go is an account/API-key provider. Claude
Code, Codex, OpenCode CLI, Cursor, Grok and ACP are competitive context, not
executors. Keys stay in the OS credential store and are never returned to the
model.

## 10. Tokens: typography, icons, spacing

Only source-backed values are listed. Where a token is relative, the default
14–15px base is shown parenthetically.

| Token | Value | Source |
|---|---|---|
| UI font (IDE) | `Inter` → system | `tokens.css --font-sans` |
| UI font (ADE) | `DM Sans` → `Inter` → system | `agent-window.css` |
| Assistant prose | `Geist Sans` (`--font-assistant`) | `tokens.css` |
| Mono | `JetBrains Mono` | `tokens.css` |
| Base text size | user range **13–22px**, default **15px** | `uiStore.ts` (`APP_FONT_SIZE_*`) |
| Declared root base | 14px | `tokens.css --font-size-base` |
| IDE type steps | `--font-3xs` = base, then ×1.0556 … ×1.7778 | `tokens.css` |
| ADE type steps | `--font-3xs` clamp(10.5px, base×0.82, 14px) … `--font-4xl` clamp(31px, base×2.25, 46px) | `agent-window.css` |
| ADE reading column | 1040px (`--haw-column`) | `agent-window.css` |
| ADE gutter | 1.85rem (`--haw-gutter`) | `agent-window.css` |
| Icon sizes | IDE rail 21 / ADE rail nav 24 / ADE chrome 23 / switch 15 / dock tab 15 | `LeftSidebar.tsx`, `Rail.tsx`, `Chrome.tsx`, `WindowSwitch.tsx`, `RightPanel.tsx` |
| Icon strokes | 1.5 rail and switch; 1.6–1.7 chrome/dock | same files |
| IDE rail width | 60px (`--rail-w: 4.25rem`) | `tokens.css` |
| ADE rail width | 312px (276 ≤1120, 248 ≤960), collapsed 0 | `agent-window.css` |
| Settings rail | 236px | `settings.css` |
| Titlebar height | IDE 3rem; ADE 46px | `tokens.css`, `agent-window.css` |
| Status bar | 1.75rem | `tokens.css` |
| Radii | 6 / 8 / 12 / 16; ADE composer 12, canvas 18 | `tokens.css`, `agent-window.css` |
| Spacing | `--dock-gap` 8px, `--panel-pad` 0.75rem | `tokens.css` |
| Motion | 0.12–0.24s, ease `[0.16, 1, 0.3, 1]`; rail 220ms; running pulse 1200ms | `agent-window.css`, `rail.css` |

## 11. Component inventory by layer

| Layer | Files |
|---|---|
| Shell / surfaces | `layouts/AppShell.tsx`, `agent-window/SurfaceHost.tsx`, `AgentWorkspace.tsx`, `chrome/Chrome.tsx`, `components/WindowSwitch.tsx` |
| Navigation | `layouts/workspace/LeftSidebar.tsx`, `agent-window/rail/Rail.tsx`, `components/settings/settingsNav.ts`, `SettingsOverlay.tsx` |
| Workbench | `components/SlidePanelViewer.tsx`, `components/viewTabs/registry.ts`, `builtinViews.tsx`, `components/editor/MonacoEditor.tsx` |
| ADE canvas | `agent-window/canvas/{Canvas,HomeView,ProjectScopeBar,ConversationView,RunStatus,ChangedFiles}.tsx` |
| Composer | `agent-window/composer/ComposerShell.tsx`, `components/composer/*` |
| Right dock | `agent-window/right/{RightPanel,FilePanel,BrowserPanel,TerminalPanel,GraphPanel,VantaView}.tsx`, `components/sftp/SftpBrowser.tsx` |
| Agent consoles | `components/agents/AgentPanel.tsx`, `agent-window/review/*`, `supervision/SupervisorPanel.tsx` |
| Chat primitives | `components/agentic/*` (`ProgressDots`, `MessageList`, `ThreadTranscript`, `TaskSections`, …) |
| Dictation | `components/dictation/{DictationControls,useDictation,dictationCore}.ts` |
| State | `store/index.ts`, `terminalStore.ts`, `sessionStore.ts`, `haruStore.ts`, `agentRunStore.ts`, `agent-window/agentStore.ts`, `prefs.ts` |
| Design system | `styles/tokens.css`, `workspace.css`, `agent-window/agent-window.css`, `rail/rail.css`, `settings/settings.css` |

## 12. Adding a feature

Use the real registry; never add a branch to the shell.

| Feature | Where |
|---|---|
| IDE centre view | `registerViewTab({ id, name, boundary, render })` in `components/viewTabs/builtinViews.tsx` (registry: `components/viewTabs/registry.ts`) |
| Command | `registerCommands(...)` from `lib/commands/registry`, seeded in `lib/commands/haruCommands.tsx` |
| Settings section | `SettingsTabId` + `SETTINGS_TAB_GROUPS` + keywords in `components/settings/settingsNav.ts`; label/icon in `TABS` and a lazy body in `SettingsOverlay.tsx` |
| IDE rail item | `SidebarItem` union + `PRIMARY_ITEMS` / `MORE_ITEMS` / `BOTTOM_ITEMS` in `layouts/workspace/LeftSidebar.tsx`, plus the panel registry |
| ADE right-dock tab | `RightPanelKind` in `agent-window/right/types.ts`, `TAB_META` + body switch + chord map in `RightPanel.tsx` |
| Backend boundary | A Tauri command in `apps/desktop/src-tauri/src` (registered in `lib.rs`), wrapped by a typed `lib/api/*.ts` client, called with `invoke` from `@tauri-apps/api/core`; events via `listen` and the `haru:` namespace |

Rules for the boundary: never call `invoke` from a component when a
`lib/api` wrapper exists; never return credentials or tokens in state or
errors; keep event names `agent-stream:*`, `session.*`, `swarm.dag.*`,
`world.*`, `lsp-*`, `indexing-*`, `diagnostics-updated`, `sys-metrics` stable.

## 13. Components & styling rules

- **Icons:** `@phosphor-icons/react` ONLY. No other icon library and no emoji
  glyphs in chrome. Use `components/PhosphorIcon`; active toggles and selected
  navigation pass `filled` for the solid weight. Agents contexts use
  `ChatCircleDotsIcon`; chat contexts use `ChatCircleIcon`.
- **Naming:** `Haru` / `haru:` / `haru-*` only (events, keys, classes, types).
  Never introduce `nori` names. Only exception: legacy billing URL in
  `lib/billing.ts`.
- **Animation:** `framer-motion`. Content transitions ≤ 240ms with
  `ease: [0.16, 1, 0.3, 1]`; micro-interactions (whileTap) 0.12–0.18s; the
  running indicator pulses at 1200ms.
- **Loading indicator:** `components/agentic/ProgressDots.tsx` for ANY running
  agent/session/task. Never invent a spinner or rotate a glyph.
- **Styling:** Tailwind (bridged in `shadcn.css`) or inline styles with
  `var(--...)` tokens; never hardcode colors/spacing outside `tokens.css`.
- **Human language:** plain sentences, lowercase except proper nouns.
- **Keyboard hints:** `.haru-kbd` (mono, uppercase, small).
- **Empty states:** icon + sentence + one action (`StateBlock`).
- **Status bar chips:** `.haru-status-chip`; the "files changed" chip and its
  preview card live in the status bar.
- **Editor:** Monaco only for file tabs. Never import
  `monaco-editor/esm/...` deep paths; add worker shims under
  `lib/editor/workers/`.
- `cn()` is `tailwind-merge`-based (`lib/utils.ts`). `@/` aliases are NOT
  configured — import relatively.
- Don't modify vendored repos (`opencode/`, `zed/`, `reference code/`).

## 14. Accessibility, responsive and motion rules

**Accessibility**
- Every icon-only control has an `aria-label`; toggles also carry
  `aria-pressed`, tabs `aria-selected`, current items `aria-current`.
- Focus is always visible: `outline: 1px solid var(--accent)` with a 1–2px
  offset (or `-1px` inside dense rows). Never remove the focus ring.
- The IDE rail is a `toolbar` with a roving `tabIndex`: arrows move, Home/End
  jump, exactly one item is tabbable.
- Dialogs are real dialogs: `role="dialog"`, `aria-modal`, labelled title,
  focus moved to a safe action, Tab trapped, focus restored on close.
- A hidden pane (collapsed rail, closed dock, inactive tab) is `inert` +
  `aria-hidden`, so its controls are never focusable. Each window hosts one
  surface; there is no hidden second surface to gate.
- Respect `prefers-reduced-motion` (see `rail.css`, `workspace.css`).

**Responsive**
- IDE: chat becomes a floating overlay below **900px** (`chatAsOverlay`).
- ADE: rail shell narrows at **1120px** (276px) and **960px** (248px); below
  **720px** `useNarrowRail()` reports narrow and the rail is forced collapsed.
- ADE Home grid collapses to one column at **820px**.
- The default layout must survive a 1280px window; gutters collapse via
  `@media` in `workspace.css`.
- The design-mode preview webview must keep the same
  `additionalBrowserArgs` as other windows (Windows WebView2 rejects a second
  environment with different options).

**Motion**

| Interaction | Duration / easing |
|---|---|
| Surface/panel content | ≤ 240ms, `[0.16, 1, 0.3, 1]` |
| Micro (whileTap) | 0.12–0.18s |
| Rail collapse | 220ms width, 160ms opacity |
| Running dot | 1.2s pulse |
| Hover/active | 0.12–0.15s ease-out |

## 15. Verification checklist (run before marking UI done)

1. `npx tsc --noEmit` — zero errors.
2. `npm run lint` — zero errors (pre-existing `no-explicit-any` warnings are
   tolerated, do not add new ones).
3. `npm run test` — all green.
4. `npm run build` — succeeds (the chunk-graph check runs here).
5. Switch through several dark and light themes in Settings → no hardcoded
   color shows.
6. Switch between the ADE and the IDE windows: both stay usable, the IDE keeps
   its tabs, unsaved buffers and a running terminal, and the ADE keeps its
   thread, draft and run.
7. Resize below 900px (chat overlay), 960/1120px (ADE rail steps) and 720px
   (rail forced collapse); no pane overflows.
8. Keyboard: Tab reaches the rail once and arrows move within it; Escape
   closes the right dock, history and settings; `Ctrl+K` opens the palette.
9. Settings: switch sections, confirm the reveal stays under 240ms, and that
   Back returns to the unchanged thread.

## 16. Backend contracts (frontend-facing)

- Sub-agents/DAGs: `lib/api/swarm.ts` (`swarm_dag_*`, `swarm_run_sub_agent`,
  events `swarm.dag.*`, `agent-stream:sub_agent_progress`, `session.subagent.*`).
- Harness world state: `world_get_state`, `world_awareness` +
  `world.session.upsert/update`, `world.dag.upsert/update` (backend
  `src/world.rs`). Agents get own-project awareness in the system prompt
  (`agent/prompt.rs`) and the read-only `world_status` tool.
- Sessions/threads: `lib/api/harness.ts` + `session-event` Tauri events;
  worktrees via `lib/api/worktree.ts`.
- Remote/SFTP: `lib/api/remoteServers.ts` over `remote_servers.rs` and the
  encrypted `remote_credentials` store.
- LSP: `lib/lsp/*` over the Rust proxy (`lsp_*` commands).

---

## Appendix A — Orbit console (`view:agents`)

Everything below is additive to §3–§14; where it differs, it wins.

### Reach

| Route | Action |
|---|---|
| Status-bar agents chip | `openViewTab('agents', 'Agents')` — opens/focuses the centre tab |
| `haru.toggle-agents-view` | Toggles the same tab (closes it when already active) |
| Titlebar **Agent** button, `haru.new-session`, `haru.open-agent-workspace` | The ADE surface (the place work is created) |

The ADE is where work is *created*; the Orbit tab is where work is *watched*.
Never collapse the two.

### Mounting

`view:agents` is a normal entry in `slidePanelTabs`, so tab chrome, splits,
drag-between-panes and `Ctrl+W` come for free. A `view:<id>` tab is not a file:
it has no Monaco model and no path on disk. `SlidePanelViewer` detects it with
`isViewTabPath(path)` and hands off to `viewTabs/ViewTabHost`, which looks the
id up in `viewTabs/registry.ts` and calls that view's render function. There is
no `AgentViewOverlay` and no absolute overlay in `AppShell`.

To add a view: `registerViewTab(...)` in `viewTabs/builtinViews.tsx`. Do not add
a branch to `SlidePanelViewer` or `AppShell`. `viewTabId()` normalises ids, so
`openViewTab('view:lsp-errors')` and `openViewTab('lsp-errors')` resolve to the
same tab.

### Fullscreen

`WindowControls` gives every `view:` tab a maximize control. Maximizing
promotes it to the whole pane (a `ResizeObserver` drives reflow, so a graph or
log relays out instead of stretching), and demoting restores the split.

### Sections

- **Runs** — every `AgentRun` in `agentRunStore`: id, goal, kind, status,
  turns, elapsed, current tool/file, error, summary, findings, modified files.
- **Pipelines** — every `DagRecord`: dag id, goal, status, task count, current
  stage, per-task status, error. Cancel via `cancelDag`.
- **World** — `worldStore` (`world.session.*` / `world.dag.*`): sessions and
  pipelines in *this* project, with `harnessAbort` / `cancelDag`.

Row + detail visuals live in `components/agents/shared/AgentRunViews.tsx` and
are shared with the ADE run dock — never fork a copy per surface.

### Rules for this surface

- **No polling.** Both stores push deltas; subscribe and render. The only
  timer allowed is ONE shared 1s interval for relative elapsed labels, and
  only while something is in flight.
- Running state = `ProgressDots`, per row and in each section header. Never a
  spinner, never a rotating glyph.
- Empty / loading / error = icon + one sentence + one action (`StateBlock`).
- Selection linkage: "Focus run" switches to the run's project and opens the
  file it is on. Abort through `harnessAbort(run.parentSessionId)`; the
  `ui-panel` placeholder parent is not abortable and the panel says so.
- Transitions stay ≤ 240ms on `ease: [0.16, 1, 0.3, 1]`; `whileTap` 0.14s.
