import { useEffect, useRef } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  ActivityIcon as Activity01Icon,
  ChartLineUpIcon as Analytics01Icon,
  ArrowRightIcon as ArrowRight01Icon,
  XIcon as Cancel01Icon,
  TreeStructureIcon as HierarchyIcon,
  ArrowsOutIcon as Maximize01Icon,
  ArrowsInIcon as Minimize01Icon,
  MagnifyingGlassIcon as Search01Icon,
} from '@phosphor-icons/react';
import { useVantaUniverseStore, type VantaMainView } from './vantaStore';
import { getActiveSurface } from '../../lib/surface';

export default function VantaTopBar() {
  const repositories = useVantaUniverseStore((s) => s.repositories);
  const snapshot = useVantaUniverseStore((s) => s.snapshot);
  const activeView = useVantaUniverseStore((s) => s.activeView);
  const scopeRepoId = useVantaUniverseStore((s) => s.scopeRepoId);
  const sidebarOpen = useVantaUniverseStore((s) => s.sidebarOpen);
  const fullscreen = useVantaUniverseStore((s) => s.fullscreen);
  const searchOpen = useVantaUniverseStore((s) => s.searchOpen);
  const searchQuery = useVantaUniverseStore((s) => s.searchQuery);
  const searchHits = useVantaUniverseStore((s) => s.searchHits);
  const searchLoading = useVantaUniverseStore((s) => s.searchLoading);
  const pathSource = useVantaUniverseStore((s) => s.pathSource);
  const pathTrace = useVantaUniverseStore((s) => s.pathTrace);
  const multiSelectedRepoIds = useVantaUniverseStore((s) => s.multiSelectedRepoIds);

  const setActiveView = useVantaUniverseStore((s) => s.setActiveView);
  const setScopeRepoId = useVantaUniverseStore((s) => s.setScopeRepoId);
  const setSidebarOpen = useVantaUniverseStore((s) => s.setSidebarOpen);
  const setFullscreen = useVantaUniverseStore((s) => s.setFullscreen);
  const setSearchOpen = useVantaUniverseStore((s) => s.setSearchOpen);
  const runSearch = useVantaUniverseStore((s) => s.runSearch);
  const selectTarget = useVantaUniverseStore((s) => s.selectTarget);
  const clearPathTrace = useVantaUniverseStore((s) => s.clearPathTrace);
  const tracePathTo = useVantaUniverseStore((s) => s.tracePathTo);

  const searchInputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      // The ADE stays mounted while the IDE is active: never answer a chord
      // for a surface the person cannot see.
      if (getActiveSurface() !== 'agent') return;
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        // Capture phase so this runs before the workspace's session-history
        // fallback; defaultPrevented tells that fallback the graph owns it.
        e.preventDefault();
        setSearchOpen(true);
        window.setTimeout(() => searchInputRef.current?.focus(), 20);
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [setSearchOpen]);

  const primaryTabs: Array<{ id: VantaMainView; label: string; icon: typeof HierarchyIcon }> = [
    { id: 'graph', label: 'Graph', icon: HierarchyIcon },
    { id: 'insights', label: 'Insights', icon: Analytics01Icon },
    { id: 'impact', label: 'Impact', icon: Activity01Icon },
  ];

  const activeClaims = snapshot?.agentActivity.claimedPaths ?? [];
  const activeAgentCount = snapshot?.agentActivity.activeAgents ?? 0;

  return (
    <header className="vanta-topbar">
      <div className="vanta-topbar-left">
        {!sidebarOpen && (
          <button
            type="button"
            className="vanta-topbar-restore"
            onClick={() => setSidebarOpen(true)}
            title="Show Vanta sidebar"
            aria-label="Show Vanta sidebar"
          >
            <PhosphorIcon icon={ArrowRight01Icon} size={13} />
          </button>
        )}

        <div className="vanta-mode-pills" role="tablist" aria-label="Vanta workspace mode">
          {primaryTabs.map((tab) => (
            <button
              key={tab.id}
              type="button"
              role="tab"
              aria-selected={activeView === tab.id}
              aria-label={tab.label}
              title={tab.label}
              className={`vanta-mode-pill ${activeView === tab.id ? 'is-active' : ''}`}
              onClick={() => setActiveView(tab.id)}
            >
              <PhosphorIcon icon={tab.icon} size={13} />
              <span>{tab.label}</span>
            </button>
          ))}
        </div>

        {(pathSource || pathTrace) && (
          <div className="vanta-status-banner">
            <span>
              {pathSource
                ? `Path from ${pathSource.label ?? pathSource.id}: select target…`
                : pathTrace?.summary}
            </span>
            <button
              type="button"
              onClick={clearPathTrace}
              aria-label="Clear dependency path trace"
            >
              <PhosphorIcon icon={Cancel01Icon} size={11} />
            </button>
          </div>
        )}

        {multiSelectedRepoIds.length > 1 && (
          <span className="vanta-multi-badge">
            {multiSelectedRepoIds.length} repos selected
          </span>
        )}
      </div>

      <div className="vanta-topbar-right">
        {(activeAgentCount > 0 || activeClaims.length > 0) && (
          <button
            type="button"
            className="vanta-agent-pill"
            onClick={() => {
              const first = activeClaims[0];
              if (first) {
                void selectTarget({
                  kind: 'file',
                  repoId: first.repoId,
                  repoPath: first.repoPath,
                  id: first.filePath,
                  uid: `${first.repoId}::file::${first.filePath}`,
                  label: first.filePath,
                });
              }
            }}
            title="Inspect files actively claimed or read by Aleph agents"
          >
            <span className="vanta-agent-dot" />
            <span>
              {activeAgentCount > 0 ? `${activeAgentCount} active` : `${activeClaims.length} claimed`}
            </span>
          </button>
        )}

        <div className="vanta-scope-wrap">
          <select
            className="vanta-scope-select"
            aria-label="Repository scope"
            value={scopeRepoId ?? ''}
            onChange={(e) => {
              const val = e.target.value || null;
              setScopeRepoId(val);
              window.dispatchEvent(
                new CustomEvent('vanta:camera-focus', {
                  detail: val ? { type: 'repo', repoId: val } : { type: 'fit' },
                }),
              );
            }}
          >
            <option value="">All repositories ({repositories.length})</option>
            {repositories.map((r) => (
              <option key={r.id} value={r.id}>
                {r.name} ({r.totalNodes.toLocaleString()})
              </option>
            ))}
          </select>
        </div>

        <div className="vanta-search-box">
          <PhosphorIcon icon={Search01Icon} size={13} className="vanta-search-icon" />
          <input
            ref={searchInputRef}
            type="search"
            className="vanta-search-input"
            placeholder="Search symbols, files, or dependencies..."
            aria-label="Search symbols, files, or dependencies"
            value={searchQuery}
            onFocus={() => setSearchOpen(true)}
            onChange={(e) => {
              setSearchOpen(true);
              void runSearch(e.target.value);
            }}
          />
          <kbd className="vanta-kbd">K</kbd>

          {searchOpen && searchQuery.trim().length > 0 && (
            <div className="vanta-search-dropdown" role="listbox" aria-label="Search results">
              {searchLoading ? (
                <div className="vanta-search-empty">Searching across {repositories.length} repositories…</div>
              ) : searchHits.length === 0 ? (
                <div className="vanta-search-empty">No matching symbols, files, or modules found.</div>
              ) : (
                searchHits.map((hit) => (
                  <div key={hit.uid} className="vanta-search-row">
                    <button
                      type="button"
                      className="vanta-search-hit-btn"
                      onClick={() => {
                        setSearchOpen(false);
                        setActiveView('graph');
                        const target = {
                          kind: hit.entityKind as 'repo' | 'module' | 'file' | 'symbol',
                          repoId: hit.repoId,
                          repoPath: hit.repoPath,
                          id: hit.rawId,
                          uid: hit.uid,
                          label: hit.label,
                        };
                        if (pathSource) {
                          void tracePathTo(target);
                          return;
                        }
                        void selectTarget(target);
                        if (hit.entityKind === 'repo') {
                          window.dispatchEvent(
                            new CustomEvent('vanta:camera-focus', {
                              detail: { type: 'repo', repoId: hit.repoId },
                            }),
                          );
                        } else if (hit.entityKind === 'module' && hit.moduleId) {
                          window.dispatchEvent(
                            new CustomEvent('vanta:camera-focus', {
                              detail: { type: 'module', repoId: hit.repoId, moduleId: hit.moduleId },
                            }),
                          );
                        } else {
                          window.dispatchEvent(
                            new CustomEvent('vanta:camera-focus', {
                              detail: { type: 'node', uid: hit.uid },
                            }),
                          );
                        }
                      }}
                    >
                      <span className="vanta-hit-kind">{hit.entityKind}</span>
                      <span className="vanta-hit-body">
                        <span className="vanta-hit-label">{hit.label}</span>
                        <span className="vanta-hit-sub">{hit.subtitle}</span>
                      </span>
                    </button>
                  </div>
                ))
              )}
            </div>
          )}
        </div>

        <button
          type="button"
          className="vanta-icon-btn"
          onClick={() => setFullscreen(!fullscreen)}
          title={fullscreen ? 'Exit fullscreen' : 'Fullscreen graph workspace'}
          aria-label={fullscreen ? 'Exit fullscreen' : 'Fullscreen graph workspace'}
        >
          <PhosphorIcon icon={fullscreen ? Minimize01Icon : Maximize01Icon} size={14} />
        </button>
      </div>
    </header>
  );
}
