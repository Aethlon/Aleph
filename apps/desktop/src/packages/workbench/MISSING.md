# Missing from `@haru/workbench`

The inventory is `registry/inventory.ts`: canonical name → file → status.
This file explains everything that is not `canonical`, plus the alignment that
is still pending.

## Adapters (name is stable, implementation lives elsewhere)

| Name | Implementation | Why it has not moved |
|---|---|---|
| `WindowControls` | `components/WindowControls.tsx` | Caption buttons depend on `useWindowChrome` and Tauri; both shells already import the same component. |
| `ProjectSwitcher` | `layouts/workspace/ProjectSwitcher.tsx` | It reads the IDE project store and the folder dialog. The ADE uses its own project rail/picker. |
| `ProjectPicker` | `agent-window/canvas/ProjectPickerDialog.tsx` + `components/ProjectSelector.tsx` | These are two different surfaces (modal vs hub page); merging them would change behaviour. |
| `CommandPalette` | `components/command-palette/CommandPalette.tsx` | It is bound to the command registry and per-shell runtime hooks. |
| `SurfaceHost` | `agent-window/SurfaceHost.tsx` | It is the ADE entry surface; the reusable pane primitive (`SurfacePane`) lives here. |

Adapters are deliberately **not** re-exported from `index.ts`. They reach a
surface's module graph, and the ADE boot must not pull the IDE entry in through
a shared chunk (`scripts/check-haru-chunk-graph.mjs`).

## Still surface-specific

- **Rail contents.** `ActivityBar` owns the rail mechanics, but the IDE's view
  list (`layouts/workspace/LeftSidebar.tsx`) and the ADE's project rail remain
  their own data.
- **Top-bar styling.** `AppTopBar` shares the slots; the IDE and ADE stylesheets
  still own the look.
- **Status content.** `StatusBar` / `StatusBarItem` are the shared shape. The
  IDE's `BottomStatus` is the rich content implementation and the ADE has no
  status bar yet.
- **Dock content.** `DockPanel` / `DockTabs` are generic; the IDE chat
  workspace dock now adopts them (`layouts/workspace/ChatDock.tsx`), while the
  ADE activity dock and the IDE bottom dock have not yet.
- **Notifications.** `NotificationHost` is surface-agnostic; the IDE still
  renders `components/Toasts.tsx` (store-bound) and the ADE its own sync note.
- **Editor tab strip.** `TabStrip` / `WorkspaceTab` are generic; the IDE's
  Monaco tab strip (`SlidePanelViewer` → `TabBar`) is still its own control.
- **Command palette, project pickers, window controls, surface host** are
  reachable through the adapters above, not through the barrel.

## Deliberately not built

- No second layout infrastructure: the IDE and the ADE are two presets
  (`layouts/ide.layout.ts`, `layouts/ade.layout.ts`) over one persistence. They
  are separate native windows, not two panes of one host.

## Alignment backlog

1. Give the ADE a `StatusBar` (it has none).
2. Move the ADE activity dock onto `DockPanel`/`DockTabs`.
3. Move the IDE editor tab strip onto `TabStrip`/`WorkspaceTab`.
4. Adopt `NotificationHost` in both surfaces and retire the duplicate toast
   hosts.
5. Move `ProjectSwitcher` behind a surface-neutral project port once the ADE's
   rail and the IDE's titlebar agree on one project model.
