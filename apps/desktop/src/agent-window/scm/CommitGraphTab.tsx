import { useCallback, useEffect, useRef, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  CaretDownIcon as ArrowDown01Icon,
  ArrowRightIcon as ArrowRight01Icon,
  CopyIcon as Copy01Icon,
  GitBranchIcon,
  GitCommitIcon,
  GitMergeIcon,
  GitPullRequestIcon,
  CheckIcon as Tick01Icon,
  ArrowUUpLeftIcon as UndoIcon,
} from '@phosphor-icons/react';
import {
  scmCheckout,
  scmCherryPick,
  scmCommitDetail,
  scmCommitFileDiff,
  scmCommitGraph,
  scmCreateBranch,
  scmRevertCommit,
  type ScmCommitDetail,
  type ScmCommitNode,
} from '../../lib/api/scm';
import { useScmStore } from './scmStore';
import { ScmConfirmDialog, type ScmConfirmRequest } from './ConfirmModal';

const ROW_HEIGHT = 54;
const OVERSCAN = 8;
const LANE_SPACING = 18;
const LANE_X0 = 14;

const LANE_COLORS = [
  'var(--scm-lane-0)',
  'var(--scm-lane-1)',
  'var(--scm-lane-2)',
  'var(--scm-lane-3)',
  'var(--scm-lane-4)',
  'var(--scm-lane-5)',
];

function laneColor(index: number): string {
  return LANE_COLORS[Math.abs(index) % LANE_COLORS.length];
}

function laneX(col: number): number {
  return LANE_X0 + col * LANE_SPACING;
}

function CommitLaneCell({ node }: { node: ScmCommitNode }) {
  const cols = Math.max(node.activeLanes, node.lane + 1, 2);
  const width = Math.min(128, LANE_X0 + cols * LANE_SPACING + 10);
  const cy = ROW_HEIGHT / 2;
  const cx = laneX(node.lane);
  const mainColor = laneColor(0);
  const colorFor = (col: number, fallback: number) =>
    col === 0 ? mainColor : laneColor(fallback);

  return (
    <svg
      className="haru-scm-commit-svg"
      width={width}
      height={ROW_HEIGHT}
      viewBox={`0 0 ${width} ${ROW_HEIGHT}`}
      aria-hidden="true"
    >
      {/* Passing lanes stay visible between rows. Without these, a lane that
          is not the current commit disappears for a row and the main line
          looks broken. */}
      {Array.from({ length: cols }, (_, col) => (
        <line
          key={`lane-${col}`}
          x1={laneX(col)}
          y1={0}
          x2={laneX(col)}
          y2={ROW_HEIGHT}
          stroke={col === 0 ? mainColor : 'var(--border-subtle)'}
          strokeWidth={col === 0 ? 2 : 1.25}
          strokeOpacity={col === 0 ? 0.9 : 0.65}
          strokeLinecap="round"
        />
      ))}

      {/* Incoming top line for this commit's lane */}
      <line
        x1={cx}
        y1={0}
        x2={cx}
        y2={cy}
        stroke={colorFor(node.lane, node.colorIndex)}
        strokeWidth={node.lane === 0 ? 2 : 1.75}
        strokeLinecap="round"
      />

      {/* Outgoing edges to parent lanes */}
      {node.edges.map((edge, idx) => {
        const x1 = laneX(edge.fromCol);
        const x2 = laneX(edge.toCol);
        const color = colorFor(edge.toCol, edge.colorIndex);
        const width = edge.fromCol === 0 || edge.toCol === 0 ? 2 : edge.isMerge ? 1.5 : 1.75;
        if (x1 === x2) {
          return (
            <line
              key={idx}
              x1={x1}
              y1={cy}
              x2={x2}
              y2={ROW_HEIGHT}
              stroke={color}
              strokeWidth={width}
              strokeLinecap="round"
            />
          );
        }
        const midY = (cy + ROW_HEIGHT) / 2;
        const d = `M ${x1} ${cy} C ${x1} ${midY}, ${x2} ${midY}, ${x2} ${ROW_HEIGHT}`;
        return (
          <path
            key={idx}
            d={d}
            fill="none"
            stroke={color}
            strokeWidth={width}
            strokeLinecap="round"
          />
        );
      })}

      {/* Commit Node */}
      <circle
        cx={cx}
        cy={cy}
        r={node.isHead ? 5.5 : 4.25}
        fill={colorFor(node.lane, node.colorIndex)}
        stroke="var(--bg-deep)"
        strokeWidth={1.75}
      />
    </svg>
  );
}

interface CommitGraphTabProps {
  repoPath: string;
  onStatusMessage: (msg: string, tone?: 'info' | 'error' | 'success') => void;
}

export default function CommitGraphTab({ repoPath, onStatusMessage }: CommitGraphTabProps) {
  const {
    branchFilter,
    commitSearch,
    includeMerges,
    selectedCommitSha,
    pullRequests,
    setSelectedCommitSha,
    refreshRepo,
    openPrInWorkspace,
  } = useScmStore();

  const [commits, setCommits] = useState<ScmCommitNode[]>([]);
  const [hasMore, setHasMore] = useState(false);
  const [loading, setLoading] = useState(false);
  const [loadingMore, setLoadingMore] = useState(false);
  const [detail, setDetail] = useState<ScmCommitDetail | null>(null);
  const [loadingDetail, setLoadingDetail] = useState(false);
  const [filesOpen, setFilesOpen] = useState(true);
  const [expandedDiffs, setExpandedDiffs] = useState<Record<string, string>>({});
  const [copiedSha, setCopiedSha] = useState(false);
  const [newBranchMode, setNewBranchMode] = useState(false);
  const [newBranchName, setNewBranchName] = useState('');
  const [confirmReq, setConfirmReq] = useState<ScmConfirmRequest | null>(null);

  const scrollRef = useRef<HTMLDivElement | null>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(600);

  const loadGraph = useCallback(async () => {
    if (!repoPath) return;
    setLoading(true);
    try {
      const page = await scmCommitGraph({
        dir: repoPath,
        branchFilter,
        search: commitSearch.trim() || undefined,
        includeMerges,
        offset: 0,
        limit: 80,
      });
      setCommits(page.commits);
      setHasMore(page.hasMore);
      if (page.commits.length > 0 && !selectedCommitSha) {
        setSelectedCommitSha(page.commits[0].sha);
      }
    } catch (e) {
      onStatusMessage(e instanceof Error ? e.message : String(e), 'error');
    } finally {
      setLoading(false);
    }
  }, [repoPath, branchFilter, commitSearch, includeMerges, selectedCommitSha, setSelectedCommitSha, onStatusMessage]);

  useEffect(() => {
    void loadGraph();
  }, [loadGraph]);

  const loadMore = async () => {
    if (!repoPath || loadingMore || !hasMore) return;
    setLoadingMore(true);
    try {
      const page = await scmCommitGraph({
        dir: repoPath,
        branchFilter,
        search: commitSearch.trim() || undefined,
        includeMerges,
        offset: commits.length,
        limit: 80,
      });
      setCommits((prev) => [...prev, ...page.commits]);
      setHasMore(page.hasMore);
    } catch (e) {
      onStatusMessage(e instanceof Error ? e.message : String(e), 'error');
    } finally {
      setLoadingMore(false);
    }
  };

  useEffect(() => {
    if (!repoPath || !selectedCommitSha) {
      setDetail(null);
      return;
    }
    setLoadingDetail(true);
    setExpandedDiffs({});
    setNewBranchMode(false);
    void scmCommitDetail(repoPath, selectedCommitSha)
      .then((d) => setDetail(d))
      .catch(() => setDetail(null))
      .finally(() => setLoadingDetail(false));
  }, [repoPath, selectedCommitSha]);

  useEffect(() => {
    const el = scrollRef.current;
    if (!el || typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver(() => {
      setViewportHeight(el.clientHeight || 600);
    });
    ro.observe(el);
    setViewportHeight(el.clientHeight || 600);
    return () => ro.disconnect();
  }, []);

  const totalHeight = commits.length * ROW_HEIGHT;
  const startIdx = Math.max(0, Math.floor(scrollTop / ROW_HEIGHT) - OVERSCAN);
  const visibleCount = Math.ceil(viewportHeight / ROW_HEIGHT) + OVERSCAN * 2;
  const endIdx = Math.min(commits.length, startIdx + visibleCount);
  const visibleRows = commits.slice(startIdx, endIdx);

  const toggleFilePatch = async (filePath: string) => {
    if (!detail) return;
    if (expandedDiffs[filePath] !== undefined) {
      setExpandedDiffs((prev) => {
        const next = { ...prev };
        delete next[filePath];
        return next;
      });
      return;
    }
    try {
      const patch = await scmCommitFileDiff(repoPath, detail.sha, filePath);
      setExpandedDiffs((prev) => ({ ...prev, [filePath]: patch || '(binary or empty diff)' }));
    } catch (e) {
      setExpandedDiffs((prev) => ({
        ...prev,
        [filePath]: e instanceof Error ? e.message : String(e),
      }));
    }
  };

  const handleCheckoutCommit = () => {
    if (!detail) return;
    setConfirmReq({
      title: `Checkout commit ${detail.shortSha}?`,
      description:
        'Checking out a commit directly puts your working tree into detached HEAD state unless you create a branch from it.',
      confirmLabel: 'Checkout commit',
      danger: false,
      onConfirm: async () => {
        await scmCheckout(repoPath, detail.sha);
        await refreshRepo(repoPath);
        await loadGraph();
        onStatusMessage(`Checked out ${detail.shortSha}`, 'success');
      },
    });
  };

  const handleCreateBranchFromHere = async () => {
    if (!detail || !newBranchName.trim()) return;
    try {
      await scmCreateBranch(repoPath, newBranchName.trim(), detail.sha, true);
      setNewBranchName('');
      setNewBranchMode(false);
      await refreshRepo(repoPath);
      await loadGraph();
      onStatusMessage(`Created and switched to branch ${newBranchName.trim()}`, 'success');
    } catch (e) {
      onStatusMessage(e instanceof Error ? e.message : String(e), 'error');
    }
  };

  const handleCherryPick = async () => {
    if (!detail) return;
    try {
      await scmCherryPick(repoPath, detail.sha);
      await refreshRepo(repoPath);
      await loadGraph();
      onStatusMessage(`Cherry-picked ${detail.shortSha}`, 'success');
    } catch (e) {
      onStatusMessage(e instanceof Error ? e.message : String(e), 'error');
    }
  };

  const handleRevertCommit = () => {
    if (!detail) return;
    setConfirmReq({
      title: `Revert commit ${detail.shortSha}?`,
      description: `This creates a new commit undoing all changes introduced in "${detail.summary}".`,
      confirmLabel: 'Revert commit',
      danger: true,
      onConfirm: async () => {
        await scmRevertCommit(repoPath, detail.sha);
        await refreshRepo(repoPath);
        await loadGraph();
        onStatusMessage(`Reverted ${detail.shortSha}`, 'success');
      },
    });
  };

  const linkedPr = detail?.prNumber
    ? pullRequests.find((p) => p.repoPath === repoPath && p.number === detail.prNumber)
    : undefined;

  return (
    <div className="haru-scm-graph-split">
      {/* Virtualized SVG Commit Graph List */}
      <div
        ref={scrollRef}
        className="haru-scm-graph-viewport"
        onScroll={(e) => {
          const el = e.currentTarget;
          setScrollTop(el.scrollTop);
          if (hasMore && !loadingMore && el.scrollHeight - el.scrollTop - el.clientHeight < 240) {
            void loadMore();
          }
        }}
      >
        {loading && commits.length === 0 && (
          <div className="haru-scm-empty-state">Loading commit history…</div>
        )}
        {!loading && commits.length === 0 && (
          <div className="haru-scm-empty-state">
            <PhosphorIcon icon={GitCommitIcon} size={22} strokeWidth={1.4} color="var(--text-dim)" />
            <span>No commits match the active branch or search filter.</span>
          </div>
        )}

        {commits.length > 0 && (
          <div className="haru-scm-graph-list-inner" style={{ height: totalHeight }}>
            {visibleRows.map((node, i) => {
              const absoluteIdx = startIdx + i;
              const selected = node.sha === selectedCommitSha;
              return (
                <button
                  key={node.sha}
                  type="button"
                  className={`haru-scm-commit-row ${selected ? 'selected' : ''}`}
                  style={{ top: absoluteIdx * ROW_HEIGHT }}
                  onClick={() => setSelectedCommitSha(node.sha)}
                >
                  <CommitLaneCell node={node} />
                  <div className="haru-scm-commit-content">
                    <div className="haru-scm-commit-line1">
                      {node.refs.slice(0, 3).map((r) => (
                        <span key={r.fullName} className={`haru-scm-ref-pill ${r.kind}`}>
                          {r.name}
                        </span>
                      ))}
                      <span className="haru-scm-commit-msg">{node.summary}</span>
                    </div>
                    <div className="haru-scm-commit-line2">
                      <span className="haru-scm-sha">{node.shortSha}</span>
                      <span>·</span>
                      <span>{node.author}</span>
                      <span>·</span>
                      <span>{node.relativeTime}</span>
                    </div>
                  </div>
                  <div className="haru-scm-commit-right-meta">
                    {node.prNumber !== null && (
                      <span className="haru-scm-pr-chip">#{node.prNumber}</span>
                    )}
                  </div>
                </button>
              );
            })}
          </div>
        )}

        {hasMore && (
          <div className="haru-scm-load-more-row">
            <button
              type="button"
              className="haru-scm-btn"
              onClick={() => void loadMore()}
              disabled={loadingMore}
            >
              {loadingMore ? 'Loading more commits…' : 'Load more commits'}
            </button>
          </div>
        )}
      </div>

      {/* Right Commit Inspector Drawer */}
      <aside className="haru-scm-inspector" aria-label="Commit inspector">
        {!detail && !loadingDetail && (
          <div className="haru-scm-empty-note">Select a commit in the graph to inspect it.</div>
        )}
        {loadingDetail && <div className="haru-scm-empty-note">Loading commit details…</div>}

        {detail && !loadingDetail && (
          <>
            <div>
              <h3 className="haru-scm-inspector-title">{detail.summary}</h3>
              <div className="haru-scm-inspector-meta" style={{ marginTop: 6 }}>
                <span className="haru-scm-sha">{detail.shortSha}</span>
                <button
                  type="button"
                  className="haru-scm-icon-btn haru-scm-icon-btn-xs"
                  title="Copy full commit SHA"
                  aria-label="Copy commit hash"
                  onClick={() => {
                    void navigator.clipboard?.writeText(detail.sha);
                    setCopiedSha(true);
                    setTimeout(() => setCopiedSha(false), 1500);
                  }}
                >
                  <PhosphorIcon
                    icon={copiedSha ? Tick01Icon : Copy01Icon}
                    size={12}
                    strokeWidth={1.6}
                    color={copiedSha ? 'var(--success)' : 'currentColor'}
                  />
                </button>
                <span>·</span>
                <span>{detail.relativeTime}</span>
              </div>
            </div>

            <div className="haru-scm-inspector-meta">
              <span className="haru-scm-avatar">
                {detail.author.trim().slice(0, 2).toUpperCase() || '?'}
              </span>
              <div style={{ minWidth: 0 }}>
                <div style={{ color: 'var(--text-main)', fontWeight: 500 }}>{detail.author}</div>
                {detail.authorEmail && (
                  <div className="haru-scm-truncate">{detail.authorEmail}</div>
                )}
              </div>
            </div>

            {detail.body && <p className="haru-scm-inspector-body">{detail.body}</p>}

            {/* Collapsible Changed Files */}
            <div className="haru-scm-inspector-section">
              <button
                type="button"
                className="haru-scm-section-toggle"
                onClick={() => setFilesOpen((v) => !v)}
              >
                <PhosphorIcon
                  icon={filesOpen ? ArrowDown01Icon : ArrowRight01Icon}
                  size={12}
                  strokeWidth={1.8}
                  color="var(--text-dim)"
                />
                <span>Changed files</span>
                <span className="haru-scm-section-count">{detail.changedFiles.length}</span>
              </button>

              {filesOpen && (
                <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                  {detail.changedFiles.map((cf) => (
                    <div key={cf.path}>
                      <button
                        type="button"
                        className="haru-scm-mini-file-row"
                        onClick={() => void toggleFilePatch(cf.path)}
                      >
                        <span
                          className={`haru-scm-file-badge ${cf.status === 'A' ? 'staged' : cf.status === 'D' ? 'conflicted' : 'unstaged'}`}
                        >
                          {cf.status}
                        </span>
                        <span className="haru-scm-truncate" style={{ flex: 1 }}>
                          {cf.path}
                        </span>
                        <span style={{ color: 'var(--text-dim)', fontSize: 10 }}>
                          +{cf.additions}/-{cf.deletions}
                        </span>
                      </button>
                      {expandedDiffs[cf.path] && (
                        <pre
                          style={{
                            margin: '4px 0 6px',
                            padding: 8,
                            borderRadius: 6,
                            border: '1px solid var(--border-subtle)',
                            background: 'var(--bg-deep)',
                            fontFamily: 'var(--font-mono)',
                            fontSize: 10.5,
                            overflowX: 'auto',
                            maxHeight: 220,
                            whiteSpace: 'pre-wrap',
                          }}
                        >
                          {expandedDiffs[cf.path]}
                        </pre>
                      )}
                    </div>
                  ))}
                </div>
              )}
            </div>

            {detail.prNumber !== null && (
              <div className="haru-scm-inspector-section">
                <button
                  type="button"
                  className="haru-scm-action-row"
                  onClick={() => {
                    if (linkedPr) openPrInWorkspace(linkedPr);
                    else
                      onStatusMessage(
                        `Commit references PR #${detail.prNumber}. Refresh Pull Requests to open details.`,
                        'info',
                      );
                  }}
                >
                  <PhosphorIcon
                    icon={GitPullRequestIcon}
                    size={13}
                    strokeWidth={1.6}
                    color="var(--accent)"
                  />
                  <span>Pull request #{detail.prNumber}</span>
                </button>
              </div>
            )}

            {/* Contextual Git Actions */}
            <div className="haru-scm-inspector-actions">
              <button type="button" className="haru-scm-action-row" onClick={handleCheckoutCommit}>
                <PhosphorIcon icon={GitBranchIcon} size={13} strokeWidth={1.6} color="currentColor" />
                <span>Checkout</span>
              </button>

              <button
                type="button"
                className="haru-scm-action-row"
                onClick={() => setNewBranchMode((v) => !v)}
              >
                <PhosphorIcon icon={GitMergeIcon} size={13} strokeWidth={1.6} color="currentColor" />
                <span>Create branch from here…</span>
              </button>

              {newBranchMode && (
                <div style={{ display: 'flex', gap: 6, padding: '4px 4px 6px' }}>
                  <input
                    type="text"
                    className="haru-scm-mini-input"
                    placeholder="Branch name…"
                    value={newBranchName}
                    onChange={(e) => setNewBranchName(e.target.value)}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') void handleCreateBranchFromHere();
                    }}
                    autoFocus
                  />
                  <button
                    type="button"
                    className="haru-scm-btn haru-scm-btn-primary haru-scm-btn-xs"
                    onClick={() => void handleCreateBranchFromHere()}
                  >
                    Create
                  </button>
                </div>
              )}

              <button type="button" className="haru-scm-action-row" onClick={() => void handleCherryPick()}>
                <PhosphorIcon icon={GitCommitIcon} size={13} strokeWidth={1.6} color="currentColor" />
                <span>Cherry-pick…</span>
              </button>

              <button
                type="button"
                className="haru-scm-action-row danger"
                onClick={handleRevertCommit}
              >
                <PhosphorIcon icon={UndoIcon} size={13} strokeWidth={1.6} color="var(--error)" />
                <span>Revert…</span>
              </button>
            </div>
          </>
        )}
      </aside>

      <ScmConfirmDialog request={confirmReq} onClose={() => setConfirmReq(null)} />
    </div>
  );
}
