# @haru/workbench

Shared shell infrastructure for HARU's two surfaces: the IDE (`AppShell`) and
the agent window / ADE (`AgentWorkspace`). It is a **logical module** inside the
single `haru` frontend package - there is no separate npm package and no build
step. Import it relatively:

```ts
import { AppTopBar, SidebarFrame, IDE_LAYOUT } from '../packages/workbench';
```

The package is **borderless** by contract: depth comes from the surface ladder,
separation from hairlines, and state from alpha overlays
(`docs/UI_STYLE_GUIDE.md` §1). No component here draws a box around a bar or a
pane.

## Structure

| Path | Contract |
|---|---|
| `types.ts` | Pure layout vocabulary: `SurfaceId`, `RegionSpec`, `PanelSpec`, `LayoutPreset`, `SizeSpec`. |
| `layouts/ide.layout.ts` | IDE preset: `haru-main-layout` (tool / center / chat) and `haru-center-layout` (editor / terminal). The single source of tool-panel geometry re-exported by `layouts/toolPanel.ts`. |
| `layouts/ade.layout.ts` | ADE preset: `haru-thread-workspace` (conversation / activity dock) and dock width bounds. |
| `shell/WorkbenchShell.tsx` | The AppShell foundation: one full-height column, surface marker, optional fade-in, row and footer slots. |
| `shell/AppTopBar.tsx` | Slot API (`left`, spacer, `center`, `right`) for both top bars. Styling stays per surface. |
| `shell/SurfacePane.tsx` | One hosted surface pane: `display:none` + `inert` + focus restore + resize on reveal. |
| `navigation/ActivityBar.tsx` | Rail mechanics: one roving tab stop per group, arrows/Home/End, pressed state, badge, portalled tooltip. |
| `navigation/SidebarFrame.tsx` | Rail + side panel with header/beforeBody/body/footer slots. Closed means rail-only and renders no side content. |
| `navigation/SidebarParts.tsx` | `SidebarHeader`, `SidebarSection`, `SidebarItem`, `SidebarFooter`. |
| `navigation/NavigationStack.tsx` | Bounded, de-duplicating view stack + its hairline chrome. |
| `navigation/SurfaceSwitch.tsx` | Behaviour-preserving adapter over `components/WindowSwitch`. |
| `layout/SplitPane.tsx` | Typed pass-through over the resizable primitive (group / panel / handle). |
| `layout/WorkspaceLayout.tsx` | Renders a `LayoutPreset` as ordered regions; the consumer decides what each region is. |
| `layout/TabStrip.tsx` | Accessible controlled tab strip: roving tab stop, arrows, Home/End, Delete, middle-click. |
| `layout/WorkspaceTab.tsx` | One tab: `role="tab"`, dirty/badge markers, separate close affordance. |
| `layout/DockTabs.tsx` | `TabStrip` plus the dock's soft tab cap and overflow chip. |
| `layout/DockPanel.tsx` | Generic dock: tab row, body, empty state. |
| `layout/PanelContainer.tsx` | Flat panel with header/body/footer and optional scrolling. |
| `layout/PanelActions.tsx` | Header glyph actions (defaults to the IDE's `.haru-side-action`). |
| `layout/PanelLauncher.tsx` | Portalled overflow menu with dismissal and optional focus. |
| `status/StatusBar.tsx`, `status/StatusBarItem.tsx` | Shared footer shape and one tone-aware item. |
| `providers/KeyboardShortcutProvider.tsx` | Chord parsing/matching, a registration context and `useKeyboardShortcut`. |
| `persistence/layoutStorage.ts` | Versioned envelope over the resizable library's keys plus the ADE width codec. |
| `persistence/workspaceRestore.ts` | Whole-workspace snapshot: active/last view, per-region layouts, dock state; migrates the legacy blob and prunes removed panels. |
| `notifications/NotificationHost.tsx` | Surface-agnostic notification queue + host with auto-dismiss and actions. |
| `registry/inventory.ts` | Canonical name → file → status. See `MISSING.md`. |
| `adapters/` | Stable import points for implementations that still live in a surface (window controls, project switchers/pickers, command palette, surface host). Never re-exported from `index.ts`. |

## One layout infrastructure, two presets

The IDE and the ADE do not have separate layout systems. They have two
`LayoutPreset`s over the same persistence, registry and primitives:

- `IDE_LAYOUT` describes the IDE's tool / center / chat and editor / terminal
  regions.
- `ADE_LAYOUT` describes the ADE's conversation / activity dock region.

Both surfaces are **separate native windows**: `agent.html` hosts the ADE
(`SurfaceHost`) and `index.html` hosts the IDE (`AppShell`). The window switch
focuses or launches the other window through `lib/windowAgent`; nothing is
hidden, inert or unmounted, and each window keeps its own state because it is
its own webview. `SurfacePane` remains the reusable primitive for a pane inside
one document; it is not a cross-window mechanism.

## Layout persistence

`createLayoutStorage({ base, region, preset })` returns a
`useDefaultLayout`-compatible storage object. On disk the same physical key
(`react-resizable-panels:haru-main-layout`, …) now holds:

```json
{
  "$haruLayout": true,
  "version": 1,
  "preset": "haru-ide",
  "region": "haru-main-layout",
  "savedAt": 0,
  "layout": { "tool-panel": 22, "center": 55, "chat-panel": 23 }
}
```

The `layout` payload is exactly what react-resizable-panels wrote before, so a
legacy raw value is migrated in place and returned unchanged - existing users
keep their layout. Invalid JSON, a bad shape, unknown panel ids or a **future**
version fall back to defaults and emit a `LayoutDiagnostic` (a `console.warn`
by default, injectable in tests). A future-version envelope is never
overwritten.

`workspaceRestore.ts` versions the values around those regions (open view, last
view, dock tab) under `haru-workspace-snapshot` (`$haruWorkspace`, v2),
migrating the old unversioned `haru-workspace-last` blob and pruning regions or
panel ids the current preset no longer declares.

## Empty side pane rule

When no view is selected the tool panel is **rail-only**:

- `toolPanelBounds(null)` returns min = max = collapsed = 60px, so neither a
  drag nor a stale persisted layout can widen it.
- The same rule applies while a full view owns the centre (the rail stays, the
  side content does not).
- The resize handle is disabled in that state.
- Expanding restores the last real panel (persisted under
  `haru-tool-panel-last`), falling back to Files. Hidden views (Artifacts,
  Debug) and window-launching entries (Agents, Vanta) are not restorable.

## Tests

- `__tests__/sidebarFrame.test.tsx` - closed is rail-only; open renders every slot.
- `__tests__/activityBar.test.tsx` - pressed state, roving tab stop, arrows,
  tooltip portal, badge, disabled item.
- `__tests__/navigationStack.test.tsx` - de-duplication, depth cap, back chrome.
- `__tests__/tabStrip.test.tsx` - roving focus, activation semantics, close paths.
- `__tests__/statusBar.test.tsx` - groups, live region, tone and button modes.
- `__tests__/layoutStorage.test.ts` - per-region migration and validation.
- `__tests__/workspaceRestore.test.ts` - legacy migration, pruning, future version.
- `__tests__/emptyPane.test.tsx` - the rail-only rule.
- `__tests__/productionEntry.test.ts` - only the ADE is created at startup, the
  ADE entry never imports the IDE entry, and the window switch uses the
  launchers instead of an in-document flip.
- `__tests__/registry.test.ts` - inventory uniqueness, counts and file existence.

## What is still duplicated

See `MISSING.md` for the authoritative list. In short: rail contents, top-bar
styling, status content, dock content (the IDE chat dock is migrated; the ADE
activity dock and the IDE bottom dock are not), notifications, the editor tab
strip, and the five adapter implementations remain surface-specific.
