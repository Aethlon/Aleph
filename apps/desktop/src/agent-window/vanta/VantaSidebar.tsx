import { useMemo, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  ActivityIcon as Activity01Icon,
  ChartLineUpIcon as Analytics01Icon,
  CaretDownIcon as ArrowDown01Icon,
  ArrowRightIcon as ArrowRight01Icon,
  CrosshairIcon,
  GitForkIcon,
  TreeStructureIcon as HierarchyIcon,
  StackIcon as Layers01Icon,
  SidebarSimpleIcon as PanelLeftCloseIcon,
  ArrowClockwiseIcon as RefreshIcon,
  MagnifyingGlassIcon as Search01Icon,
} from '@phosphor-icons/react';
import { formatModuleLabel } from './grouping';
import { useVantaUniverseStore, type VantaMainView } from './vantaStore';

export default function VantaSidebar() {
  const repositories = useVantaUniverseStore((s) => s.repositories);
  const activeView = useVantaUniverseStore((s) => s.activeView);
  const scopeRepoId = useVantaUniverseStore((s) => s.scopeRepoId);
  const visibleRepoIds = useVantaUniverseStore((s) => s.visibleRepoIds);
  const expandedRepoIds = useVantaUniverseStore((s) => s.expandedRepoIds);
  const selectedTarget = useVantaUniverseStore((s) => s.selectedTarget);
  const refreshing = useVantaUniverseStore((s) => s.refreshing);

  const setActiveView = useVantaUniverseStore((s) => s.setActiveView);
  const setScopeRepoId = useVantaUniverseStore((s) => s.setScopeRepoId);
  const toggleRepoVisibility = useVantaUniverseStore((s) => s.toggleRepoVisibility);
  const soloRepo = useVantaUniverseStore((s) => s.soloRepo);
  const setAllReposVisible = useVantaUniverseStore((s) => s.setAllReposVisible);
  const toggleRepoExpanded = useVantaUniverseStore((s) => s.toggleRepoExpanded);
  const selectTarget = useVantaUniverseStore((s) => s.selectTarget);
  const loadUniverse = useVantaUniverseStore((s) => s.loadUniverse);
  const loadRepoHighDensity = useVantaUniverseStore((s) => s.loadRepoHighDensity);
  const triggerIndexRepo = useVantaUniverseStore((s) => s.triggerIndexRepo);
  const setSidebarOpen = useVantaUniverseStore((s) => s.setSidebarOpen);

  const [repoFilter, setRepoFilter] = useState('');

  const filteredRepos = useMemo(() => {
    const q = repoFilter.trim().toLowerCase();
    if (!q) return repositories;
    return repositories.filter((r) => r.name.toLowerCase().includes(q));
  }, [repositories, repoFilter]);

  const hiddenCount = useMemo(
    () => repositories.filter((r) => visibleRepoIds[r.id] === false).length,
    [repositories, visibleRepoIds],
  );

  const navItems: Array<{
    id: VantaMainView;
    label: string;
    icon: typeof HierarchyIcon;
    badge?: string;
  }> = [
    {
      id: 'graph',
      label: 'Graph',
      icon: HierarchyIcon,
      badge: scopeRepoId ? undefined : hiddenCount > 0 ? `${repositories.length - hiddenCount}/${repositories.length}` : 'All repositories',
    },
    { id: 'insights', label: 'Insights', icon: Analytics01Icon },
    { id: 'impact', label: 'Impact', icon: Activity01Icon },
    { id: 'dependencies', label: 'Dependencies', icon: GitForkIcon },
    { id: 'architecture', label: 'Architecture', icon: Layers01Icon },
  ];

  const focusRepo = (repoId: string) => {
    window.dispatchEvent(
      new CustomEvent('vanta:camera-focus', { detail: { type: 'repo', repoId } }),
    );
  };

  const focusModule = (repoId: string, moduleId: string) => {
    window.dispatchEvent(
      new CustomEvent('vanta:camera-focus', { detail: { type: 'module', repoId, moduleId } }),
    );
  };

  return (
    <aside className="vanta-sidebar" aria-label="Vanta navigator">
      <div className="vanta-sidebar-head">
        <div className="vanta-brand-lockup">
          <div className="vanta-brand-title">Vanta</div>
          <div className="vanta-brand-sub">Code Intelligence Graph</div>
        </div>
        <button
          type="button"
          className="vanta-icon-btn"
          onClick={() => setSidebarOpen(false)}
          title="Collapse sidebar"
          aria-label="Collapse Vanta sidebar"
        >
          <PhosphorIcon icon={PanelLeftCloseIcon} size={14} />
        </button>
      </div>

      <nav className="vanta-nav-list" aria-label="Vanta views">
        {navItems.map((item) => (
          <button
            key={item.id}
            type="button"
            className={`vanta-nav-item ${activeView === item.id ? 'is-active' : ''}`}
            onClick={() => setActiveView(item.id)}
          >
            <span className="vanta-nav-left">
              <PhosphorIcon icon={item.icon} size={14} />
              <span>{item.label}</span>
            </span>
            {item.badge && <span className="vanta-nav-badge">{item.badge}</span>}
          </button>
        ))}
      </nav>

      <div className="vanta-sidebar-divider" />

      <div className="vanta-repos-header">
        <span className="vanta-repos-title">
          Repositories <span className="vanta-repos-count">{repositories.length}</span>
        </span>
        <div className="vanta-repos-actions">
          {hiddenCount > 0 && (
            <button
              type="button"
              className="vanta-mini-pill-btn"
              onClick={() => {
                setAllReposVisible(true);
                window.dispatchEvent(new CustomEvent('vanta:camera-focus', { detail: { type: 'fit' } }));
              }}
              title="Show all repositories"
            >
              Show all
            </button>
          )}
          <button
            type="button"
            className="vanta-icon-btn"
            disabled={refreshing}
            onClick={() => void loadUniverse({ refresh: true })}
            title="Rescan tracked repositories"
            aria-label="Rescan tracked repositories"
          >
            <PhosphorIcon icon={RefreshIcon} size={13} className={refreshing ? 'vanta-spin' : ''} />
          </button>
        </div>
      </div>

      {repositories.length > 6 && (
        <div className="vanta-sidebar-filter">
          <PhosphorIcon icon={Search01Icon} size={12} className="vanta-sidebar-filter-icon" />
          <input
            type="search"
            value={repoFilter}
            onChange={(e) => setRepoFilter(e.target.value)}
            placeholder="Filter repositories…"
            aria-label="Filter repositories"
          />
        </div>
      )}

      <div className="vanta-repo-list" role="list">
        {filteredRepos.map((repo) => {
          const isVisible = visibleRepoIds[repo.id] !== false;
          const isExpanded = Boolean(expandedRepoIds[repo.id]);
          const isSelected = selectedTarget?.repoId === repo.id;
          const topMods = repo.modules.slice(0, 12);

          return (
            <div key={repo.id} className="vanta-repo-group" role="listitem">
              <div className={`vanta-repo-row ${isSelected ? 'is-selected' : ''} ${!isVisible ? 'is-hidden-repo' : ''}`}>
                <button
                  type="button"
                  className="vanta-repo-expand"
                  onClick={() => toggleRepoExpanded(repo.id)}
                  aria-label={`${isExpanded ? 'Collapse' : 'Expand'} modules for ${repo.name}`}
                >
                  <PhosphorIcon
                    icon={isExpanded ? ArrowDown01Icon : ArrowRight01Icon}
                    size={12}
                  />
                </button>

                <button
                  type="button"
                  className="vanta-repo-main"
                  onClick={() => {
                    setActiveView('graph');
                    if (!isVisible) {
                      toggleRepoVisibility(repo.id);
                    }
                    void selectTarget({
                      kind: 'repo',
                      repoId: repo.id,
                      repoPath: repo.path,
                      id: repo.id,
                      uid: repo.id,
                      label: repo.name,
                    });
                    void loadRepoHighDensity(repo.path);
                    focusRepo(repo.id);
                  }}
                  onDoubleClick={() => {
                    setScopeRepoId(null);
                    soloRepo(repo.id);
                    void loadRepoHighDensity(repo.path);
                    focusRepo(repo.id);
                  }}
                >
                  <span
                    className={`vanta-repo-dot vanta-repo-color-${repo.colorIndex}`}
                    aria-hidden="true"
                  />
                  <span className="vanta-repo-copy">
                    <span className="vanta-repo-name">{repo.name}</span>
                    <span className="vanta-repo-meta">
                      {repo.indexingStatus === 'indexing'
                        ? 'Indexing symbols…'
                        : `${repo.totalNodes.toLocaleString()} nodes`}
                    </span>
                  </span>
                </button>

                <button
                  type="button"
                  className="vanta-repo-solo-btn"
                  title={`Solo & focus ${repo.name}`}
                  aria-label={`Solo and focus ${repo.name}`}
                  onClick={() => {
                    setActiveView('graph');
                    soloRepo(repo.id);
                    void loadRepoHighDensity(repo.path);
                    void selectTarget({
                      kind: 'repo',
                      repoId: repo.id,
                      repoPath: repo.path,
                      id: repo.id,
                      uid: repo.id,
                      label: repo.name,
                    });
                    focusRepo(repo.id);
                  }}
                >
                  <PhosphorIcon icon={CrosshairIcon} size={12} />
                </button>

                {repo.indexingStatus !== 'ready' && repo.indexingStatus !== 'indexing' && (
                  <button
                    type="button"
                    className="vanta-repo-index-pill"
                    onClick={() => void triggerIndexRepo(repo.path)}
                    title="Start Vanta indexing"
                  >
                    Index
                  </button>
                )}

                <label className="vanta-repo-check" title={`Toggle ${repo.name} visibility`}>
                  <input
                    type="checkbox"
                    checked={isVisible}
                    onChange={() => toggleRepoVisibility(repo.id)}
                    aria-label={`Show ${repo.name} on canvas`}
                  />
                </label>
              </div>

              {isExpanded && topMods.length > 0 && (
                <div className="vanta-module-tree">
                  {topMods.map((mod) => (
                    <button
                      key={mod.uid}
                      type="button"
                      className={`vanta-module-row ${selectedTarget?.uid === mod.uid ? 'is-selected' : ''}`}
                      onClick={() => {
                        setActiveView('graph');
                        if (!isVisible) toggleRepoVisibility(repo.id);
                        void loadRepoHighDensity(repo.path, mod.id);
                        void selectTarget({
                          kind: 'module',
                          repoId: repo.id,
                          repoPath: repo.path,
                          id: mod.id,
                          uid: mod.uid,
                          label: formatModuleLabel(mod.id, mod.label),
                        });
                        focusModule(repo.id, mod.id);
                      }}
                    >
                      <span
                        className={`vanta-mod-dot vanta-repo-color-${repo.colorIndex}`}
                        aria-hidden="true"
                      />
                      <span className="vanta-mod-label">
                        {formatModuleLabel(mod.id, mod.label)}
                      </span>
                      <span className="vanta-mod-count">
                        {mod.symbolCount.toLocaleString()}
                      </span>
                    </button>
                  ))}
                </div>
              )}
            </div>
          );
        })}
      </div>
    </aside>
  );
}
