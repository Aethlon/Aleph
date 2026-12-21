import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  ActivityIcon as Activity01Icon,
  ChartLineUpIcon as Analytics01Icon,
  GitForkIcon,
  TreeStructureIcon as HierarchyIcon,
  StackIcon as Layers01Icon,
} from '@phosphor-icons/react';
import { openProjectInMainWindow } from '../../lib/windowAgent';
import { formatModuleLabel } from './grouping';
import { useVantaUniverseStore } from './vantaStore';

export default function VantaSecondaryViews() {
  const activeView = useVantaUniverseStore((s) => s.activeView);
  const repositories = useVantaUniverseStore((s) => s.repositories);
  const snapshot = useVantaUniverseStore((s) => s.snapshot);
  const impactResult = useVantaUniverseStore((s) => s.impactResult);
  const selectTarget = useVantaUniverseStore((s) => s.selectTarget);
  const setActiveView = useVantaUniverseStore((s) => s.setActiveView);
  const runImpactAnalysis = useVantaUniverseStore((s) => s.runImpactAnalysis);

  const crossDeps = snapshot?.crossRepoDependencies ?? [];

  if (activeView === 'insights') {
    return (
      <div className="vanta-secondary-view">
        <div className="vanta-sec-header">
          <PhosphorIcon icon={Analytics01Icon} size={16} />
          <div>
            <h2>Ecosystem Insights</h2>
            <p>Coupling, cycle detection, change hotspots, and structural cohesion across {repositories.length} tracked repositories.</p>
          </div>
        </div>
        <div className="vanta-sec-grid">
          {repositories.map((repo) => (
            <div key={repo.id} className="vanta-sec-card">
              <div className="vanta-sec-card-head">
                <span className={`vanta-repo-dot vanta-repo-color-${repo.colorIndex}`} />
                <strong>{repo.name}</strong>
                <span className="vanta-sec-pill">{repo.totalNodes.toLocaleString()} nodes</span>
              </div>
              <div className="vanta-sec-substats">
                <span>{repo.moduleCount} modules</span>
                <span>{repo.cycleCount} cycle(s)</span>
                <span>{repo.recentActivityCount} recent commits</span>
              </div>
              <ul className="vanta-sec-list">
                {repo.insights.length === 0 ? (
                  <li className="vanta-empty-note">Waiting for full index pass.</li>
                ) : (
                  repo.insights.map((ins, i) => (
                    <li key={i}>
                      <div className="vanta-sec-item-title">{ins.title}</div>
                      <div className="vanta-sec-item-sub">{ins.detail}</div>
                    </li>
                  ))
                )}
              </ul>
              <button
                type="button"
                className="vanta-sec-action"
                onClick={() => {
                  setActiveView('graph');
                  void selectTarget({
                    kind: 'repo',
                    repoId: repo.id,
                    repoPath: repo.path,
                    id: repo.id,
                    uid: repo.id,
                    label: repo.name,
                  });
                  window.dispatchEvent(
                    new CustomEvent('vanta:camera-focus', { detail: { type: 'repo', repoId: repo.id } }),
                  );
                }}
              >
                Inspect in graph
              </button>
            </div>
          ))}
        </div>
      </div>
    );
  }

  if (activeView === 'dependencies') {
    return (
      <div className="vanta-secondary-view">
        <div className="vanta-sec-header">
          <PhosphorIcon icon={GitForkIcon} size={16} />
          <div>
            <h2>Cross-Repository Dependencies</h2>
            <p>Verified package, Cargo path, workspace, submodule, and worktree relationships.</p>
          </div>
        </div>
        {crossDeps.length === 0 ? (
          <div className="vanta-sec-empty">
            No cross-repository dependencies detected across tracked manifests or submodules.
          </div>
        ) : (
          <div className="vanta-sec-table">
            {crossDeps.map((dep) => (
              <div key={dep.id} className="vanta-dep-card">
                <div className="vanta-dep-flow">
                  <strong>{dep.sourceRepoName}</strong> → <strong>{dep.targetRepoName}</strong>
                </div>
                <span className="vanta-sec-pill">{dep.kind}</span>
                <span className="vanta-dep-ev">{dep.evidence}</span>
              </div>
            ))}
          </div>
        )}
      </div>
    );
  }

  if (activeView === 'impact') {
    return (
      <div className="vanta-secondary-view">
        <div className="vanta-sec-header">
          <PhosphorIcon icon={Activity01Icon} size={16} />
          <div>
            <h2>Impact &amp; Blast Radius</h2>
            <p>Select any symbol or pick a top hotspot below to compute direct and transitive propagation.</p>
          </div>
        </div>
        {impactResult ? (
          <div className="vanta-impact-panel">
            <div className="vanta-stat-trio">
              <div className="vanta-stat-cell">
                <div className="vanta-stat-val">{impactResult.directCount}</div>
                <div className="vanta-stat-lbl">Direct files</div>
              </div>
              <div className="vanta-stat-cell">
                <div className="vanta-stat-val">{impactResult.transitiveCount}</div>
                <div className="vanta-stat-lbl">Transitive</div>
              </div>
              <div className="vanta-stat-cell">
                <div className="vanta-stat-val">{impactResult.affectedRepos.length}</div>
                <div className="vanta-stat-lbl">Downstream repos</div>
              </div>
            </div>
            <div className="vanta-sec-table">
              {impactResult.files.map((f) => {
                const repo = repositories.find((r) => r.id === impactResult.repoId);
                return (
                  <div key={f.path} className="vanta-dep-card">
                    <span className="vanta-sec-pill">{f.reach}</span>
                    <div className="vanta-dep-flow">{f.path}</div>
                    <span className="vanta-dep-ev">{f.topSymbols.join(', ')}</span>
                    {repo && (
                      <button
                        type="button"
                        className="vanta-mini-action"
                        onClick={() => void openProjectInMainWindow({ dir: repo.path, path: f.path })}
                      >
                        Open
                      </button>
                    )}
                  </div>
                );
              })}
            </div>
          </div>
        ) : (
          <div className="vanta-sec-grid">
            {repositories.slice(0, 6).map((repo) => (
              <div key={repo.id} className="vanta-sec-card">
                <div className="vanta-sec-card-head">
                  <span className={`vanta-repo-dot vanta-repo-color-${repo.colorIndex}`} />
                  <strong>{repo.name}</strong>
                </div>
                <ul className="vanta-sec-list">
                  {repo.topFiles.slice(0, 5).map((f) => (
                    <li key={f.path}>
                      <button
                        type="button"
                        className="vanta-link-row"
                        onClick={() =>
                          void runImpactAnalysis({
                            kind: 'file',
                            repoId: repo.id,
                            repoPath: repo.path,
                            id: f.path,
                            uid: `${repo.id}::file::${f.path}`,
                            label: f.path,
                          })
                        }
                      >
                        <span>{f.path}</span>
                        <span>{f.symbolCount} syms</span>
                      </button>
                    </li>
                  ))}
                </ul>
              </div>
            ))}
          </div>
        )}
      </div>
    );
  }

  // Architecture community map
  return (
    <div className="vanta-secondary-view">
      <div className="vanta-sec-header">
        <PhosphorIcon icon={Layers01Icon} size={16} />
        <div>
          <h2>Architectural Community Map</h2>
          <p>Detected Louvain modules grouped by repository complexity and cohesion.</p>
        </div>
      </div>
      <div className="vanta-sec-grid">
        {repositories.map((repo) => (
          <div key={repo.id} className="vanta-sec-card">
            <div className="vanta-sec-card-head">
              <span className={`vanta-repo-dot vanta-repo-color-${repo.colorIndex}`} />
              <strong>{repo.name}</strong>
              <span className="vanta-sec-pill">{repo.moduleCount} modules</span>
            </div>
            <div className="vanta-arch-chips">
              {repo.modules.slice(0, 10).map((m) => (
                <button
                  key={m.uid}
                  type="button"
                  className="vanta-arch-chip"
                  onClick={() => {
                    setActiveView('graph');
                    void selectTarget({
                      kind: 'module',
                      repoId: repo.id,
                      repoPath: repo.path,
                      id: m.id,
                      uid: m.uid,
                      label: m.label,
                    });
                    window.dispatchEvent(
                      new CustomEvent('vanta:camera-focus', {
                        detail: { type: 'module', repoId: repo.id, moduleId: m.id },
                      }),
                    );
                  }}
                >
                  <span>{formatModuleLabel(m.id, m.label)}</span>
                  <span className="vanta-arch-num">{m.symbolCount}</span>
                </button>
              ))}
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}

void HierarchyIcon;
