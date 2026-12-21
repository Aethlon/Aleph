// The built-in view tabs: the three panels the shell can put in the workbench
// centre as a `view:<id>` tab.
//
// They used to be two `if` statements in `AppShell` (`view:agents`,
// `view:lsp-errors`) rendered as an absolute overlay over the editor stage.
// They are entries in the registry now, so the shell has no knowledge of any of
// them and the third one (memory) needed no special casing at all. Ids are the
// ones `openViewTab` already takes, and they are NOT prefixed here - see
// `viewTabId`.
//
// This module is the only place that imports the panels, which is what keeps
// `registry.ts` free of React and of the whole memory view tree.
import { lazy, Suspense } from 'react';
import AgentPanel from '../agents/AgentPanel';
import LspErrorPanel from '../lsp/LspErrorPanel';
import MemoryPanel from '../../features/memory/MemoryPanel';
import HierarchyPanel from '../lsp/HierarchyPanel';
import TodoPanel from '../../features/todos/TodoPanel';
import MonitoringPanel from '../../features/monitoring/MonitoringPanel';
import DockerPanel from '../../features/docker/DockerPanel';
import TestExplorer from '../../features/testing/TestExplorer';
import BookmarksPanel from '../../features/bookmarks/BookmarksPanel';
import DevOpsPanel from '../../features/devops/DevOpsPanel';
import { registerViewTabs, type ViewTabDefinition } from './registry';

// The database panel owns a Monaco editor, and Monaco touches browser APIs that
// jsdom does not implement. Lazy-load it so importing the view registry (tests,
// command palette boot) stays cheap and DOM-safe.
const DatabasePanel = lazy(() => import('../../features/database/DatabasePanel'));

/** Ids, as `openViewTab` takes them. */
export const AGENTS_VIEW = 'agents';
export const LSP_ERRORS_VIEW = 'lsp-errors';
export const MEMORY_VIEW = 'memory';
export const HIERARCHY_VIEW = 'hierarchy';
export const TODOS_VIEW = 'todos';
export const MONITORING_VIEW = 'monitoring';
export const DOCKER_VIEW = 'docker';
export const TESTING_VIEW = 'testing';
export const BOOKMARKS_VIEW = 'bookmarks';
export const DATABASE_VIEW = 'database';
export const DEVOPS_VIEW = 'devops';

export const BUILT_IN_VIEW_TABS: readonly ViewTabDefinition[] = [
  {
    id: AGENTS_VIEW,
    name: 'Crew',
    boundary: 'Crew',
    // `onClose` is the tab's own close action, which is what the console's
    // header button and Ctrl+W both mean.
    render: (ctx) => <AgentPanel onClose={ctx.onClose} />,
  },
  {
    id: LSP_ERRORS_VIEW,
    name: 'Language servers',
    boundary: 'Language servers',
    render: () => <LspErrorPanel />,
  },
  {
    // The WHOLE memory panel, not one of its sub-views: Index, Knowledge,
    // Sessions and the graph are all long tables or wide canvases that only
    // earn their keep with the full stage width. In the centre the panel's own
    // header swaps its maximize control for a restore one, and restoring is the
    // tab's close - the rail item is where the panel lives from then on.
    id: MEMORY_VIEW,
    name: 'Memory',
    boundary: 'Memory',
    render: (ctx) => <MemoryPanel placement="center" onDemote={ctx.onClose} />,
  },
  {
    // Call + type hierarchy. A centre tab and not a sidebar panel beside the
    // outline because every row is a position in ANOTHER file, so the main verb
    // on a row is to navigate away: a panel whose rows are links wants the whole
    // stage. The panel reads the active text tab itself, so it needs no props
    // from here - and no branch in `AppShell`.
    id: HIERARCHY_VIEW,
    name: 'Hierarchy',
    boundary: 'Hierarchy',
    render: () => <HierarchyPanel />,
  },
  {
    // Project-wide TODO/FIXME/HACK/XXX scan. A centre tab because the list is
    // grouped by file and every row navigates to another position.
    id: TODOS_VIEW,
    name: 'TODO / FIXME',
    boundary: 'TODO / FIXME',
    render: () => <TodoPanel />,
  },
  {
    // Live `sys-metrics` + session summary. Previously the backend emitted the
    // stream and the frontend had no consumer at all.
    id: MONITORING_VIEW,
    name: 'Resource monitor',
    boundary: 'Resource monitor',
    render: () => <MonitoringPanel />,
  },
  {
    // The Rust Docker commands and the frontend API already existed; this is
    // the missing explorer surface.
    id: DOCKER_VIEW,
    name: 'Docker',
    boundary: 'Docker',
    render: () => <DockerPanel />,
  },
  {
    // Test runner + result list over the project's own tooling.
    id: TESTING_VIEW,
    name: 'Tests',
    boundary: 'Tests',
    render: () => <TestExplorer />,
  },
  {
    // The same store the editor gutter reads; this is the list/navigation half.
    id: BOOKMARKS_VIEW,
    name: 'Bookmarks',
    boundary: 'Bookmarks',
    render: () => <BookmarksPanel />,
  },
  {
    // SQLite explorer + SQL editor + results. File access lives in Rust.
    id: DATABASE_VIEW,
    name: 'Database',
    boundary: 'Database',
    render: () => (
      <Suspense fallback={<div style={{ padding: 20, color: 'var(--text-dim)', fontSize: 'var(--font-xs)' }}>Loading database…</div>}>
        <DatabasePanel />
      </Suspense>
    ),
  },
  {
    // GitHub Actions + SSH + tunnels + environment profiles.
    id: DEVOPS_VIEW,
    name: 'DevOps',
    boundary: 'DevOps',
    render: () => <DevOpsPanel />,
  },
];

/**
 * Wire the built-ins in. The shell calls this at module load, so a `view:` tab
 * restored from hot exit resolves to its panel on the render that first shows
 * it; the call at the bottom of this file makes the module self-sufficient for
 * anything that imports it directly. Idempotent - a registry write replaces.
 */
export function registerBuiltInViewTabs(): void {
  registerViewTabs(BUILT_IN_VIEW_TABS);
}

registerBuiltInViewTabs();
