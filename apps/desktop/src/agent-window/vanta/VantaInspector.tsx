import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  ActivityIcon as Activity01Icon,
  XIcon as Cancel01Icon,
  CodeIcon,
  ChatCircleDotsIcon as CommentAdd01Icon,
  GitDiffIcon as GitCompareIcon,
  GitForkIcon,
  TreeStructureIcon as HierarchyIcon,
} from '@phosphor-icons/react';
import { COMPOSER_SEED_EVENT, openProjectInMainWindow } from '../../lib/windowAgent';
import { useAgentWindowStore } from '../agentStore';
import { formatModuleLabel } from './grouping';
import { useVantaUniverseStore, type VantaInspectorTab } from './vantaStore';

export function buildHaruInvestigationPrompt(detail: NonNullable<ReturnType<typeof useVantaUniverseStore.getState>['inspectorDetail']>): string {
  const lines: string[] = [
    `Investigate ${detail.targetKind} \`${detail.title}\` in repository \`${detail.repoName}\`.`,
    '',
    '### Structural Context (Vanta)',
    `- Repository: ${detail.repoName}`,
  ];
  if (detail.moduleLabel) lines.push(`- Module: ${detail.moduleLabel}`);
  if (detail.file) {
    lines.push(`- Location: \`${detail.file}${detail.line ? `:${detail.line}` : ''}\``);
  }
  lines.push(
    `- Metrics: ${detail.stats.nodes.toLocaleString()} nodes, ${detail.stats.edges.toLocaleString()} edges, ${detail.stats.modules} modules`,
  );
  if (detail.stats.inDegree > 0 || detail.stats.outDegree > 0) {
    lines.push(
      `- Symbol degree: ${detail.stats.inDegree} incoming, ${detail.stats.outDegree} outgoing (centrality ${(detail.stats.centrality * 100).toFixed(0)}%)`,
    );
  }
  if (detail.topModules.length > 0) {
    lines.push(
      `- Top modules: ${detail.topModules
        .slice(0, 6)
        .map((m) => `${m.label} (${m.symbolCount.toLocaleString()})`)
        .join(', ')}`,
    );
  }
  if (detail.incoming.length > 0) {
    lines.push(
      `- Incoming callers/importers: ${detail.incoming
        .slice(0, 6)
        .map((r) => `\`${r.label}\` (${r.relation})`)
        .join(', ')}`,
    );
  }
  if (detail.outgoing.length > 0) {
    lines.push(
      `- Outgoing callees/deps: ${detail.outgoing
        .slice(0, 6)
        .map((r) => `\`${r.label}\` (${r.relation})`)
        .join(', ')}`,
    );
  }
  if (detail.insights.length > 0) {
    lines.push('', '### Key Insights');
    for (const ins of detail.insights.slice(0, 5)) {
      lines.push(`- ${ins.title} — ${ins.detail}`);
    }
  }
  if (detail.dependencies.length > 0) {
    lines.push('', '### Cross-Repository Dependencies');
    for (const dep of detail.dependencies.slice(0, 5)) {
      lines.push(`- ${dep.sourceRepoName} -> ${dep.targetRepoName} (${dep.kind}: ${dep.evidence})`);
    }
  }
  return lines.join('\n');
}

export default function VantaInspector() {
  const selectedTarget = useVantaUniverseStore((s) => s.selectedTarget);
  const repositories = useVantaUniverseStore((s) => s.repositories);
  const inspectorDetail = useVantaUniverseStore((s) => s.inspectorDetail);
  const inspectorLoading = useVantaUniverseStore((s) => s.inspectorLoading);
  const inspectorTab = useVantaUniverseStore((s) => s.inspectorTab);

  const clearSelection = useVantaUniverseStore((s) => s.clearSelection);
  const setInspectorTab = useVantaUniverseStore((s) => s.setInspectorTab);
  const selectTarget = useVantaUniverseStore((s) => s.selectTarget);
  const setPathSource = useVantaUniverseStore((s) => s.setPathSource);
  const runImpactAnalysis = useVantaUniverseStore((s) => s.runImpactAnalysis);
  const loadRepoHighDensity = useVantaUniverseStore((s) => s.loadRepoHighDensity);

  if (!selectedTarget) return null;

  const repoMeta = repositories.find((r) => r.id === selectedTarget.repoId);
  const detail = inspectorDetail;
  const colorIdx = repoMeta?.colorIndex ?? 0;

  const handleInvestigateWithHaru = () => {
    const promptText = detail
      ? buildHaruInvestigationPrompt(detail)
      : `Investigate \`${selectedTarget.label ?? selectedTarget.id}\` in repository \`${repoMeta?.name ?? selectedTarget.repoId}\`.`;

    const payload = {
      text: promptText,
      title: detail?.title ?? selectedTarget.label ?? selectedTarget.id,
      source: 'vanta',
    };

    const aws = useAgentWindowStore.getState();
    const targetView = aws.openConversationId ? 'conversation' : 'home';
    if (aws.view !== 'home' && aws.view !== 'conversation') {
      aws.setView(targetView);
      window.setTimeout(() => {
        window.dispatchEvent(new CustomEvent(COMPOSER_SEED_EVENT, { detail: payload }));
      }, 180);
    } else {
      window.dispatchEvent(new CustomEvent(COMPOSER_SEED_EVENT, { detail: payload }));
    }
  };

  return (
    <aside className="vanta-inspector" aria-label="Selected entity inspector">
      <div className="vanta-inspector-head">
        <div className="vanta-inspector-identity">
          <span
            className={`vanta-inspector-swatch vanta-repo-color-${colorIdx}`}
            aria-hidden="true"
          />
          <div className="vanta-inspector-titles">
            <div className="vanta-inspector-name">
              {detail?.title ?? selectedTarget.label ?? selectedTarget.id}
            </div>
            <div className="vanta-inspector-kind">
              {detail
                ? detail.targetKind.charAt(0).toUpperCase() + detail.targetKind.slice(1)
                : selectedTarget.kind}
            </div>
          </div>
        </div>
        <button
          type="button"
          className="vanta-icon-btn"
          onClick={clearSelection}
          title="Close inspector"
          aria-label="Close inspector"
        >
          <PhosphorIcon icon={Cancel01Icon} size={14} />
        </button>
      </div>

      <div className="vanta-inspector-tabs" role="tablist" aria-label="Inspector sections">
        {(['overview', 'structure', 'activity'] as VantaInspectorTab[]).map((tab) => (
          <button
            key={tab}
            type="button"
            role="tab"
            aria-selected={inspectorTab === tab}
            className={`vanta-inspector-tab ${inspectorTab === tab ? 'is-active' : ''}`}
            onClick={() => setInspectorTab(tab)}
          >
            {tab.charAt(0).toUpperCase() + tab.slice(1)}
          </button>
        ))}
      </div>

      <div className="vanta-inspector-body">
        {inspectorLoading && !detail ? (
          <div className="vanta-inspector-loading" role="status">
            Inspecting structural graph…
          </div>
        ) : detail ? (
          <>
            {inspectorTab === 'overview' && (
              <div className="vanta-tab-stack">
                <div className="vanta-stat-trio">
                  {detail.targetKind === 'symbol' ? (
                    <>
                      <div className="vanta-stat-cell">
                        <div className="vanta-stat-val">{detail.stats.inDegree}</div>
                        <div className="vanta-stat-lbl">Incoming</div>
                      </div>
                      <div className="vanta-stat-cell">
                        <div className="vanta-stat-val">{detail.stats.outDegree}</div>
                        <div className="vanta-stat-lbl">Outgoing</div>
                      </div>
                      <div className="vanta-stat-cell">
                        <div className="vanta-stat-val">{(detail.stats.centrality * 100).toFixed(0)}%</div>
                        <div className="vanta-stat-lbl">Centrality</div>
                      </div>
                    </>
                  ) : (
                    <>
                      <div className="vanta-stat-cell">
                        <div className="vanta-stat-val">{detail.stats.nodes.toLocaleString()}</div>
                        <div className="vanta-stat-lbl">Nodes</div>
                      </div>
                      <div className="vanta-stat-cell">
                        <div className="vanta-stat-val">{detail.stats.edges.toLocaleString()}</div>
                        <div className="vanta-stat-lbl">Edges</div>
                      </div>
                      <div className="vanta-stat-cell">
                        <div className="vanta-stat-val">{detail.stats.modules}</div>
                        <div className="vanta-stat-lbl">Modules</div>
                      </div>
                    </>
                  )}
                </div>

                {detail.file && (
                  <div className="vanta-location-row">
                    <span className="vanta-loc-path" title={detail.file}>
                      {detail.file}
                      {detail.line ? `:${detail.line}` : ''}
                    </span>
                    <button
                      type="button"
                      className="vanta-mini-action"
                      onClick={() =>
                        void openProjectInMainWindow({
                          dir: detail.repoPath,
                          path: detail.file!,
                          line: detail.line ?? undefined,
                        })
                      }
                    >
                      <PhosphorIcon icon={CodeIcon} size={12} />
                      Open
                    </button>
                  </div>
                )}

                {detail.topModules.length > 0 && (
                  <section className="vanta-inspector-section">
                    <h4>Top modules</h4>
                    <div className="vanta-module-ranks">
                      {detail.topModules.slice(0, 6).map((mod) => (
                        <button
                          key={mod.uid}
                          type="button"
                          className="vanta-rank-row"
                          onClick={() => {
                            void selectTarget({
                              kind: 'module',
                              repoId: detail.repoId,
                              repoPath: detail.repoPath,
                              id: mod.id,
                              uid: mod.uid,
                              label: mod.label,
                            });
                            void loadRepoHighDensity(detail.repoPath, mod.id);
                            window.dispatchEvent(
                              new CustomEvent('vanta:camera-focus', {
                                detail: { type: 'module', repoId: detail.repoId, moduleId: mod.id },
                              }),
                            );
                          }}
                        >
                          <span
                            className={`vanta-mod-dot vanta-repo-color-${colorIdx}`}
                            aria-hidden="true"
                          />
                          <span className="vanta-rank-name">
                            {formatModuleLabel(mod.id, mod.label)}
                          </span>
                          <span className="vanta-rank-val">{mod.symbolCount.toLocaleString()}</span>
                        </button>
                      ))}
                    </div>
                  </section>
                )}

                {detail.insights.length > 0 && (
                  <section className="vanta-inspector-section">
                    <h4>Key insights</h4>
                    <div className="vanta-insight-list">
                      {detail.insights.map((ins, idx) => (
                        <div key={`${ins.kind}-${idx}`} className="vanta-insight-card">
                          <span className="vanta-insight-icon" aria-hidden="true">
                            <PhosphorIcon
                              icon={
                                ins.kind === 'cross_repo'
                                  ? GitForkIcon
                                  : ins.kind === 'churn'
                                    ? Activity01Icon
                                    : HierarchyIcon
                              }
                              size={13}
                            />
                          </span>
                          <span className="vanta-insight-text">{ins.title}</span>
                        </div>
                      ))}
                    </div>
                  </section>
                )}

                <div className="vanta-action-pair">
                  <button
                    type="button"
                    className="vanta-secondary-btn"
                    onClick={() => setPathSource(selectedTarget)}
                  >
                    <PhosphorIcon icon={GitCompareIcon} size={13} />
                    Trace path
                  </button>
                  <button
                    type="button"
                    className="vanta-secondary-btn"
                    onClick={() => void runImpactAnalysis(selectedTarget)}
                  >
                    <PhosphorIcon icon={Activity01Icon} size={13} />
                    Blast impact
                  </button>
                </div>
              </div>
            )}

            {inspectorTab === 'structure' && (
              <div className="vanta-tab-stack">
                <section className="vanta-inspector-section">
                  <h4>Incoming references ({detail.incoming.length})</h4>
                  {detail.incoming.length === 0 ? (
                    <p className="vanta-empty-note">No incoming callers or importers indexed.</p>
                  ) : (
                    <div className="vanta-rel-list">
                      {detail.incoming.map((rel) => (
                        <button
                          key={`${rel.uid}-${rel.relation}`}
                          type="button"
                          className="vanta-rel-row"
                          onClick={() => {
                            void selectTarget({
                              kind: 'symbol',
                              repoId: detail.repoId,
                              repoPath: detail.repoPath,
                              id: rel.rawId,
                              uid: rel.uid,
                              label: rel.label,
                            });
                            window.dispatchEvent(
                              new CustomEvent('vanta:camera-focus', {
                                detail: { type: 'node', uid: rel.uid },
                              }),
                            );
                          }}
                        >
                          <span className="vanta-rel-name">{rel.label}</span>
                          <span className="vanta-rel-badge">{rel.relation}</span>
                        </button>
                      ))}
                    </div>
                  )}
                </section>

                <section className="vanta-inspector-section">
                  <h4>Outgoing dependencies ({detail.outgoing.length})</h4>
                  {detail.outgoing.length === 0 ? (
                    <p className="vanta-empty-note">No outgoing dependencies indexed.</p>
                  ) : (
                    <div className="vanta-rel-list">
                      {detail.outgoing.map((rel) => (
                        <button
                          key={`${rel.uid}-${rel.relation}-out`}
                          type="button"
                          className="vanta-rel-row"
                          onClick={() => {
                            void selectTarget({
                              kind: 'symbol',
                              repoId: detail.repoId,
                              repoPath: detail.repoPath,
                              id: rel.rawId,
                              uid: rel.uid,
                              label: rel.label,
                            });
                            window.dispatchEvent(
                              new CustomEvent('vanta:camera-focus', {
                                detail: { type: 'node', uid: rel.uid },
                              }),
                            );
                          }}
                        >
                          <span className="vanta-rel-name">{rel.label}</span>
                          <span className="vanta-rel-badge">{rel.relation}</span>
                        </button>
                      ))}
                    </div>
                  )}
                </section>

                {detail.dependencies.length > 0 && (
                  <section className="vanta-inspector-section">
                    <h4>Cross-repo edges ({detail.dependencies.length})</h4>
                    <div className="vanta-rel-list">
                      {detail.dependencies.map((dep) => (
                        <div key={dep.id} className="vanta-dep-row">
                          <div className="vanta-dep-flow">
                            {dep.sourceRepoName} → {dep.targetRepoName}
                          </div>
                          <div className="vanta-dep-ev">
                            {dep.kind} · {dep.evidence}
                          </div>
                        </div>
                      ))}
                    </div>
                  </section>
                )}
              </div>
            )}

            {inspectorTab === 'activity' && (
              <div className="vanta-tab-stack">
                <section className="vanta-inspector-section">
                  <h4>Active Aleph agents ({detail.agentActivity.length})</h4>
                  {detail.agentActivity.length === 0 ? (
                    <p className="vanta-empty-note">No active agent claims on this scope.</p>
                  ) : (
                    <div className="vanta-rel-list">
                      {detail.agentActivity.map((ag) => (
                        <div key={ag.agentId} className="vanta-dep-row">
                          <div className="vanta-dep-flow">
                            {ag.role} ({ag.lifecycle})
                          </div>
                          {ag.path && <div className="vanta-dep-ev">{ag.path}</div>}
                          {ag.taskSummary && <div className="vanta-dep-ev">{ag.taskSummary}</div>}
                        </div>
                      ))}
                    </div>
                  )}
                </section>

                <section className="vanta-inspector-section">
                  <h4>Recent Git changes ({detail.recentCommits.length})</h4>
                  {detail.recentCommits.length === 0 ? (
                    <p className="vanta-empty-note">No recent commits matched this target.</p>
                  ) : (
                    <div className="vanta-rel-list">
                      {detail.recentCommits.map((c) => (
                        <div key={c.sha} className="vanta-dep-row">
                          <div className="vanta-dep-flow">{c.summary}</div>
                          <div className="vanta-dep-ev">
                            {c.sha} · {c.author}
                          </div>
                        </div>
                      ))}
                    </div>
                  )}
                </section>
              </div>
            )}
          </>
        ) : (
          <p className="vanta-empty-note">Select a symbol, module, or repository to inspect.</p>
        )}
      </div>

      <div className="vanta-inspector-foot">
        <button
          type="button"
          className="vanta-investigate-btn"
          onClick={handleInvestigateWithHaru}
        >
          <PhosphorIcon icon={CommentAdd01Icon} size={14} />
          <span>Investigate with Haru</span>
        </button>
      </div>
    </aside>
  );
}
