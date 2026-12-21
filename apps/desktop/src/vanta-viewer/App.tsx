import { useCallback, useEffect, useState } from 'react';
import { PhosphorIcon } from '../components/PhosphorIcon';
import {
  FolderIcon as Folder01Icon,
  CubeIcon,
  DatabaseIcon as Database01Icon,
  LinkIcon as Link01Icon,
  WarningCircleIcon as Alert02Icon,
  CheckSquareIcon as Task01Icon,
  BookOpenIcon as BookOpen01Icon,
} from '@phosphor-icons/react';
import { viewerProjects } from '../lib/api/vantaViewer';
import {
  listenVantaViewer,
  markVantaViewerReady,
  VANTA_VIEWER_EVENTS,
} from '../lib/windowVantaViewer';
import OverviewTab from './OverviewTab';
import MerkleTab from './MerkleTab';
import GraphTab from './GraphTab';
import DependenciesTab from './DependenciesTab';
import ImpactTab from './ImpactTab';
import WorldTab from './WorldTab';
import KnowledgeTab from './KnowledgeTab';

type TabId = 'index' | 'merkle' | 'graph' | 'impact' | 'deps' | 'world' | 'knowledge';

const TABS: { id: TabId; label: string; hint: string; icon: typeof CubeIcon }[] = [
  { id: 'index', label: 'Index', hint: 'Files, declarations and their five fingerprint levels', icon: Folder01Icon },
  { id: 'merkle', label: 'Merkle', hint: 'The directory tree and the hash that decides if it is stale', icon: Database01Icon },
  { id: 'graph', label: 'Graph', hint: 'The dependency graph, its adjacency matrix and the load-bearing symbols', icon: CubeIcon },
  { id: 'impact', label: 'Impact', hint: 'If I change this, what else has to change with it?', icon: Alert02Icon },
  { id: 'deps', label: 'Dependencies', hint: "One symbol's neighbourhood, with confidence and evidence", icon: Link01Icon },
  { id: 'world', label: 'World', hint: 'The tasks agents are working on and what is still queued', icon: Task01Icon },
  { id: 'knowledge', label: 'Knowledge', hint: 'Code-aware memories and commit-able notes', icon: BookOpen01Icon },
];

/**
 * The project the main window asked for, if any.
 *
 * Passed as a query parameter so a freshly created window shows the right
 * project on its first paint, before the registry poll lands. Read once: a later
 * change arrives over the project event, and re-reading would fight it.
 */
function requestedProject(): string | null {
  try {
    const dir = new URLSearchParams(window.location.search).get('dir');
    return dir && dir.length > 0 ? dir : null;
  } catch {
    return null;
  }
}

/**
 * Shell for the standalone VANTA inspector.
 *
 * Owns two pieces of state and nothing else: which project is active and which
 * tab is showing. The project arrives from the `?dir=` query parameter, from the
 * registry on mount, or from the main window over the project event.
 */
export default function App() {
  const [projects, setProjects] = useState<string[]>([]);
  const [dir, setDir] = useState<string | null>(requestedProject);
  const [tab, setTab] = useState<TabId>('index');
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const open = await viewerProjects();
      setProjects(open);
      // Keep the current project if it is still open; the list can shrink under a
      // window that has been focused while a project closed.
      setDir((current) => (current && open.includes(current) ? current : (open[0] ?? null)));
    } catch (e) {
      // A registry read that fails leaves the window showing nothing at all if it
      // is swallowed, which is indistinguishable from having no project.
      setError(e instanceof Error ? e.message : String(e));
      setProjects([]);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  // The main window hands over a project when the inspector is opened or focused.
  // Readiness is announced from this same effect so a send that arrives before
  // the listener exists is queued by the sender rather than dropped.
  useEffect(() => {
    let dispose: (() => void) | null = null;
    let cancelled = false;
    void listenVantaViewer<string>(VANTA_VIEWER_EVENTS.project, (event) => {
      if (event.payload) setDir(event.payload);
    })
      .then((fn) => {
        if (cancelled) fn();
        else dispose = fn;
      })
      .catch(() => undefined);
    markVantaViewerReady();
    return () => {
      cancelled = true;
      dispose?.();
    };
  }, []);

  return (
    <div className="flex h-full w-full overflow-hidden bg-[var(--bg-base)] text-[var(--text-main)]">
      <nav className="flex w-[216px] shrink-0 flex-col border-r border-[var(--border-subtle)] bg-[var(--bg-surface)]">
        <header className="border-b border-[var(--border-subtle)] px-4 py-4">
          <h1 className="text-[13px] font-semibold tracking-[-0.01em]">VANTA</h1>
          <p className="mt-0.5 text-[11px] leading-[1.4] text-[var(--text-tertiary)]">
            Codebase index inspector
          </p>
        </header>

        <div className="border-b border-[var(--border-subtle)] px-3 py-3">
          <label className="flex items-center gap-1.5 text-[10px] font-medium uppercase tracking-[0.06em] text-[var(--text-faint)]">
            <PhosphorIcon icon={Folder01Icon} size={11} strokeWidth={1.8} color="currentColor" />
            Project
          </label>
          {loading ? (
            <p className="mt-2 text-[11px] text-[var(--text-tertiary)]">Loading…</p>
          ) : error ? (
            <p className="mt-2 text-[11px] leading-[1.5] text-[var(--error)]">{error}</p>
          ) : projects.length === 0 ? (
            <p className="mt-2 text-[11px] leading-[1.5] text-[var(--text-tertiary)]">
              No project is open. Open one in Aleph first — VANTA is per project.
            </p>
          ) : (
            <select
              value={dir ?? ''}
              onChange={(event) => setDir(event.target.value || null)}
              className="mt-1.5 w-full rounded-[var(--radius-input)] border border-[var(--border-subtle)] bg-[var(--bg-card)] px-2 py-1.5 text-[11px] text-[var(--text-main)] outline-none focus:border-[var(--accent)]"
            >
              {projects.map((project) => (
                <option key={project} value={project}>
                  {project.split(/[\\/]/).pop() ?? project}
                </option>
              ))}
            </select>
          )}
          <button
            type="button"
            onClick={() => void refresh()}
            className="mt-2 rounded-[var(--radius-button)] px-2 py-1 text-[11px] text-[var(--text-tertiary)] transition-colors duration-[var(--fast)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-main)]"
          >
            Refresh
          </button>
        </div>

        <div className="flex flex-col gap-0.5 p-2">
          {TABS.map((entry) => (
            <button
              key={entry.id}
              type="button"
              onClick={() => setTab(entry.id)}
              title={entry.hint}
              className={
                tab === entry.id
                  ? 'flex items-center gap-2 rounded-[var(--radius-button)] bg-[var(--accent-soft)] px-2.5 py-2 text-left text-[12px] font-medium text-[var(--accent-fg)]'
                  : 'flex items-center gap-2 rounded-[var(--radius-button)] px-2.5 py-2 text-left text-[12px] text-[var(--text-tertiary)] transition-colors duration-[var(--fast)] hover:bg-[var(--bg-hover)] hover:text-[var(--text-main)]'
              }
            >
              <PhosphorIcon icon={entry.icon} size={13} strokeWidth={1.8} color="currentColor" />
              {entry.label}
            </button>
          ))}
        </div>

        {dir && (
          <footer className="mt-auto border-t border-[var(--border-subtle)] px-3 py-3">
            <p className="truncate text-[10px] leading-[1.5] text-[var(--text-faint)]" title={dir}>
              {dir}
            </p>
          </footer>
        )}
      </nav>

      <main className="flex min-w-0 flex-1 flex-col">
        <header className="flex h-11 shrink-0 items-center gap-2 border-b border-[var(--border-subtle)] px-4">
          <span className="text-[12px] font-medium">{TABS.find((t) => t.id === tab)?.label}</span>
          <span className="text-[11px] text-[var(--text-tertiary)]">
            {TABS.find((t) => t.id === tab)?.hint}
          </span>
          <span className="ml-auto flex items-center gap-1.5 text-[10px] text-[var(--text-faint)]">
            <PhosphorIcon icon={Database01Icon} size={11} strokeWidth={1.8} color="currentColor" />
            {dir ? 'connected' : 'no project'}
          </span>
        </header>

        <div className="min-h-0 flex-1">
          {dir === null ? (
            <Empty />
          ) : tab === 'index' ? (
            <OverviewTab dir={dir} />
          ) : tab === 'merkle' ? (
            <MerkleTab dir={dir} />
          ) : tab === 'graph' ? (
            <GraphTab dir={dir} />
          ) : tab === 'impact' ? (
            <ImpactTab dir={dir} />
          ) : tab === 'deps' ? (
            <DependenciesTab dir={dir} />
          ) : tab === 'world' ? (
            <WorldTab dir={dir} />
          ) : (
            <KnowledgeTab dir={dir} />
          )}
        </div>
      </main>
    </div>
  );
}

function Empty() {
  return (
    <div className="flex h-full items-center justify-center px-8">
      <div className="max-w-[280px] text-center">
        <PhosphorIcon icon={CubeIcon} size={22} strokeWidth={1.8} color="currentColor" className="mx-auto text-[var(--text-faint)]" />
        <p className="mt-3 text-[12px] font-medium">No project selected</p>
        <p className="mt-1.5 text-[11px] leading-[1.6] text-[var(--text-tertiary)]">
          Open a project in Aleph and this window will follow it. Projects indexed here never leave the window they were opened in.
        </p>
      </div>
    </div>
  );
}
