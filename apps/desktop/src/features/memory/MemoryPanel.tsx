import { useEffect, useState, useRef, useCallback } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import { memoryApi } from '../../lib/api/memory';
import type { MemoryOverview as MemoryOverviewData } from '../../lib/api/memory';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import type { Icon as IconSvgElement } from '@phosphor-icons/react';
import './memory.css';
import {
  SquaresFourIcon as DashboardSquare01Icon,
  LightbulbIcon as Idea01Icon,
  CheckSquareIcon as Task01Icon,
  ChatCircleIcon as Message02Icon,
  MagnifyingGlassIcon as Search01Icon,
  BrainIcon as AiBrain01Icon,
  LinkIcon as Link01Icon,
  DatabaseIcon as Database01Icon,
  TreeStructureIcon as HierarchyIcon,
  TagIcon as Tag01Icon,
  WallIcon as FenceIcon,
  DiamondIcon as Diamond02Icon,
  GitBranchIcon,
  BookOpenIcon as BookOpen01Icon,
  CornersOutIcon as Maximize02Icon,
  CornersInIcon as Minimize02Icon,
} from '@phosphor-icons/react';
import { PatternMemoryView } from './PatternMemoryView';
import { ConstraintView } from './ConstraintView';
import { EpisodicMemoryView } from './EpisodicMemoryView';
import { DecisionGraphView } from './DecisionGraphView';
import { ReasoningTrace } from './ReasoningTrace';
import MemoryOverview from './MemoryOverview';
import KnowledgeView from './KnowledgeView';
import PlansView from './PlansView';
import SessionsView from './SessionsView';
import MemorySearch from './MemorySearch';
import GraphView from './GraphView';
import SharedMemoryTab from './SharedMemoryTab';
import IndexView from './IndexView';
import { Loader } from '../../packages/motion';
import { isIndexingStatus } from './memoryStatus';

export type MemorySubTab =
  | 'index'
  | 'overview'
  | 'graph'
  | 'knowledge'
  | 'plans'
  | 'patterns'
  | 'constraints'
  | 'episodes'
  | 'decisions'
  | 'trace'
  | 'sessions'
  | 'search'
  | 'shared';

interface TabItem {
  id: MemorySubTab;
  label: string;
  description: string;
  icon: IconSvgElement;
}

const TABS: Record<MemorySubTab, TabItem> = {
  index: { id: 'index', label: 'Index', description: 'Indexed files & symbols', icon: Database01Icon },
  overview: { id: 'overview', label: 'Overview', description: 'Metrics & health summary', icon: DashboardSquare01Icon },
  graph: { id: 'graph', label: 'Graph View', description: 'Knowledge graph explorer', icon: HierarchyIcon },
  knowledge: { id: 'knowledge', label: 'Knowledge', description: 'Stored facts & rules', icon: Idea01Icon },
  plans: { id: 'plans', label: 'Plans', description: 'Task plans & outcomes', icon: Task01Icon },
  patterns: { id: 'patterns', label: 'Patterns', description: 'Code conventions', icon: Tag01Icon },
  constraints: { id: 'constraints', label: 'Constraints', description: 'Enforcement rules', icon: FenceIcon },
  episodes: { id: 'episodes', label: 'Episodes', description: 'Execution history', icon: Message02Icon },
  decisions: { id: 'decisions', label: 'Decisions', description: 'Decision graph', icon: Diamond02Icon },
  trace: { id: 'trace', label: 'Reasoning Trace', description: '10-factor breakdown', icon: GitBranchIcon },
  sessions: { id: 'sessions', label: 'Sessions', description: 'Context & history', icon: BookOpen01Icon },
  search: { id: 'search', label: 'Search', description: 'Deep memory search', icon: Search01Icon },
  shared: { id: 'shared', label: 'Shared', description: 'Cross-project proposals', icon: Link01Icon },
};

const SECTIONS: { id: string; label: string; tabs: MemorySubTab[] }[] = [
  { id: 'data', label: 'Data', tabs: ['index', 'overview', 'search'] },
  { id: 'graph', label: 'Graph', tabs: ['graph'] },
  {
    id: 'agent',
    label: 'Agent memory',
    tabs: ['knowledge', 'plans', 'patterns', 'constraints', 'episodes', 'decisions', 'trace', 'sessions'],
  },
  { id: 'shared', label: 'Cross-project', tabs: ['shared'] },
];

const FLAT_TABS: MemorySubTab[] = SECTIONS.flatMap((s) => s.tabs);

/** The registry id this panel is registered under (`components/viewTabs/`), and
 *  the name the workbench tab is opened with. */
const VIEW_TAB_ID = 'memory';
const VIEW_TAB_NAME = 'Memory';

/**
 * The navigation rail's two widths. `--row-h` is the row height, so the
 * expanded rail is sized to fit the longest label ("Reasoning Trace") at that
 * row height plus one row's horizontal padding each side and the icon column;
 * the collapsed one is the icon plus the same padding. They are panel geometry
 * rather than list metrics, so they live here and not in `tokens.css`.
 */
const NAV_W = 220;
const NAV_W_COLLAPSED = 44;

export interface MemoryPanelProps {
  /**
   * Where this instance is mounted. It decides what the header's right-hand
   * control means: `rail` (the activity-rail side panel) maximizes the panel
   * into a workbench tab, `center` (the `view:memory` tab) restores it to the
   * rail. The control lives HERE, in the panel's own header, and not in the
   * titlebar or the activity rail - the guide is explicit that panel toggles
   * are the panel's business, and the same header already owns the indexing
   * chip.
   */
  placement?: 'rail' | 'center';
  /** What the restore control does in the `center` placement. The registry
   *  passes the tab's close action, which is what makes restoring a close: the
   *  workbench returns to whatever was on screen and the rail item is where the
   *  panel lives from then on. */
  onDemote?: () => void;
}

const COMPONENTS: Record<MemorySubTab, (nav: (tab: MemorySubTab) => void, dir: string) => React.ReactNode> = {
  index: () => <IndexView />,
  overview: (nav) => <MemoryOverview onNavigate={nav} />,
  graph: () => <GraphView />,
  knowledge: () => <KnowledgeView />,
  plans: () => <PlansView />,
  patterns: (_nav, dir) => <PatternMemoryView dir={dir} />,
  constraints: (_nav, dir) => <ConstraintView dir={dir} />,
  episodes: (_nav, dir) => <EpisodicMemoryView dir={dir} />,
  decisions: (_nav, dir) => <DecisionGraphView dir={dir} />,
  trace: (_nav, dir) => <ReasoningTrace dir={dir} />,
  sessions: () => <SessionsView />,
  search: () => <MemorySearch />,
  shared: () => <SharedMemoryTab />,
};

export default function MemoryPanel({ placement = 'rail', onDemote }: MemoryPanelProps = {}) {
  const cdir = useStore((s) => s.currentDir);
  const indexVersion = useHaruStore((s) => s.indexVersion);
  const indexingStatus = useHaruStore((s) => s.indexingStatus);
  const indexPhase = useHaruStore((s) => s.indexPhase);
  const indexError = useHaruStore((s) => s.indexError);
  const openViewTab = useStore((s) => s.openViewTab);
  const [activeTab, setActiveTab] = useState<MemorySubTab>('index');
  const [overview, setOverview] = useState<MemoryOverviewData | null>(null);
  const [overviewError, setOverviewError] = useState<string | null>(null);
  const notifiedError = useRef<string | null>(null);
  const [navExpanded, setNavExpanded] = useState(true);
  const panelRef = useRef<HTMLDivElement | null>(null);
  const navRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!cdir) return;
    let cancelled = false;
    memoryApi
      .getOverview(cdir)
      .then((res) => {
        if (cancelled) return;
        setOverview(res);
        setOverviewError(null);
        notifiedError.current = null;
      })
      .catch((e) => {
        if (cancelled) return;
        // The rail footer reads from this payload; without it the panel shows
        // "–" forever and the tab badges never appear.
        const detail = e instanceof Error ? e.message : String(e);
        setOverviewError(`Memory counts unavailable — ${detail}`);
        if (notifiedError.current !== detail) {
          notifiedError.current = detail;
          useStore.getState().addNotification(`Memory overview failed — ${detail}`, 'error');
        }
      });
    return () => {
      cancelled = true;
    };
  }, [cdir, indexVersion]);

  const retryOverview = useCallback(() => {
    if (!cdir) return;
    setOverviewError(null);
    memoryApi
      .getOverview(cdir)
      .then((res) => { setOverview(res); setOverviewError(null); notifiedError.current = null; })
      .catch((e) => {
        const detail = e instanceof Error ? e.message : String(e);
        setOverviewError(`Memory counts unavailable — ${detail}`);
        if (notifiedError.current !== detail) {
          notifiedError.current = detail;
          useStore.getState().addNotification(`Memory overview failed — ${detail}`, 'error');
        }
      });
  }, [cdir]);

  // Collapse to an icon-only rail when the sidebar is too narrow for
  // labels + content side by side.
  useEffect(() => {
    const el = panelRef.current;
    if (!el) return;
    const ro = new ResizeObserver((entries) => {
      const w = entries[0]?.contentRect.width ?? 420;
      setNavExpanded(w >= 400);
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // `prefers-reduced-motion` read as state rather than once: the sub-tab
  // transition is the panel's own framer-motion and CSS `transition: none` does
  // not reach it. One listener, and the tab change becomes a cross-fade instead
  // of a slide for anyone who asked for that (§5).
  const [prefersReduced, setPrefersReduced] = useState(false);
  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return;
    const query = window.matchMedia('(prefers-reduced-motion: reduce)');
    const sync = () => setPrefersReduced(query.matches);
    sync();
    query.addEventListener('change', sync);
    return () => query.removeEventListener('change', sync);
  }, []);

  const goTo = (tab: MemorySubTab) => {
    setActiveTab(tab);
    navRef.current?.focus({ preventScroll: true });
  };

  const handleNavKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      const idx = FLAT_TABS.indexOf(activeTab);
      const next = e.key === 'ArrowDown' ? (idx + 1) % FLAT_TABS.length : (idx - 1 + FLAT_TABS.length) % FLAT_TABS.length;
      setActiveTab(FLAT_TABS[next]);
    }
  };

  const getBadgeCount = (id: MemorySubTab): number | null => {
    if (!overview) return null;
    if (id === 'knowledge') return overview.knowledge_count;
    if (id === 'plans') return overview.plan_count;
    if (id === 'sessions') return overview.session_count;
    return null;
  };

  const isIndexing = isIndexingStatus(indexingStatus);

  return (
    // Width contract: the panel takes its cross size from its host and never
    // imposes one. It is rendered in a ~420px side rail AND across the whole
    // workbench stage (the `view:memory` tab), and `min-width: 0` on the root is
    // what stops a wide descendant - a long table row, a graph's fixed side rail
    // - from stretching the pane it sits in.
    //
    // The root and the body row are both `.haru-memory-body`, deliberately: the
    // root is the vertical stack (header over row) and the row is the horizontal
    // one (nav over content), and both carry the same `min-width: 0` /
    // `min-height: 0` pair that keeps a wide child from stretching its pane.
    <div
      ref={panelRef}
      className="haru-memory"
      style={{ display: 'flex', flexDirection: 'column', width: '100%', height: '100%', minWidth: 0, minHeight: 0, overflow: 'hidden' }}
    >
      {/* Status strip: the panel's own header, and the only place its
          promote / restore control lives. Its height is `--memory-bar-h`, the
          same token the graph toolbar reads, so switching to Graph View does
          not change how much of the panel is chrome. */}
      <div className="haru-memory-bar" style={{ zIndex: 20 }}>
        <span className="haru-memory-bar-title">
          <span className="haru-memory-bar-accent">
            <PhosphorIcon icon={AiBrain01Icon} size={15} strokeWidth={1.8} />
          </span>
          <span>Memory</span>
        </span>

        {isIndexing && (
          <>
            <span className="haru-memory-bar-spacer" />
            <span className="haru-memory-chip" title="Indexing in progress">
              <Loader variant="dots" size={3} gap={2} />
              <span>{indexPhase.toLowerCase() || 'indexing'}</span>
            </span>
          </>
        )}
        {indexingStatus === 'error' && (
          <>
            <span className="haru-memory-bar-spacer" />
            <span className="haru-memory-chip" data-tone="error" title={indexError ?? 'Indexing failed'}>
              <span className="haru-memory-chip-text">{indexError ?? 'indexing error'}</span>
            </span>
          </>
        )}

        {/* Promote / restore. One control, two meanings, decided by where the
            panel is mounted - see `MemoryPanelProps`. The bar's `spacer` element
            above only claims the free space when there is a chip or an error to
            show, so adding this control never moves them. */}
        {placement === 'center' ? (
          <button
            onClick={onDemote}
            disabled={!onDemote}
            className={`haru-memory-icon-btn${isIndexing || indexingStatus === 'error' ? '' : ' haru-memory-bar-spacer'}`}
            title="Move back to the side panel"
            aria-label="Move memory back to the side panel"
          >
            <PhosphorIcon icon={Minimize02Icon} size={13} strokeWidth={1.6} color="currentColor" />
          </button>
        ) : (
          <button
            onClick={() => openViewTab(VIEW_TAB_ID, VIEW_TAB_NAME)}
            className={`haru-memory-icon-btn${isIndexing || indexingStatus === 'error' ? '' : ' haru-memory-bar-spacer'}`}
            title="Open memory in the editor area"
            aria-label="Open memory in the editor area"
          >
            <PhosphorIcon icon={Maximize02Icon} size={13} strokeWidth={1.6} color="currentColor" />
          </button>
        )}
      </div>

      <div className="haru-memory-body haru-memory-split" style={{ flexDirection: 'row' }}>
        {/* -- Navigation rail ------------------------------------------- */}
        <div
          ref={navRef}
          tabIndex={0}
          onKeyDown={handleNavKeyDown}
          className="haru-memory-nav"
          data-expanded={navExpanded}
          style={{ width: navExpanded ? NAV_W : NAV_W_COLLAPSED }}
        >
          <div className="haru-memory-nav-scroll">
            <h2 className="haru-memory-page-title">Memory</h2>
            {SECTIONS.map((section) => (
              <div key={section.id} className="haru-memory-nav-group">
                {/* The group label is `.haru-section` - the shell's one uppercase
                    micro-label on `--section-h`. The CSS hides it when the rail
                    collapses to icons, because a label with nothing under it is
                    not a label. */}
                <div className="haru-section">
                  <span className="haru-section-title">{section.label}</span>
                </div>
                {section.tabs.map((id) => {
                  const tab = TABS[id];
                  const isActive = activeTab === id;
                  const badge = getBadgeCount(id);
                  return (
                    <button
                      key={id}
                      onClick={() => goTo(id)}
                      title={navExpanded ? `${tab.label} — ${tab.description}` : tab.label}
                      aria-current={isActive ? 'page' : undefined}
                      // `.haru-row` is the shared row: `--row-h`, `--row-gap`,
                      // `--row-pad-x`, the hover wash, the selection fill and the
                      // accent bar all come from it. The selection wash here is
                      // `--overlay-active` rather than a hand-mixed accent tint,
                      // which is what makes this row behave like a file-tree row
                      // instead of merely resembling one.
                      className={`haru-row haru-memory-nav-row${isActive ? ' selected' : ''}`}
                      style={{
                        justifyContent: navExpanded ? 'flex-start' : 'center',
                        fontWeight: isActive ? 600 : 400,
                      }}
                    >
                      <span className="haru-row-icon">
                        <PhosphorIcon icon={tab.icon} size={13} strokeWidth={1.8} />
                      </span>
                      {navExpanded && <span className="haru-row-label">{tab.label}</span>}
                      {navExpanded && badge !== null && badge > 0 && (
                        <span className="haru-badge">{badge}</span>
                      )}
                    </button>
                  );
                })}
              </div>
            ))}
          </div>

          {/* Nav footer: quick index stats */}
          <div className="haru-memory-nav-foot">
            {overviewError && navExpanded ? (
              <div className="haru-memory-section">
                <span
                  className="haru-memory-card-meta"
                  title={overviewError}
                  style={{ color: 'var(--error)' }}
                >
                  counts unavailable
                </span>
                <button onClick={retryOverview} className="haru-memory-tool-btn" style={{ width: '100%' }}>
                  Retry
                </button>
              </div>
            ) : navExpanded ? (
              <>
                <div className="haru-memory-stat">
                  <span>files</span>
                  <span className="haru-memory-stat-value">{overview?.file_count?.toLocaleString() ?? '–'}</span>
                </div>
                <div className="haru-memory-stat">
                  <span>symbols</span>
                  <span className="haru-memory-stat-value">{overview?.symbol_count?.toLocaleString() ?? '–'}</span>
                </div>
              </>
            ) : (
              <span className="haru-memory-bar-accent" style={{ justifyContent: 'center', color: 'var(--text-faint)' }}>
                <PhosphorIcon icon={Database01Icon} size={12} strokeWidth={1.6} />
              </span>
            )}
          </div>
        </div>

        {/* -- View content ---------------------------------------------- */}
        {/* The container every memory sub-view renders into. It is measured,
            not assumed: the ResizeObserver above collapses the nav rail to
            icons under 400px, `min-width: 0` lets a long row scroll instead of
            stretching the pane, and `max-width: 100%` keeps a child that sizes
            itself from inside the box.

            -- SEAM for the graph owner (features/memory/GraphView.tsx) ------
            The graph is the one sub-view that paints its own surface, and this
            container cannot re-fit it for them. When this panel is promoted to
            the workbench centre it goes from ~420px to the full stage width,
            and a pane split or a sidebar drag changes it again - none of which
            fires `window.resize`, which is the only event a window listener
            would see. The seam that is left is the size itself: GraphView
            measures its own canvas element (a `ResizeObserver` on the host div,
            which is the correct ancestor-free way to do this) and lays itself
            out from what it measured - two panes side by side when there is
            room, a drawer and a bottom sheet when there is not, and a
            panel-filling canvas on demand. Nothing here needs to change, and
            nothing here should try to size the graph for it. This file is only
            the container. */}
        {/* The gutter and the block gap come from `.haru-memory-body`
            (`--panel-pad` / `--memory-card-gap`), so every sub-view opens the
            same distance from the panel edge. The graph is the one sub-view that
            paints its own surface, and `data-bleed` gives it the full box. */}
        <div className="haru-memory-body" data-bleed={activeTab === 'graph' || undefined}>
          <AnimatePresence mode="wait">
            <motion.div
              key={activeTab}
              initial={prefersReduced ? { opacity: 0 } : { opacity: 0, y: 6 }}
              animate={{ opacity: 1, y: 0 }}
              exit={prefersReduced ? { opacity: 0 } : { opacity: 0, y: -6 }}
              // §5: content transitions are <= 240ms on [0.16, 1, 0.3, 1], which
              // is `--ease-out`. `mode="wait"` plus the y-offset is what made a
              // sub-tab change read as a jump before; the offset is what makes it
              // read as a step.
              transition={{ duration: prefersReduced ? 0.1 : 0.18, ease: [0.16, 1, 0.3, 1] }}
              style={{ flex: 1, minHeight: 0, minWidth: 0, display: 'flex', flexDirection: 'column' }}
            >
              {COMPONENTS[activeTab](setActiveTab, cdir)}
            </motion.div>
          </AnimatePresence>
        </div>
      </div>
    </div>
  );
}
