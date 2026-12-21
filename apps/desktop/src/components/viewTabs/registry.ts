// The view-tab registry: `view:<id>` -> the panel that renders in the workbench.
//
// Why this module exists. A "view" tab is a panel, not a file, and the
// workbench already has complete machinery for it: `openViewTab(id, name)`
// writes a `slidePanelTabs` entry of kind `view`, and the tab strip, pane
// layout, splits, drag-between-panes, `Ctrl+W` and `Ctrl+Tab` all treat that
// entry as an ordinary tab. What was missing was ONE place that answers "which
// component does `view:<id>` mean?". `AppShell` hard-coded the answer in two
// `if` statements (`view:agents`, `view:lsp-errors`) inside an absolute
// overlay, so every third panel had to become a third special case - and the
// overlay had to hard-code the tab strip's height to keep the tabs clickable.
//
// So the answer lives here, keyed by id, and `SlidePanelViewer` renders ANY
// `view:<id>` tab through one code path. Adding a panel is a `registerViewTab`
// call, not an edit to the shell.
//
// This module is deliberately dependency-free: no React, no store, no panel
// imports. That keeps a resolution test from having to mount an IDE, and it
// keeps a panel from growing an import cycle back through the viewer. The
// built-in panels are wired in `builtinViews.tsx`, which the viewer imports.
import type { ReactNode } from 'react';

/** Namespace every view tab lives in. A tab path that starts with it is a
 *  panel; anything else is a file on disk. */
export const VIEW_TAB_PREFIX = 'view:';

/** Where a view is mounted. A view is reachable in the side rail (promoted from
 *  a panel header) and in the workbench centre (a `view:` tab), and the same
 *  panel has to be legible in both. */
export type ViewPlacement = 'rail' | 'center';

/** What a registered panel is handed when the host renders it. */
export interface ViewTabContext {
  /** The tab's own path, `view:<id>` - what the pane and the store agree on. */
  path: string;
  /** The registry id: `view:` stripped (see `viewTabId`). */
  id: string;
  /** The tab's label as the store holds it. Falls back to the registry name. */
  name: string;
  /** Close this tab. `Ctrl+W`, the tab strip's × and a panel's own restore
   *  control all land here, so one action closes a view from any surface. */
  onClose: () => void;
  /** Measured content-box width of the host, in CSS px. 0 before the first
   *  ResizeObserver callback, which fires before the first paint. */
  width: number;
  /** Measured content-box height of the host, in CSS px. Same caveat. */
  height: number;
  /** Which host this instance is mounted in. */
  placement: ViewPlacement;
}

/** A panel's body. A function rather than a component so a panel can take the
 *  context (close action, measured size) without every wrapper re-declaring it. */
export type ViewTabRender = (ctx: ViewTabContext) => ReactNode;

/** One registered view tab. */
export interface ViewTabDefinition {
  /** Registry id, WITHOUT the `view:` prefix - the id `openViewTab` takes. */
  id: string;
  /** Human label. Used by the unknown-view fallback and by callers that have
   *  no better name for the tab. */
  name: string;
  /** Label for this view's error boundary. Defaults to `name`. */
  boundary?: string;
  render: ViewTabRender;
}

const registry = new Map<string, ViewTabDefinition>();

/**
 * The registry id for a tab path, or for a bare id.
 *
 * Every `view:` prefix is stripped, not just the first one: `openViewTab`
 * builds the path as `` `view:${id}` ``, so a caller that passes an already
 * prefixed id (`openViewTab('view:lsp-errors', ...)`) opens
 * `view:view:lsp-errors` - a real shape that occurs in this codebase. Stripping
 * every prefix means such a call resolves to the same panel as the correct one
 * instead of landing on the unknown-view fallback.
 */
export function viewTabId(pathOrId: string): string {
  let id = pathOrId.trim();
  while (id.startsWith(VIEW_TAB_PREFIX)) id = id.slice(VIEW_TAB_PREFIX.length);
  return id.trim();
}

/** The tab path for a registry id - the inverse of `viewTabId`. */
export function viewTabPath(id: string): string {
  return `${VIEW_TAB_PREFIX}${viewTabId(id)}`;
}

/** True when a tab path names a panel rather than a file. */
export function isViewTabPath(path: string): boolean {
  return path.startsWith(VIEW_TAB_PREFIX);
}

/**
 * Register a view tab, or replace the one already under this id. Last write
 * wins on purpose: the built-in registrations run at module load, and a test
 * (or a future plugin surface) can override an id without unregistering first.
 */
export function registerViewTab(definition: ViewTabDefinition): void {
  const id = viewTabId(definition.id);
  if (!id) return;
  registry.set(id, { ...definition, id });
}

/** Register a batch, in order. */
export function registerViewTabs(definitions: readonly ViewTabDefinition[]): void {
  for (const definition of definitions) registerViewTab(definition);
}

/** The definition for a tab path or a bare id, or undefined when nothing is
 *  registered under it. Callers render a fallback rather than a blank pane. */
export function getViewTab(pathOrId: string): ViewTabDefinition | undefined {
  return registry.get(viewTabId(pathOrId));
}

/** True when something is registered for this tab path / id. */
export function hasViewTab(pathOrId: string): boolean {
  return registry.has(viewTabId(pathOrId));
}

/** Every registered id, sorted - for a palette or a test that asserts coverage. */
export function viewTabIds(): string[] {
  return [...registry.keys()].sort();
}

/** Test-only escape hatch: empties the registry. Module state outlives a single
 *  `it`, so a suite that registers a throwaway view has to be able to undo it. */
export function _resetViewTabRegistry(): void {
  registry.clear();
}
