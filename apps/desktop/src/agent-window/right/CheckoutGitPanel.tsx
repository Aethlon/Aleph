import { Fragment, memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  CheckCircleIcon as CheckmarkCircle02Icon,
  CopyIcon as Copy01Icon,
  GitBranchIcon,
  GitCommitIcon,
  GitMergeIcon,
  ArrowClockwiseIcon as RefreshIcon,
} from '@phosphor-icons/react';
import { gitDiff, gitFileList, gitLogRich, gitStage, gitStatus, gitUnstage } from '../../lib/api/git';
import { computeLanes, parseCommitMessage, parseMergeSubject, parseRichLogLine, type ParsedCommit } from '../../lib/git/lanes';
import type { GitFileEntry, GitStatus } from '../../store/types';
import { Loader } from '../../packages/motion';
import './workspace-artifacts.css';

const LANE_TOKENS = ['var(--info)', 'var(--accent)', 'var(--success)', 'var(--warning)', 'var(--accent-2)'];
const laneStroke = (lane: number) => LANE_TOKENS[lane % LANE_TOKENS.length];
const LANE_W = 14;
const ROW_H = 38;

function renderSubjectTokens(subject: string) {
  const merge = parseMergeSubject(subject);
  if (merge) {
    return (
      <span className="haw-git-merge-phrase">
        <span>Merge</span>
        <span className="haw-git-branch-inline">
          <PhosphorIcon icon={GitBranchIcon} size={10} strokeWidth={1.8} />
          {merge.source}
        </span>
        {merge.target && (
          <>
            <span>into</span>
            <span className="haw-git-branch-inline">
              <PhosphorIcon icon={GitBranchIcon} size={10} strokeWidth={1.8} />
              {merge.target}
            </span>
          </>
        )}
      </span>
    );
  }
  const parts = subject.split(/(\b[\w./-]+\.(?:tsx?|jsx?|rs|json|css|md|yml|yaml|toml|py|go)\b)/g);
  return parts.map((part, idx) =>
    idx % 2 === 1 ? (
      <code key={idx} className="haw-git-file-inline">
        {part}
      </code>
    ) : (
      <Fragment key={idx}>{part}</Fragment>
    ),
  );
}

export default function CheckoutGitPanel({ root }: { root: string }) {
  const [revision, setRevision] = useState(0);
  const [filter, setFilter] = useState<'all' | 'merges'>('all');
  const [copiedHash, setCopiedHash] = useState<string | null>(null);
  const [snapshot, setSnapshot] = useState<{
    status: GitStatus | null;
    files: GitFileEntry[];
    log: string[];
    historyError: boolean;
  }>();
  const [error, setError] = useState('');
  const refresh = useCallback(() => setRevision((value) => value + 1), []);

  useEffect(() => {
    let active = true;
    void Promise.all([
      gitStatus(root),
      gitFileList(root),
      gitLogRich(root).then(
        (log) => ({ log, historyError: false }),
        () => ({ log: [], historyError: true }),
      ),
    ])
      .then(([status, files, history]) => {
        if (active) {
          setSnapshot({ status, files, ...history });
          setError('');
        }
      })
      .catch((cause: unknown) => {
        if (active) setError(String(cause));
      });
    return () => {
      active = false;
    };
  }, [root, revision]);

  const commits = useMemo<ParsedCommit[]>(() => {
    if (!snapshot?.log?.length) return [];
    const parsed = snapshot.log
      .filter(Boolean)
      .map((row) => parseRichLogLine(row))
      .filter((c): c is ParsedCommit => c !== null);
    return computeLanes(parsed);
  }, [snapshot?.log]);

  const visibleCommits = useMemo(
    () => (filter === 'merges' ? commits.filter((c) => c.parents.length > 1 || parseMergeSubject(c.message) !== null) : commits),
    [commits, filter],
  );

  const maxLane = useMemo(
    () => visibleCommits.reduce((acc, c) => Math.max(acc, c.lane, c.incoming.length - 1, c.outgoing.length - 1), 0),
    [visibleCommits],
  );
  const svgWidth = Math.max(22, (maxLane + 1) * LANE_W + 6);

  const copyHash = (hash: string) => {
    void navigator.clipboard?.writeText(hash).catch(() => {});
    setCopiedHash(hash);
    window.setTimeout(() => setCopiedHash((curr) => (curr === hash ? null : curr)), 1600);
  };

  return (
    <section className="haw-scoped-git" aria-label="Checkout Git">
      <header className="haw-artifact-toolbar haw-git-header">
        <div className="haw-git-branch-pill">
          <PhosphorIcon icon={GitBranchIcon} size={13} strokeWidth={1.8} />
          <strong>{snapshot?.status?.branch ?? 'Git'}</strong>
          {(snapshot?.status?.ahead ?? 0) > 0 && <span className="haw-git-ahead">↑{snapshot?.status?.ahead}</span>}
          {(snapshot?.status?.behind ?? 0) > 0 && <span className="haw-git-behind">↓{snapshot?.status?.behind}</span>}
        </div>
        <div className="haw-git-filter-group" role="group" aria-label="Timeline filter">
          <button type="button" data-active={filter === 'all'} aria-pressed={filter === 'all'} onClick={() => setFilter('all')}>
            All · {commits.length}
          </button>
          <button type="button" data-active={filter === 'merges'} aria-pressed={filter === 'merges'} onClick={() => setFilter('merges')}>
            <PhosphorIcon icon={GitMergeIcon} size={11} strokeWidth={1.8} />
            Merges
          </button>
        </div>
        <button className="haw-mini-btn" type="button" onClick={refresh} title="Refresh Git status and history">
          <PhosphorIcon icon={RefreshIcon} size={12} strokeWidth={1.8} />
          Refresh
        </button>
      </header>

      <div className="haw-scoped-git-body">
        {error && <p role="alert">{error}</p>}
        {!snapshot && !error && (
          <p role="status" className="haw-git-loading">
            <Loader /> Reading checkout
          </p>
        )}
        {snapshot && !snapshot.status && <p>No Git repository found for this checkout.</p>}
        {snapshot?.status && (
          <>
            {snapshot.files.length > 0 && (
              <section className="haw-git-section">
                <div className="haw-git-section-head">
                  <h3>Working tree · {snapshot.files.length}</h3>
                </div>
                <ul className="haw-git-changes-list">
                  {snapshot.files.map((file) => (
                    <ChangedPath key={file.path} root={root} file={file} onChange={refresh} />
                  ))}
                </ul>
              </section>
            )}

            <section className="haw-git-section haw-git-timeline-card">
              <div className="haw-git-timeline-head">
                <span className="haw-git-timeline-branch">
                  <PhosphorIcon icon={GitCommitIcon} size={12} strokeWidth={1.8} />
                  {snapshot.status.branch || 'HEAD'}
                </span>
                <span className="haw-git-timeline-count">
                  {visibleCommits.length} commit{visibleCommits.length === 1 ? '' : 's'}
                </span>
              </div>

              {snapshot.historyError && <p className="haw-git-error-note">Commit history is unavailable.</p>}

              <ol className="haw-git-subway-list">
                {visibleCommits.map((commit, index) => {
                  const isMerge = commit.parents.length > 1 || parseMergeSubject(commit.message) !== null;
                  const tagInfo = parseCommitMessage(commit.message);
                  const cleanSubject = tagInfo?.text ?? commit.message;
                  const color = laneStroke(commit.lane);
                  const cx = commit.lane * LANE_W + LANE_W / 2 + 2;
                  const cy = ROW_H / 2;

                  return (
                    <li
                      key={commit.hash}
                      className="haw-git-subway-row"
                      data-merge={isMerge || undefined}
                      data-head={index === 0 || undefined}
                    >
                      <div className="haw-git-rail-svg" style={{ width: svgWidth }} aria-hidden="true">
                        <svg width={svgWidth} height={ROW_H}>
                          {commit.incoming.map((hash, laneIdx) => {
                            if (!hash) return null;
                            const sx = laneIdx * LANE_W + LANE_W / 2 + 2;
                            const isTarget = hash === commit.hash;
                            const endX = isTarget ? cx : sx;
                            const d = `M ${sx} 0 C ${sx} ${cy * 0.55}, ${endX} ${cy * 0.55}, ${endX} ${cy}`;
                            return (
                              <path
                                key={`in-${laneIdx}`}
                                d={d}
                                fill="none"
                                stroke={laneStroke(laneIdx)}
                                strokeWidth={1.6}
                                strokeLinecap="round"
                                opacity={isTarget ? 0.9 : 0.35}
                              />
                            );
                          })}
                          {commit.outgoing.map((hash, laneIdx) => {
                            if (!hash) return null;
                            if (commit.incoming[laneIdx] === hash) {
                              const x = laneIdx * LANE_W + LANE_W / 2 + 2;
                              return (
                                <line
                                  key={`pass-${laneIdx}`}
                                  x1={x}
                                  y1={cy}
                                  x2={x}
                                  y2={ROW_H}
                                  stroke={laneStroke(laneIdx)}
                                  strokeWidth={1.6}
                                  strokeLinecap="round"
                                  opacity={0.35}
                                />
                              );
                            }
                            return null;
                          })}
                          {commit.parents.map((pHash, pi) => {
                            const outIdx = commit.outgoing.indexOf(pHash);
                            if (outIdx === -1) return null;
                            const endX = outIdx * LANE_W + LANE_W / 2 + 2;
                            const d = `M ${cx} ${cy} C ${cx} ${cy + (ROW_H - cy) * 0.5}, ${endX} ${cy + (ROW_H - cy) * 0.5}, ${endX} ${ROW_H}`;
                            return (
                              <path
                                key={`out-${pi}`}
                                d={d}
                                fill="none"
                                stroke={laneStroke(outIdx)}
                                strokeWidth={1.6}
                                strokeLinecap="round"
                                opacity={0.9}
                              />
                            );
                          })}
                          <circle
                            cx={cx}
                            cy={cy}
                            r={isMerge ? 5.2 : 3.4}
                            fill={isMerge ? 'var(--bg-surface)' : color}
                            stroke={color}
                            strokeWidth={isMerge ? 2 : 1.5}
                          />
                          {index === 0 && !isMerge && (
                            <circle cx={cx} cy={cy} r={6.5} fill="none" stroke={color} strokeWidth={1} opacity={0.38} />
                          )}
                        </svg>
                      </div>

                      <details className="haw-git-row-details">
                        <summary className="haw-git-row-summary">
                          <span className="haw-git-subject">{renderSubjectTokens(cleanSubject || commit.hash.slice(0, 8))}</span>
                          {tagInfo && (
                            <span className="haw-git-kind-pill" data-kind={tagInfo.tag}>
                              {tagInfo.tag}
                            </span>
                          )}
                          {commit.refs.slice(0, 2).map((refName) => (
                            <span key={refName} className="haw-git-ref-tag">
                              {refName.replace('HEAD -> ', '')}
                            </span>
                          ))}
                          <span className="haw-git-age">{commit.date}</span>
                        </summary>
                        <div className="haw-git-commit-meta">
                          <span className="haw-git-author">{commit.author}</span>
                          <button
                            type="button"
                            className="haw-git-copy-sha"
                            onClick={() => copyHash(commit.hash)}
                            title="Copy commit SHA"
                          >
                            <code>{commit.hash.slice(0, 7)}</code>
                            <PhosphorIcon
                              icon={copiedHash === commit.hash ? CheckmarkCircle02Icon : Copy01Icon}
                              size={11}
                              strokeWidth={1.8}
                            />
                          </button>
                          {(commit.insertions > 0 || commit.deletions > 0) && (
                            <span className="haw-git-stats">
                              <span className="haw-git-plus">+{commit.insertions}</span>
                              <span className="haw-git-minus">−{commit.deletions}</span>
                            </span>
                          )}
                          {isMerge && <span className="haw-git-merge-badge">Merge</span>}
                        </div>
                      </details>
                    </li>
                  );
                })}
              </ol>
            </section>
          </>
        )}
      </div>
    </section>
  );
}

/**
 * One changed file. Memoized: copying a SHA or toggling the merge filter
 * re-renders the timeline, and without this every row (and its diff) would
 * re-render for state that belongs to a different row.
 */
const ChangedPath = memo(function ChangedPath({ root, file, onChange }: { root: string; file: GitFileEntry; onChange: () => void }) {
  const [diff, setDiff] = useState<string[]>([]);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  // `<details>` fires onToggle on every open; the diff for this revision is
  // already in hand after the first one, so reopening must not re-run git.
  const loaded = useRef(false);
  const statusChar = file.x !== ' ' && file.x !== '?' ? file.x : file.y || 'M';
  const updateIndex = async (mutate: typeof gitStage) => {
    setBusy(true);
    try {
      await mutate(root, file.path);
      setError('');
      onChange();
      setDiff(await gitDiff(root, file.path));
      loaded.current = true;
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  };
  return (
    <li className="haw-git-change-item">
      <details
        onToggle={(event) => {
          if (!event.currentTarget.open || loaded.current) return;
          loaded.current = true;
          void gitDiff(root, file.path)
            .then((lines) => {
              setDiff(lines);
              setError('');
            })
            .catch((cause: unknown) => {
              loaded.current = false;
              setError(String(cause));
            });
        }}
      >
        <summary>
          <span className="haw-git-status-badge" data-status={statusChar}>
            {statusChar}
          </span>
          <span className="haw-git-change-path">{file.path}</span>
        </summary>
        <div className="haw-git-file-actions">
          <button className="haw-mini-btn" type="button" disabled={busy} onClick={() => void updateIndex(gitStage)}>
            Stage
          </button>
          <button
            className="haw-mini-btn"
            type="button"
            disabled={busy || !file.x.trim() || file.x === '?'}
            onClick={() => void updateIndex(gitUnstage)}
          >
            Unstage
          </button>
        </div>
        {error ? (
          <p role="alert">{error}</p>
        ) : (
          <div className="haw-git-diff-lines">
            {diff.map((line, idx) => (
              <div
                key={idx}
                className="haw-git-diff-line"
                data-kind={line.startsWith('+') && !line.startsWith('+++') ? 'add' : line.startsWith('-') && !line.startsWith('---') ? 'del' : line.startsWith('@@') ? 'hunk' : undefined}
              >
                {line}
              </div>
            ))}
          </div>
        )}
      </details>
    </li>
  );
});
