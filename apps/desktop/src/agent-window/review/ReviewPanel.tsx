import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  ArrowUpRightIcon as ArrowUpRight01Icon,
  XIcon as Cancel01Icon,
  ListChecksIcon as CheckListIcon,
  ChatCircleDotsIcon as CommentAdd01Icon,
  GitBranchIcon,
  ArrowClockwiseIcon as RefreshIcon,
} from '@phosphor-icons/react';
import { useAgentPrefs } from '../prefs';
import type { ConversationItem } from '../conversations/useConversations';
import { lineStat, snapshotStats } from './diff';
import { DiffBlock, type DiffLineDecoration } from '../../packages/markdown/DiffBlock';
import {
  diffDocuments,
  diffLineAnchor,
  diffStatusLetter,
  parseUnifiedDiff,
  type DiffLine,
} from '../../packages/markdown/diff';
import { getLanguage, highlightText, type HighlightedNode } from '../../components/chat-code-lezer';
import type { Language } from '@codemirror/language';
import type { ReviewComment, ReviewTab } from './types';
import CheckpointsPanel from './CheckpointsPanel';
import RunsPanel from './RunsPanel';
import DesignModePanel from './DesignModePanel';
import QualityPanel from './QualityPanel';
import {
  harnessReviewChecks,
  harnessThreadDiff,
  harnessThreadDiffFile,
  harnessThreadPrBody,
  harnessWorktreeAbortMerge,
  harnessWorktreeContinueMerge,
  harnessWorktreeMergeBack,
  type MergeBackResult,
  type ReviewChecks,
  type ThreadDiff,
  type ThreadDiffFile,
} from '../../lib/api/worktree';
import { harnessSnapshotSources, type SnapshotSource } from '../../lib/api/dap';
import { gitCommit, gitCreatePr, gitListPrs, gitPush, gitStageAll, gitStatus, gitPostPrReviewComments } from '../../lib/api/git';
import type { HostedReviewResult } from '../../lib/api/git';
import { githubActionsRuns, type GithubRun } from '../../lib/api/devops';
import { openUrl } from '@tauri-apps/plugin-opener';

export interface ReviewPanelProps {
  conversation: ConversationItem;
  worktree: string | null;
  onClose: () => void;
  onSendComments: (comments: ReviewComment[]) => void | Promise<void>;
  onOpenFile: (path: string) => void;
  /** Files the thread reports touching when no inline worktree diff exists. */
  fallbackFiles?: { path: string; action: string }[];
  /** Rendered inside the tabbed workspace pane: its own title and close
   *  control would duplicate the tab's. */
  embedded?: boolean;
}

const STATUS_COLOR: Record<ThreadDiffFile['status'], string> = {
  added: 'var(--success)',
  modified: 'var(--warning)',
  deleted: 'var(--error)',
  renamed: 'var(--info)',
  copied: 'var(--text-dim)',
};

const REVIEW_TAB_LABEL: Record<ReviewTab, string> = {
  changes: 'Changes',
  checkpoints: 'Checkpoints',
  runs: 'Runs',
  checks: 'Checks',
  pr: 'PR',
  design: 'Design',
  quality: 'Quality',
};

const REVIEW_TABS: ReviewTab[] = ['changes', 'quality'];

function snapshotStatus(source: SnapshotSource): ThreadDiffFile['status'] {
  if (source.original === null) return 'added';
  if (source.current === null) return 'deleted';
  return 'modified';
}

export default function ReviewPanel({
  conversation,
  worktree,
  onClose,
  onSendComments,
  onOpenFile,
  fallbackFiles = [],
  embedded = false,
}: ReviewPanelProps) {
  const [tab, setTab] = useState<ReviewTab>('changes');
  const [diff, setDiff] = useState<ThreadDiff | null>(null);
  const [diffError, setDiffError] = useState<string | null>(null);
  const [diffLoading, setDiffLoading] = useState(false);
  const [snapshots, setSnapshots] = useState<SnapshotSource[]>([]);
  const [snapshotBatches, setSnapshotBatches] = useState<SnapshotSource[][]>([]);
  const [snapshotsLoading, setSnapshotsLoading] = useState(false);
  const [snapshotsError, setSnapshotsError] = useState<string | null>(null);
  const [selected, setSelected] = useState<string | null>(null);
  const [patch, setPatch] = useState<string>('');
  const [patchError, setPatchError] = useState<string | null>(null);
  const [patchLoading, setPatchLoading] = useState(false);
  const [anchor, setAnchor] = useState<{ line: number; side: 'new' | 'old' } | null>(null);
  const [commentDraft, setCommentDraft] = useState('');
  const [sending, setSending] = useState(false);
  const [checks, setChecks] = useState<ReviewChecks | null>(null);
  const [checksElapsed, setChecksElapsed] = useState(0);
  const [checksLoading, setChecksLoading] = useState(false);
  const [checksProfile, setChecksProfile] = useState<'build' | 'test' | 'full'>('build');
  const [checksError, setChecksError] = useState<string | null>(null);
  const [baseBranch, setBaseBranch] = useState('main');
  const [title, setTitle] = useState(conversation.title || 'Haru thread');
  const [body, setBody] = useState('');
  const [commitMessage, setCommitMessage] = useState('');
  const [prBusy, setPrBusy] = useState(false);
  const [prNote, setPrNote] = useState<string | null>(null);
  const [prUrl, setPrUrl] = useState<string | null>(null);
  const [pushed, setPushed] = useState(false);
  const [runs, setRuns] = useState<GithubRun[]>([]);
  const [mergeStrategy, setMergeStrategy] = useState<'merge' | 'rebase'>('merge');
  const [mergeCleanup, setMergeCleanup] = useState(true);
  const [mergeDeleteBranch, setMergeDeleteBranch] = useState(true);
  const [mergeBusy, setMergeBusy] = useState(false);
  const [mergeResult, setMergeResult] = useState<MergeBackResult | null>(null);
  const [mergeError, setMergeError] = useState<string | null>(null);
  const [publishing, setPublishing] = useState(false);
  const [publishResult, setPublishResult] = useState<HostedReviewResult | null>(null);
  const [publishError, setPublishError] = useState<string | null>(null);
  const [bodyBusy, setBodyBusy] = useState(false);

  const allComments = useAgentPrefs((s) => s.reviewComments);
  const comments = useMemo(
    () => (allComments ?? {})[conversation.threadId] ?? [],
    [allComments, conversation.threadId],
  );
  const addReviewComment = useAgentPrefs((s) => s.addReviewComment);
  const removeReviewComment = useAgentPrefs((s) => s.removeReviewComment);
  const clearReviewComments = useAgentPrefs((s) => s.clearReviewComments);
  const markReviewCommentPublished = useAgentPrefs((s) => s.markReviewCommentPublished);
  const threadSessionKey = conversation.sessionIds.join('|');

  const refreshDiff = useCallback(async () => {
    if (!worktree) {
      setDiff(null);
      setDiffError('This thread ran in the project checkout. Showing the pre-write snapshot beside the current file.');
      setSnapshotsLoading(true);
      setSnapshotsError(null);
      try {
        const sessionIds = threadSessionKey ? threadSessionKey.split('|') : [conversation.sessionId];
        const extras = fallbackFiles.map((file) => file.path);
        const batches = await Promise.all(
          sessionIds.map((sessionId, index) =>
            harnessSnapshotSources(
              conversation.dir,
              sessionId,
              index === 0 ? extras : [],
            ),
          ),
        );
        const merged = new Map<string, SnapshotSource>();
        for (const batch of batches) {
          for (const source of batch) {
            if (!merged.has(source.path)) merged.set(source.path, source);
          }
        }
        setSnapshotBatches(batches);
        const sources = [...merged.values()].sort((a, b) => a.path.localeCompare(b.path));
        setSnapshots(sources);
        const first = sources[0]?.path ?? null;
        setSelected((current) =>
          current && sources.some((source) => source.path === current) ? current : first,
        );
      } catch (e) {
        setSnapshots([]);
        setSnapshotsError(e instanceof Error ? e.message : String(e));
      } finally {
        setSnapshotsLoading(false);
      }
      return;
    }
    setDiffLoading(true);
    setDiffError(null);
    try {
      const next = await harnessThreadDiff(conversation.threadId);
      setDiff(next);
      const first = next.files[0]?.path ?? null;
      setSelected((current) => (current && next.files.some((f) => f.path === current) ? current : first));
    } catch (e) {
      setDiffError(e instanceof Error ? e.message : String(e));
    } finally {
      setDiffLoading(false);
    }
  }, [conversation.dir, conversation.sessionId, conversation.threadId, fallbackFiles, threadSessionKey, worktree]);

  useEffect(() => {
    void refreshDiff();
  }, [refreshDiff]);

  useEffect(() => {
    let alive = true;
    void gitStatus(conversation.dir)
      .then((status) => {
        if (alive && status?.branch) setBaseBranch(status.branch);
      })
      .catch(() => {});
    void gitListPrs(worktree ?? conversation.dir)
      .then((prs) => {
        if (!alive) return;
        const existing = prs.find((pr) => pr.head_branch === (conversation.worktreeBranch ?? diff?.branch));
        if (existing) {
          setPrUrl(existing.url);
          setBody(existing.body);
          // An existing PR means the branch is already on the remote.
          setPushed(true);
        }
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [conversation.dir, worktree, conversation.worktreeBranch, diff?.branch]);

  useEffect(() => {
    if (!selected || !worktree) {
      setPatch('');
      setPatchError(null);
      return;
    }
    let alive = true;
    setPatchLoading(true);
    setPatchError(null);
    void harnessThreadDiffFile(conversation.threadId, selected)
      .then((res) => {
        if (alive) setPatch(res.patch);
      })
      .catch((e) => {
        if (alive) setPatchError(e instanceof Error ? e.message : String(e));
      })
      .finally(() => {
        if (alive) setPatchLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [conversation.threadId, selected, worktree]);

  const patchDiff = useMemo(() => parseUnifiedDiff(patch), [patch]);
  const snapshotFile = useMemo(
    () => snapshots.find((source) => source.path === selected) ?? null,
    [snapshots, selected],
  );
  const snapshotDiff = useMemo(
    () => (snapshotFile ? diffDocuments(snapshotFile.original ?? '', snapshotFile.current ?? '') : null),
    [snapshotFile],
  );
  // Syntax highlighting for the selected file, on demand: the windowed diff
  // renderer asks for a line's nodes only when it mounts that line, and the
  // WeakMap keeps the tokenization for the lifetime of the canonical line
  // object. Nothing here walks a 100k-line patch eagerly.
  const [parser, setParser] = useState<Language | null>(null);
  const highlightCache = useRef(new WeakMap<DiffLine, HighlightedNode[]>());
  useEffect(() => {
    highlightCache.current = new WeakMap();
  }, [parser]);
  useEffect(() => {
    const ext = selected ? (selected.split('.').pop() ?? '').toLowerCase() : '';
    let alive = true;
    void getLanguage(ext)
      .then((language) => {
        if (alive) setParser(language);
      })
      .catch(() => {
        if (alive) setParser(null);
      });
    return () => {
      alive = false;
    };
  }, [selected]);
  const highlightLine = useCallback(
    (line: DiffLine): HighlightedNode[] | null => {
      if (!parser || line.kind === 'meta') return null;
      const cached = highlightCache.current.get(line);
      if (cached) return cached;
      const nodes = highlightText(line.text, parser);
      highlightCache.current.set(line, nodes);
      return nodes;
    },
    [parser],
  );
  // Per-file line counts for the FILES list. Worktree diffs already carry
  // them; snapshot-only threads derive them from the before/after text.
  const fileStats = useMemo(() => {
    const map = new Map<string, { additions: number; deletions: number }>();
    if (diff) {
      for (const file of diff.files) map.set(file.path, { additions: file.additions, deletions: file.deletions });
      return map;
    }
    for (const source of snapshots) {
      if (source.binary || source.too_large) continue;
      map.set(source.path, lineStat(source.original, source.current));
    }
    if (snapshotBatches.length > 0) {
      const cumulative = snapshotStats(snapshotBatches);
      for (const [path, stat] of Object.entries(cumulative)) map.set(path, stat);
    }
    return map;
  }, [diff, snapshots, snapshotBatches]);
  const headBranch = diff?.branch ?? conversation.worktreeBranch ?? '';
  const changeCount = diff?.files.length ?? snapshots.length;
  const totalAdds = diff?.files.reduce((n, f) => n + f.additions, 0) ?? 0;
  const totalDels = diff?.files.reduce((n, f) => n + f.deletions, 0) ?? 0;
  const unpublished = useMemo(
    () => comments.filter((c) => !c.publishedAt),
    [comments],
  );

  const commentsByAnchor = useMemo(() => {
    const map = new Map<string, ReviewComment[]>();
    for (const comment of comments) {
      const key = `${comment.path}\0${comment.side}:${comment.line}`;
      const list = map.get(key);
      if (list) list.push(comment);
      else map.set(key, [comment]);
    }
    return map;
  }, [comments]);

  const removeComment = useCallback(
    (id: string) => removeReviewComment(conversation.threadId, id),
    [conversation.threadId, removeReviewComment],
  );

  const decoratePatchLine = useCallback(
    (line: DiffLine): DiffLineDecoration | null => {
      const target = diffLineAnchor(line);
      const nodes = highlightLine(line);
      const matching = target
        ? commentsByAnchor.get(`${selected}\0${target.side}:${target.line}`)
        : undefined;
      const selectedAnchor =
        !!target && !!anchor && anchor.line === target.line && anchor.side === target.side;
      if (!nodes && !matching?.length && !selectedAnchor && !target) return null;
      return {
        nodes: nodes ? <HighlightedNodes nodes={nodes} /> : undefined,
        selected: selectedAnchor,
        onClick: target
          ? () => {
              setAnchor(target);
              setCommentDraft('');
            }
          : undefined,
        after: matching?.length ? <InlineReviewNotes comments={matching} onRemove={removeComment} /> : undefined,
        title: target ? `Line ${target.line} (${target.side})` : undefined,
      };
    },
    [anchor, commentsByAnchor, highlightLine, removeComment, selected],
  );

  const decorateSnapshotLine = useCallback(
    (line: DiffLine): DiffLineDecoration | null => {
      const nodes = highlightLine(line);
      return nodes ? { nodes: <HighlightedNodes nodes={nodes} /> } : null;
    },
    [highlightLine],
  );

  const addComment = useCallback(() => {
    if (!selected || !anchor || !commentDraft.trim()) return;
    addReviewComment(conversation.threadId, {
      id: `rc-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 7)}`,
      path: selected,
      line: anchor.line,
      side: anchor.side,
      body: commentDraft.trim(),
      createdAt: Date.now(),
    });
    setCommentDraft('');
    setAnchor(null);
  }, [addReviewComment, anchor, commentDraft, conversation.threadId, selected]);

  const sendComments = useCallback(async () => {
    if (comments.length === 0) return;
    setSending(true);
    try {
      await onSendComments(comments);
      clearReviewComments(conversation.threadId);
    } finally {
      setSending(false);
    }
  }, [comments, onSendComments, clearReviewComments, conversation.threadId]);

  const publishComments = useCallback(async () => {
    if (!worktree || !headBranch || unpublished.length === 0) return;
    setPublishing(true);
    setPublishError(null);
    setPublishResult(null);
    try {
      const result = await gitPostPrReviewComments(
        worktree,
        headBranch,
        unpublished.map((c) => ({
          id: c.id,
          path: c.path,
          line: c.line,
          side: c.side,
          body: c.body,
        })),
      );
      setPublishResult(result);
      for (const posted of result.comments) {
        if (posted.ok) {
          markReviewCommentPublished(conversation.threadId, posted.local_id, posted.url);
        }
      }
      if (result.failed > 0) {
        const firstError = result.comments.find((c) => !c.ok)?.error;
        setPublishError(
          `${result.failed} note${result.failed === 1 ? '' : 's'} failed${firstError ? `: ${firstError}` : ''}`,
        );
      }
    } catch (e) {
      setPublishError(e instanceof Error ? e.message : String(e));
    } finally {
      setPublishing(false);
    }
  }, [
    conversation.threadId,
    headBranch,
    markReviewCommentPublished,
    unpublished,
    worktree,
  ]);

  const runChecks = useCallback(async () => {
    const started = performance.now();
    setChecksLoading(true);
    setChecksError(null);
    try {
      const result = await harnessReviewChecks(conversation.threadId, conversation.dir, checksProfile);
      setChecksElapsed(Math.round((performance.now() - started) / 1000));
      setChecks(result);
    } catch (e) {
      setChecksError(e instanceof Error ? e.message : String(e));
    } finally {
      setChecksLoading(false);
    }
  }, [checksProfile, conversation.threadId, conversation.dir]);

  const commit = useCallback(async () => {
    if (!worktree) return;
    setPrBusy(true);
    setPrNote(null);
    try {
      await gitStageAll(worktree);
      await gitCommit(worktree, commitMessage.trim() || title.trim() || `Haru: ${conversation.title}`);
      setPushed(false);
      setPrNote('Committed the worktree changes.');
      await refreshDiff();
    } catch (e) {
      setPrNote(e instanceof Error ? e.message : String(e));
    } finally {
      setPrBusy(false);
    }
  }, [commitMessage, conversation.title, refreshDiff, title, worktree]);

  const push = useCallback(async () => {
    if (!worktree || !headBranch) return;
    setPrBusy(true);
    setPrNote(null);
    try {
      await gitPush(worktree, 'origin', headBranch);
      setPushed(true);
      setPrNote(`Pushed ${headBranch} to origin.`);
    } catch (e) {
      setPrNote(e instanceof Error ? e.message : String(e));
    } finally {
      setPrBusy(false);
    }
  }, [headBranch, worktree]);

  const openPr = useCallback(async () => {
    if (!worktree || !headBranch || !baseBranch.trim()) return;
    setPrBusy(true);
    setPrNote(null);
    try {
      const url = await gitCreatePr(
        worktree,
        title.trim() || conversation.title,
        body.trim() || `Changes from Haru thread “${conversation.title}”.`,
        headBranch,
        baseBranch.trim(),
      );
      setPrUrl(url);
      setPrNote('Pull request opened.');
      void githubActionsRuns(worktree, 15)
        .then((list) => setRuns(list.filter((r) => r.branch === headBranch)))
        .catch(() => setRuns([]));
    } catch (e) {
      setPrNote(e instanceof Error ? e.message : String(e));
    } finally {
      setPrBusy(false);
    }
  }, [baseBranch, body, conversation.title, headBranch, title, worktree]);

  const refreshRuns = useCallback(() => {
    if (!worktree) return;
    void githubActionsRuns(worktree, 15)
      .then((list) => setRuns(list.filter((r) => r.branch === headBranch)))
      .catch((e) => setPrNote(e instanceof Error ? e.message : String(e)));
  }, [headBranch, worktree]);

  const mergeBack = useCallback(async () => {
    if (!worktree || !baseBranch.trim() || conversation.running) return;
    setMergeBusy(true);
    setMergeError(null);
    setMergeResult(null);
    try {
      const result = await harnessWorktreeMergeBack(
        conversation.threadId,
        baseBranch.trim(),
        mergeStrategy,
        mergeCleanup,
        mergeDeleteBranch,
      );
      setMergeResult(result);
      if (result.status === 'merged' && !result.worktree_removed) {
        await refreshDiff();
      }
    } catch (e) {
      setMergeError(e instanceof Error ? e.message : String(e));
    } finally {
      setMergeBusy(false);
    }
  }, [
    baseBranch,
    conversation.running,
    conversation.threadId,
    mergeCleanup,
    mergeDeleteBranch,
    mergeStrategy,
    refreshDiff,
    worktree,
  ]);

  const abortMerge = useCallback(async () => {
    setMergeBusy(true);
    setMergeError(null);
    try {
      await harnessWorktreeAbortMerge(conversation.threadId, mergeStrategy);
      setMergeResult(null);
      await refreshDiff();
    } catch (e) {
      setMergeError(e instanceof Error ? e.message : String(e));
    } finally {
      setMergeBusy(false);
    }
  }, [conversation.threadId, mergeStrategy, refreshDiff]);

  const continueMerge = useCallback(async () => {
    if (!worktree || !baseBranch.trim()) return;
    setMergeBusy(true);
    setMergeError(null);
    try {
      const result = await harnessWorktreeContinueMerge(
        conversation.threadId,
        baseBranch.trim(),
        mergeStrategy,
        mergeCleanup,
        mergeDeleteBranch,
      );
      setMergeResult(result);
      if (result.status === 'merged' && !result.worktree_removed) {
        await refreshDiff();
      }
    } catch (e) {
      setMergeError(e instanceof Error ? e.message : String(e));
    } finally {
      setMergeBusy(false);
    }
  }, [
    baseBranch,
    conversation.threadId,
    mergeCleanup,
    mergeDeleteBranch,
    mergeStrategy,
    refreshDiff,
    worktree,
  ]);

  const generateBody = useCallback(async () => {
    if (!worktree) {
      setPrNote('This thread has no isolated worktree to describe.');
      return;
    }
    setBodyBusy(true);
    setPrNote(null);
    try {
      const generated = await harnessThreadPrBody(conversation.threadId, conversation.title);
      const notes = comments.map((c) => `- \`${c.path}:${c.line}\`: ${c.body}`).join('\n');
      setBody(
        [generated.body, notes ? `## Review notes\n${notes}` : '']
          .filter(Boolean)
          .join('\n\n'),
      );
      setPrNote(
        `Generated from ${generated.file_count} file${generated.file_count === 1 ? '' : 's'}` +
          ` and ${generated.commit_count} commit${generated.commit_count === 1 ? '' : 's'}.`,
      );
    } catch (e) {
      setPrNote(e instanceof Error ? e.message : String(e));
    } finally {
      setBodyBusy(false);
    }
  }, [comments, conversation.threadId, conversation.title, worktree]);

  const tabsNav = (
    <nav
      className={`haw-review-tabs${embedded ? ' haw-review-tabs-inline' : ''}`}
      aria-label="Review sections"
    >
      {REVIEW_TABS.map((id) => (
        <button
          key={id}
          type="button"
          className={tab === id ? 'haw-active' : undefined}
          aria-pressed={tab === id}
          onClick={() => setTab(id)}
        >
          {REVIEW_TAB_LABEL[id]}
          {id === 'changes' && changeCount > 0 && (
            <span className="haw-review-tab-count">{changeCount}</span>
          )}
        </button>
      ))}
    </nav>
  );

  const branchBadge = headBranch && (
    <span className="haw-review-branch" title={worktree ?? undefined}>
      <PhosphorIcon icon={GitBranchIcon} size={15} strokeWidth={1.7} color="currentColor" />
      {headBranch}
    </span>
  );

  const diffStat = diff && (
    <span className="haw-review-stat">
      {diff.files.length} files · <span style={{ color: 'var(--success)' }}>+{totalAdds}</span>{' '}
      <span style={{ color: 'var(--error)' }}>−{totalDels}</span>
    </span>
  );

  const refreshButton = (
    <button type="button" className="haw-icon-btn" title="Refresh changes" onClick={() => void refreshDiff()}>
      <PhosphorIcon icon={RefreshIcon} size={18} strokeWidth={1.8} color="currentColor" />
    </button>
  );

  return (
    <div className="haw-review" role="region" aria-label="Thread review">
      {embedded ? (
        <header className="haw-review-head haw-review-head-inline">
          {tabsNav}
          <div className="haw-review-head-actions">
            {branchBadge}
            {diffStat}
            {refreshButton}
          </div>
        </header>
      ) : (
        <>
          <header className="haw-review-head">
            <div className="haw-review-heading">
              <span className="haw-review-title">Review</span>
              {branchBadge}
              {diffStat}
            </div>
            <div className="haw-review-head-actions">
              {refreshButton}
              <button type="button" className="haw-icon-btn" title="Close review" onClick={onClose}>
                <PhosphorIcon icon={Cancel01Icon} size={18} strokeWidth={1.8} color="currentColor" />
              </button>
            </div>
          </header>
          {tabsNav}
        </>
      )}

      {tab === 'changes' && diffError && (
        <div className="haw-review-changes">
          <aside className="haw-review-files">
            <div className="haw-review-files-head">
              <span>Files</span>
              <span className="haw-review-files-count">{snapshots.length || fallbackFiles.length}</span>
            </div>
            {snapshotsLoading && <div className="haw-review-muted">Loading snapshots…</div>}
            {snapshotsError && <div className="haw-review-muted" style={{ color: 'var(--error)' }}>{snapshotsError}</div>}
            {!snapshotsLoading && !snapshotsError && snapshots.length === 0 && (
              <div className="haw-review-muted">No file snapshots in this thread.</div>
            )}
            {snapshots.map((source) => {
              const status = snapshotStatus(source);
              return (
                <button
                  key={source.path}
                  type="button"
                  className={`haw-review-file${selected === source.path ? ' haw-selected' : ''}`}
                  onClick={() => setSelected(source.path)}
                  title={source.path}
                >
                  <span className="haw-review-file-status" style={{ color: STATUS_COLOR[status] }}>
                    {diffStatusLetter(status)}
                  </span>
                  <span className="haw-review-file-path">{source.path}</span>
                  {fileStats.get(source.path) && (
                    <span className="haw-review-file-stat">
                      <span style={{ color: 'var(--success)' }}>+{fileStats.get(source.path)!.additions}</span>{' '}
                      <span style={{ color: 'var(--error)' }}>−{fileStats.get(source.path)!.deletions}</span>
                    </span>
                  )}
                </button>
              );
            })}
          </aside>

          <section className="haw-review-diff">
            {!selected && <div className="haw-review-muted">Pick a file to see the pre-write snapshot beside the current file.</div>}
            {selected && snapshotFile && (
              <>
                <div className="haw-review-diff-head">
                  <button
                    type="button"
                    className="haw-mini-btn"
                    onClick={() => onOpenFile(selected)}
                    aria-label={`Open ${selected}`}
                  >
                    Open file
                  </button>
                </div>
                {snapshotFile.binary || snapshotFile.too_large ? (
                  <div className="haw-review-muted" style={{ padding: '0.75rem' }}>
                    {snapshotFile.binary ? 'Binary file — no inline diff.' : 'File is too large for an inline diff.'}
                  </div>
                ) : snapshotDiff ? (
                  <DiffBlock
                    diff={snapshotDiff}
                    path={selected}
                    maxHeight={null}
                    wrapLines={false}
                    decorateLine={decorateSnapshotLine}
                  />
                ) : null}
                <p className="haw-review-fallback-note">{diffError}</p>
              </>
            )}
          </section>
        </div>
      )}

      {tab === 'changes' && !diffError && (
        <div className="haw-review-changes">
          <aside className="haw-review-files">
            <div className="haw-review-files-head">
              <span>Files</span>
              {diff && <span className="haw-review-files-count">{diff.files.length}</span>}
            </div>
            {diffLoading && <div className="haw-review-muted">Loading changes…</div>}
            {!diffLoading && diff?.files.length === 0 && (
              <div className="haw-review-muted">No changes against the base commit yet.</div>
            )}
            {diff?.files.map((file) => {
              const count = comments.filter((c) => c.path === file.path).length;
              return (
                <button
                  key={file.path}
                  type="button"
                  className={`haw-review-file${selected === file.path ? ' haw-selected' : ''}`}
                  onClick={() => {
                    setSelected(file.path);
                    setAnchor(null);
                    setCommentDraft('');
                  }}
                  title={file.path}
                >
                  <span className="haw-review-file-status" style={{ color: STATUS_COLOR[file.status] }}>
                    {diffStatusLetter(file.status)}
                  </span>
                  <span className="haw-review-file-path">{file.path}</span>
                  {count > 0 && <span className="haw-review-file-comments">{count}</span>}
                  <span className="haw-review-file-stat">
                    +{file.additions} −{file.deletions}
                  </span>
                </button>
              );
            })}
            {diff?.truncated && <div className="haw-review-muted">Large diff — showing the first 300 files.</div>}
          </aside>

          <section className="haw-review-diff">
            {!selected && <div className="haw-review-muted">Pick a changed file to read its diff.</div>}
            {selected && (
              <>
                <div className="haw-review-diff-head">
                  <button
                    type="button"
                    className="haw-review-open"
                    onClick={() => onOpenFile(selected)}
                    aria-label={`Open ${selected}`}
                    title={`Open ${selected}`}
                  >
                    Open file
                    <PhosphorIcon icon={ArrowUpRight01Icon} size={14} strokeWidth={1.8} color="currentColor" />
                  </button>
                  {patchLoading && <span className="haw-review-muted">Loading patch…</span>}
                  {patchError && <span style={{ color: 'var(--error)' }}>{patchError}</span>}
                </div>
                <DiffBlock
                  diff={patchDiff}
                  path={selected}
                  maxHeight={null}
                  wrapLines={false}
                  decorateLine={decoratePatchLine}
                />

                {anchor && (
                  <div className="haw-review-comment-box">
                    <span className="haw-review-comment-anchor">
                      {selected}:{anchor.line} ({anchor.side})
                    </span>
                    <textarea
                      value={commentDraft}
                      onChange={(e) => setCommentDraft(e.target.value)}
                      placeholder="What should change here?"
                      rows={3}
                      autoFocus
                      onKeyDown={(e) => {
                        if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) {
                          e.preventDefault();
                          addComment();
                        }
                        if (e.key === 'Escape') setAnchor(null);
                      }}
                    />
                    <div className="haw-review-comment-actions">
                      <button type="button" className="haw-mini-btn" onClick={() => setAnchor(null)}>
                        Cancel
                      </button>
                      <button type="button" className="haw-mini-btn haw-primary" onClick={addComment} disabled={!commentDraft.trim()}>
                        Add comment
                      </button>
                    </div>
                  </div>
                )}
              </>
            )}
          </section>

          <footer className="haw-review-comments">
            <div className="haw-review-comments-head">
              <span>
                <PhosphorIcon icon={CommentAdd01Icon} size={12} strokeWidth={1.7} color="currentColor" /> Review notes
              </span>
              <span>{comments.length}</span>
            </div>
            {comments.length === 0 && <div className="haw-review-muted">Click a diff line to leave a note.</div>}
            {comments.map((comment) => (
              <div key={comment.id} className="haw-review-note">
                <div className="haw-review-note-meta">
                  <span>
                    {comment.path}:{comment.line}
                    {comment.publishedAt && (
                      <span
                        className="haw-review-note-published"
                        title={comment.publishedUrl ?? 'Published to the pull request'}
                      >
                        posted
                      </span>
                    )}
                  </span>
                  <button
                    type="button"
                    className="haw-review-note-remove"
                    onClick={() => removeReviewComment(conversation.threadId, comment.id)}
                    aria-label="Remove review note"
                  >
                    ×
                  </button>
                </div>
                <div className="haw-review-note-body">{comment.body}</div>
              </div>
            ))}
            <button
              type="button"
              className="haw-review-send"
              disabled={comments.length === 0 || sending}
              onClick={() => void sendComments()}
            >
              {sending ? 'Sending…' : `Send ${comments.length || ''} note${comments.length === 1 ? '' : 's'} to agent`}
            </button>
            <button
              type="button"
              className="haw-review-publish"
              disabled={unpublished.length === 0 || publishing || !worktree || !headBranch}
              onClick={() => void publishComments()}
              title={
                !worktree
                  ? 'This thread has no worktree'
                  : !headBranch
                    ? 'No branch resolved'
                    : 'Publish unpublished notes to the open PR/MR'
              }
            >
              {publishing
                ? 'Publishing…'
                : `Publish ${unpublished.length || ''} note${unpublished.length === 1 ? '' : 's'} to PR`}
            </button>
            {publishError && <div className="haw-review-publish-status error">{publishError}</div>}
            {publishResult && (
              <div className="haw-review-publish-status">
                {publishResult.provider === 'gitlab' ? 'MR' : 'PR'} #{publishResult.pr_number}:{' '}
                {publishResult.posted} posted
                {publishResult.failed > 0 ? `, ${publishResult.failed} failed` : ''}
              </div>
            )}
          </footer>
        </div>
      )}

      {tab === 'checkpoints' && (
        <CheckpointsPanel
          conversation={conversation}
          worktree={worktree}
          onRestored={refreshDiff}
        />
      )}

      {tab === 'runs' && <RunsPanel conversation={conversation} />}

      {tab === 'design' && <DesignModePanel />}

      {tab === 'quality' && (
        <QualityPanel
          projectDir={worktree ?? conversation.dir}
          baselineDir={conversation.dir}
          scopeLabel={worktree ?? conversation.dir}
        />
      )}

      {tab === 'checks' && (
        <div className="haw-review-tab-body">
          <div className="haw-review-check-controls">
            <label>
              Profile
              <select value={checksProfile} onChange={(e) => setChecksProfile(e.target.value as 'build' | 'test' | 'full')}>
                <option value="build">Build / typecheck</option>
                <option value="test">Tests</option>
                <option value="full">Full suite</option>
              </select>
            </label>
            <button type="button" className="haw-mini-btn haw-primary" onClick={() => void runChecks()} disabled={checksLoading}>
              <PhosphorIcon icon={CheckListIcon} size={12} strokeWidth={1.8} color="currentColor" />
              {checksLoading ? 'Running…' : 'Run checks'}
            </button>
          </div>
          {checksError && <div className="haw-review-empty" style={{ color: 'var(--error)' }}>{checksError}</div>}
          {!checks && !checksLoading && !checksError && (
            <div className="haw-review-muted">Run the repository checks in this thread’s checkout.</div>
          )}
          {checks && (
            <div className="haw-review-check-result">
              <div className={`haw-review-check-status${checks.success ? ' ok' : ' fail'}`}>
                {checks.success ? 'Checks passed' : `${checks.errors.length} error${checks.errors.length === 1 ? '' : 's'}`}
                {' · '}{checksElapsed}s
              </div>
              {[...checks.errors, ...checks.warnings].slice(0, 80).map((d, i) => (
                <div key={`${d.source}:${d.file ?? ''}:${d.line ?? 0}:${i}`} className="haw-review-diag">
                  <span className="haw-review-diag-source">{d.source}</span>
                  <span className="haw-review-diag-loc">
                    {d.file ? `${d.file}${d.line ? `:${d.line}` : ''}` : 'project'}
                  </span>
                  <span className="haw-review-diag-message">{d.message}</span>
                </div>
              ))}
              {checks.raw_output && (
                <details className="haw-review-raw">
                  <summary>Raw output</summary>
                  <pre>{checks.raw_output.slice(-20_000)}</pre>
                </details>
              )}
            </div>
          )}
        </div>
      )}

      {tab === 'pr' && (
        <div className="haw-review-tab-body">
          {!worktree && <div className="haw-review-empty">This thread has no isolated worktree to publish.</div>}
          {worktree && (
            <>
              <div className="haw-review-pr-grid">
                <label>
                  Title
                  <input value={title} onChange={(e) => setTitle(e.target.value)} />
                </label>
                <label>
                  Base branch
                  <input value={baseBranch} onChange={(e) => setBaseBranch(e.target.value)} />
                </label>
                <label className="haw-review-wide">
                  Commit message
                  <input
                    value={commitMessage}
                    onChange={(e) => setCommitMessage(e.target.value)}
                    placeholder={`Haru: ${conversation.title}`}
                  />
                </label>
                <label className="haw-review-wide">
                  Pull request body
                  <textarea value={body} onChange={(e) => setBody(e.target.value)} rows={4} />
                  <button
                    type="button"
                    className="haw-review-inline-action"
                    onClick={() => void generateBody()}
                    disabled={bodyBusy || !worktree}
                  >
                    {bodyBusy ? 'Generating…' : 'Generate from full diff'}
                  </button>
                </label>
              </div>
              <div className="haw-review-pr-actions">
                <button type="button" className="haw-mini-btn" onClick={() => void commit()} disabled={prBusy}>
                  Commit changes
                </button>
                <button type="button" className="haw-mini-btn" onClick={() => void push()} disabled={prBusy || !headBranch}>
                  Push {headBranch || 'branch'}
                </button>
                <button
                  type="button"
                  className="haw-mini-btn haw-primary"
                  onClick={() => void openPr()}
                  disabled={prBusy || !pushed || !headBranch}
                  title={pushed ? 'Open the pull request' : 'Push the branch first'}
                >
                  Open pull request
                </button>
              </div>
              {prNote && <div className="haw-review-pr-note">{prNote}</div>}
              <div className="haw-review-muted">
                Pull requests use the repository remote and <code>GITHUB_TOKEN</code>/<code>GH_TOKEN</code>.
              </div>
              {prUrl && (
                <button
                  type="button"
                  className="haw-review-pr-link"
                  onClick={() => void openUrl(prUrl)}
                >
                  {prUrl} <PhosphorIcon icon={ArrowUpRight01Icon} size={14} strokeWidth={1.8} color="currentColor" />
                </button>
              )}

              <div className="haw-review-merge">
                <div className="haw-review-comments-head">
                  <span>Merge back</span>
                  <span className="haw-review-muted">Thread branch → {baseBranch || 'base'}</span>
                </div>
                <div className="haw-review-merge-controls">
                  <label>
                    Strategy
                    <select
                      value={mergeStrategy}
                      onChange={(e) => setMergeStrategy(e.target.value as 'merge' | 'rebase')}
                      disabled={mergeResult?.status === 'conflicted'}
                    >
                      <option value="merge">merge --no-ff</option>
                      <option value="rebase">rebase then fast-forward</option>
                    </select>
                  </label>
                  <label className="haw-review-check">
                    <input
                      type="checkbox"
                      checked={mergeCleanup}
                      onChange={(e) => setMergeCleanup(e.target.checked)}
                    />
                    Remove clean worktree
                  </label>
                  <label className="haw-review-check">
                    <input
                      type="checkbox"
                      checked={mergeDeleteBranch}
                      onChange={(e) => setMergeDeleteBranch(e.target.checked)}
                    />
                    Delete merged branch
                  </label>
                  <button
                    type="button"
                    className="haw-mini-btn haw-primary"
                    onClick={() => void mergeBack()}
                    disabled={
                      mergeBusy ||
                      !worktree ||
                      conversation.running ||
                      !baseBranch.trim() ||
                      mergeResult?.status === 'merged'
                    }
                    title={conversation.running ? 'Stop the run before merging' : 'Merge the thread branch into base'}
                  >
                    {mergeBusy ? 'Merging…' : `Merge into ${baseBranch || 'base'}`}
                  </button>
                </div>
                {mergeError && <div className="haw-review-pr-note" style={{ color: 'var(--error)' }}>{mergeError}</div>}
                {mergeResult?.status === 'merged' && (
                  <div className="haw-review-merge-ok">
                    <span>
                      Merged {mergeResult.branch} into {mergeResult.base_branch}.
                      {mergeResult.worktree_removed ? ' Worktree removed.' : ' Worktree kept.'}
                      {mergeResult.branch_deleted ? ' Branch deleted.' : ' Branch kept.'}
                    </span>
                    {mergeResult.head && (
                      <span className="haw-review-muted">HEAD {mergeResult.head.slice(0, 8)}</span>
                    )}
                    {mergeResult.warning && (
                      <span className="haw-review-pr-note">{mergeResult.warning}</span>
                    )}
                  </div>
                )}
                {mergeResult?.status === 'conflicted' && (
                  <div className="haw-review-conflicts">
                    <div className="haw-review-conflict-title">
                      Conflicts in the {mergeResult.conflict_location ?? 'checkout'} — branch and worktree preserved
                    </div>
                    {mergeResult.conflicts.map((c) => (
                      <div key={c.path} className="haw-review-conflict-file">
                        <span>{c.path}</span>
                        <span>{c.regions} region{c.regions === 1 ? '' : 's'}</span>
                      </div>
                    ))}
                    <div className="haw-review-merge-controls">
                      <button
                        type="button"
                        className="haw-mini-btn haw-primary"
                        onClick={() => void continueMerge()}
                        disabled={mergeBusy || !baseBranch.trim()}
                        title="Stage your resolutions, then continue the merge/rebase"
                      >
                        {mergeBusy ? 'Continuing…' : 'Continue merge'}
                      </button>
                      <button
                        type="button"
                        className="haw-mini-btn haw-danger"
                        onClick={() => void abortMerge()}
                        disabled={mergeBusy}
                      >
                        Abort merge
                      </button>
                      <span className="haw-review-muted">
                        Resolve and stage in the IDE, then continue.
                      </span>
                    </div>
                    {mergeResult.warning && <div className="haw-review-muted">{mergeResult.warning}</div>}
                  </div>
                )}
              </div>

              <div className="haw-review-runs">
                <div className="haw-review-comments-head">
                  <span>Checks on {headBranch || 'this branch'}</span>
                  <button type="button" className="haw-icon-btn" title="Refresh checks" onClick={refreshRuns}>
                    <PhosphorIcon icon={RefreshIcon} size={12} strokeWidth={1.8} color="currentColor" />
                  </button>
                </div>
                {runs.length === 0 && <div className="haw-review-muted">No Actions runs found for this branch yet.</div>}
                {runs.map((run) => (
                  <button
                    key={run.id}
                    type="button"
                    className="haw-review-run"
                    onClick={() => void openUrl(run.htmlUrl)}
                  >
                    <span className={`haw-review-run-dot ${run.conclusion ?? run.status}`} />
                    <span className="haw-review-run-name">{run.name}</span>
                    <span className="haw-review-run-meta">{run.conclusion ?? run.status}</span>
                  </button>
                ))}
              </div>
            </>
          )}
        </div>
      )}
    </div>
  );
}

function HighlightedNodes({ nodes }: { nodes: HighlightedNode[] }) {
  return (
    <>
      {nodes.map((node, index) =>
        node.kind === 'text' ? (
          <span key={index} className={node.cls}>
            {node.value}
          </span>
        ) : null,
      )}
    </>
  );
}

function InlineReviewNotes({
  comments,
  onRemove,
}: {
  comments: ReviewComment[];
  onRemove: (id: string) => void;
}) {
  return (
    <>
      {comments.map((comment) => (
        <div key={comment.id} className="haw-review-inline-note">
          <span>{comment.body}</span>
          <button type="button" onClick={() => onRemove(comment.id)} aria-label="Remove note">
            ×
          </button>
        </div>
      ))}
    </>
  );
}
