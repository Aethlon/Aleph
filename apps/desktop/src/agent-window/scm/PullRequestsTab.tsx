import { PrMarkdown } from '@aleph/ui/PrMarkdown';
import { GitHubAvatar } from '../../../../../packages/aleph-ui/GitHubAvatar';
import type { KeyboardEvent } from 'react';
import { Fragment, useCallback, useEffect, useMemo, useRef, useState, createContext, useContext } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  WarningCircleIcon as Alert02Icon,
  XIcon as Cancel01Icon,
  CheckCircleIcon as CheckmarkCircle01Icon,
  ClockIcon as Clock01Icon,
  ChatCircleIcon as Comment01Icon,
  CaretRightIcon as ChevronRightIcon,
  CaretDownIcon as ChevronDownIcon,
  CaretUpIcon as ChevronUpIcon,
  GitBranchIcon,
  GitMergeIcon,
  GitPullRequestIcon,
  ArrowSquareOutIcon as LinkSquare02Icon,
  ArrowClockwiseIcon as RefreshIcon,
} from '@phosphor-icons/react';
import { openExternalUrl } from '../../lib/api/system';
import {
  scmBranches,
  scmCommentPullRequest,
  scmCreatePullRequest,
  scmGetPullRequest,
  scmMergeProof,
  scmMergePullRequest,
  type MergeProof,
  type ScmPrChangedFile,
  type ScmPrComment,
  type ScmPullRequestDetail,
} from '../../lib/api/scm';
import { useScmStore } from './scmStore';
import { ScmConfirmDialog, type ScmConfirmRequest } from './ConfirmModal';
import { ReviewComposer, type ReviewComposerMode } from './ReviewComposer';
import { PrFileNavigator, usePrFileShortcuts } from './PrFileNavigator';

interface PullRequestsTabProps {
  repoPath: string;
  prNumber: number;
  onStatusMessage: (msg: string, tone?: 'info' | 'error' | 'success') => void;
}

const AvatarContext = createContext<Record<string, string> | undefined>(undefined);

function AuthorAvatar({ login }: { login: string }) {
  const avatars = useContext(AvatarContext);
  return <GitHubAvatar login={login} url={avatars?.[login.toLowerCase()]} className="haru-scm-avatar-sm" />;
}

function reviewDecisionMeta(decision: string) {
  if (decision === 'approved') return { label: 'Approved', tone: 'success' };
  if (decision === 'changes_requested') return { label: 'Changes requested', tone: 'error' };
  if (decision === 'review_required') return { label: 'Review required', tone: 'warning' };
  return { label: 'No reviews yet', tone: 'muted' };
}

function reviewStateTone(state: string) {
  const normalized = state.toLowerCase();
  if (normalized.includes('approve')) return 'success';
  if (normalized.includes('change')) return 'error';
  if (normalized.includes('comment')) return 'muted';
  return 'warning';
}

type ParsedDiffLine = {
  kind: 'meta' | 'hunk' | 'add' | 'del' | 'ctx';
  text: string;
  oldLine: number | null;
  newLine: number | null;
};

function parsePatch(patch: string): ParsedDiffLine[] {
  const out: ParsedDiffLine[] = [];
  if (!patch) return out;
  let oldNum = 0;
  let newNum = 0;
  for (const raw of patch.split('\n')) {
    if (raw.startsWith('+++') || raw.startsWith('---') || raw.startsWith('diff ') || raw.startsWith('index ')) {
      out.push({ kind: 'meta', text: raw, oldLine: null, newLine: null });
      continue;
    }
    const hunk = raw.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@(.*)$/);
    if (hunk) {
      oldNum = Number.parseInt(hunk[1], 10);
      newNum = Number.parseInt(hunk[2], 10);
      out.push({ kind: 'hunk', text: raw, oldLine: null, newLine: null });
      continue;
    }
    if (raw.startsWith('\\')) {
      out.push({ kind: 'meta', text: raw, oldLine: null, newLine: null });
      continue;
    }
    if (raw.startsWith('+')) {
      out.push({ kind: 'add', text: raw.slice(1), oldLine: null, newLine: newNum });
      newNum += 1;
      continue;
    }
    if (raw.startsWith('-')) {
      out.push({ kind: 'del', text: raw.slice(1), oldLine: oldNum, newLine: null });
      oldNum += 1;
      continue;
    }
    out.push({
      kind: 'ctx',
      text: raw.startsWith(' ') ? raw.slice(1) : raw,
      oldLine: oldNum || null,
      newLine: newNum || null,
    });
    if (oldNum) oldNum += 1;
    if (newNum) newNum += 1;
  }
  return out;
}

function formatTimestamp(value: string | null | undefined) {
  if (!value) return '';
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return date.toLocaleString(undefined, {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

const RepositoryContext = createContext({ repo: '', refName: '' });

function MarkdownText({ text }: { text: string }) {
  const repository = useContext(RepositoryContext);
  return (
    <div className="haru-scm-md">
      <PrMarkdown body={text} {...repository} openExternal={(url) => void openExternalUrl(url)} />
    </div>
  );
}

function InlineCommentRow({ comment }: { comment: ScmPrComment }) {
  return (
    <div className="haru-scm-inline-comment">
      <AuthorAvatar login={comment.author} />
      <div className="haru-scm-timeline-content">
        <div className="haru-scm-timeline-head">
          <strong>{comment.author}</strong>
          <span className="haru-scm-kind-tag">inline</span>
          {comment.line ? <span className="haru-scm-sha">line {comment.line}</span> : null}
          <span className="haru-scm-timeline-time" title={comment.createdAt}>
            {formatTimestamp(comment.createdAt)}
          </span>
        </div>
        <TimelineBody text={comment.body} />
      </div>
    </div>
  );
}

function FileDiffCard({
  file,
  comments,
  repoPath,
  prNumber,
  headSha,
  onPosted,
  onStatusMessage,
  viewed: viewedProp,
  onViewedChange,
  collapsed: collapsedProp,
  onCollapsedChange,
  selected = false,
  cardRef,
}: {
  file: ScmPrChangedFile;
  comments: ScmPrComment[];
  repoPath: string;
  prNumber: number;
  headSha: string | null;
  onPosted: () => void;
  onStatusMessage: (msg: string, tone?: 'info' | 'error' | 'success') => void;
  viewed?: boolean;
  onViewedChange?: (viewed: boolean) => void;
  collapsed?: boolean;
  onCollapsedChange?: (collapsed: boolean) => void;
  selected?: boolean;
  cardRef?: (node: HTMLDivElement | null) => void;
}) {
  const [localCollapsed, setLocalCollapsed] = useState(false);
  const [localViewed, setLocalViewed] = useState(false);
  const collapsed = collapsedProp ?? localCollapsed;
  const viewed = viewedProp ?? localViewed;
  const setCollapsedValue = (next: boolean) => {
    if (onCollapsedChange) onCollapsedChange(next);
    else setLocalCollapsed(next);
  };
  const setViewedValue = (next: boolean) => {
    if (onViewedChange) onViewedChange(next);
    else setLocalViewed(next);
  };
  const [targetLine, setTargetLine] = useState<number | null>(null);
  const [draft, setDraft] = useState('');
  const [posting, setPosting] = useState(false);

  const lines = useMemo(() => parsePatch(file.patch), [file.patch]);
  const fileComments = useMemo(
    () => comments.filter((comment) => comment.path === file.path),
    [comments, file.path],
  );
  const inlineByLine = useMemo(() => {
    const map = new Map<number, ScmPrComment[]>();
    for (const comment of fileComments) {
      if (comment.line == null) continue;
      const list = map.get(comment.line) ?? [];
      list.push(comment);
      map.set(comment.line, list);
    }
    return map;
  }, [fileComments]);
  const renderedLines = useMemo(
    () => new Set(lines.map((line) => line.newLine).filter((n): n is number => n != null)),
    [lines],
  );
  const orphanComments = fileComments.filter(
    (comment) => comment.line == null || !renderedLines.has(comment.line),
  );

  const postInline = async (line: number) => {
    if (!draft.trim() || posting) return;
    setPosting(true);
    try {
      await scmCommentPullRequest({
        repoPath,
        number: prNumber,
        body: draft.trim(),
        path: file.path,
        line,
        side: 'RIGHT',
        commitSha: headSha ?? undefined,
      });
      setDraft('');
      setTargetLine(null);
      onPosted();
      onStatusMessage(`Posted inline comment on ${file.path}:${line}`, 'success');
    } catch (e) {
      onStatusMessage(e instanceof Error ? e.message : String(e), 'error');
    } finally {
      setPosting(false);
    }
  };

  return (
    <div
      ref={cardRef}
      className={`haru-scm-file-card${selected ? ' haru-pr-file-card-selected' : ''}`}
    >
      <div className="haru-scm-file-card-head">
        <button
          type="button"
          className="haru-scm-icon-btn haru-scm-icon-btn-xs"
          aria-label={collapsed ? `Expand ${file.path}` : `Collapse ${file.path}`}
          aria-expanded={!collapsed}
          onClick={() => setCollapsedValue(!collapsed)}
        >
          <PhosphorIcon
            icon={collapsed ? ChevronRightIcon : ChevronDownIcon}
            size={12}
            strokeWidth={1.8}
            color="currentColor"
          />
        </button>
        <span className="haru-scm-file-status">{file.status}</span>
        <span className="haru-scm-file-path" title={file.path}>
          {file.path}
        </span>
        {fileComments.length > 0 && (
          <span className="haru-scm-kind-tag">{fileComments.length} comments</span>
        )}
        <span className="haru-scm-pr-stat">
          <span className="add">+{file.additions}</span>
          <span className="del">−{file.deletions}</span>
        </span>
        <label className="haru-scm-viewed-toggle">
          <input
            type="checkbox"
            checked={viewed}
            onChange={(e) => setViewedValue(e.target.checked)}
          />
          Viewed
        </label>
      </div>
      {!collapsed && (
        <div className="haru-scm-diff">
          {lines.length === 0 && (
            <div className="haru-scm-empty-inline">No unified patch text returned by provider.</div>
          )}
          {lines.map((line, idx) => {
            const lineComments = line.newLine != null ? inlineByLine.get(line.newLine) ?? [] : [];
            const canComment = line.newLine != null && (line.kind === 'add' || line.kind === 'ctx');
            const isSelected = line.newLine != null && targetLine === line.newLine;
            return (
              <Fragment key={idx}>
                <div className={`haru-scm-diff-row ${line.kind}${isSelected ? ' selected' : ''}`}>
                  <span className="haru-scm-diff-ln">{line.oldLine ?? ''}</span>
                  <span className="haru-scm-diff-ln">{line.newLine ?? ''}</span>
                  {canComment ? (
                    <button
                      type="button"
                      className="haru-scm-diff-add"
                      title={`Comment on line ${line.newLine}`}
                      aria-label={`Comment on line ${line.newLine}`}
                      onClick={() => {
                        setTargetLine(isSelected ? null : line.newLine);
                        setDraft('');
                      }}
                    >
                      +
                    </button>
                  ) : (
                    <span className="haru-scm-diff-add placeholder" aria-hidden="true" />
                  )}
                  <code className="haru-scm-diff-code">{line.text || ' '}</code>
                </div>
                {lineComments.map((comment) => (
                  <InlineCommentRow key={comment.id} comment={comment} />
                ))}
                {isSelected && line.newLine != null && (
                  <div className="haru-scm-inline-composer">
                    <textarea
                      className="haru-scm-textarea"
                      rows={2}
                      placeholder={`Leave a comment on ${file.path}:${line.newLine}…`}
                      value={draft}
                      onChange={(e) => setDraft(e.target.value)}
                      autoFocus
                    />
                    <div className="haru-scm-review-actions end">
                      <button
                        type="button"
                        className="haru-scm-btn haru-scm-btn-xs"
                        onClick={() => {
                          setTargetLine(null);
                          setDraft('');
                        }}
                      >
                        Cancel
                      </button>
                      <button
                        type="button"
                        className="haru-scm-btn haru-scm-btn-primary haru-scm-btn-xs"
                        disabled={posting || !draft.trim()}
                        onClick={() => void postInline(line.newLine!)}
                      >
                        {posting ? 'Posting…' : 'Comment'}
                      </button>
                    </div>
                  </div>
                )}
              </Fragment>
            );
          })}
          {orphanComments.map((comment) => (
            <InlineCommentRow key={comment.id} comment={comment} />
          ))}
        </div>
      )}
    </div>
  );
}

function TimelineBody({ text }: { text: string }) {
  const [expanded, setExpanded] = useState(false);
  const clean = text.replace(/<!--[\s\S]*?-->/g, '').trim();
  if (!clean) return null;
  const long = clean.length > 650 || clean.split('\n').length > 9;
  return (
    <div className={`haru-scm-timeline-body-wrap${long && !expanded ? ' collapsed' : ''}`}>
      <MarkdownText text={clean} />
      {long && (
        <button
          type="button"
          className="haru-scm-show-more"
          onClick={() => setExpanded((value) => !value)}
        >
          {expanded ? 'Show less' : 'Show more'}
        </button>
      )}
    </div>
  );
}

function ReviewCommentsCard({
  comments,
  url,
}: {
  comments: ScmPrComment[];
  url?: string;
}) {
  const [openPath, setOpenPath] = useState<string | null>(null);
  const groups = useMemo(() => {
    const map = new Map<string, ScmPrComment[]>();
    for (const comment of comments) {
      const path = comment.path || 'General';
      const list = map.get(path) ?? [];
      list.push(comment);
      map.set(path, list);
    }
    return [...map.entries()].map(([path, items]) => ({ path, comments: items }));
  }, [comments]);

  if (groups.length === 0) return null;

  return (
    <section className="haru-scm-pr-review-summary">
      <div className="haru-scm-pr-review-summary-head">
        <div className="haru-scm-pr-review-summary-title">
          <strong>Review comments</strong>
          <span>
            {comments.length} inline comment{comments.length === 1 ? '' : 's'} across{' '}
            {groups.length} file{groups.length === 1 ? '' : 's'}
          </span>
        </div>
        {url ? (
          <button
            type="button"
            className="haru-scm-btn haru-scm-btn-xs"
            onClick={() => void openExternalUrl(url)}
          >
            <PhosphorIcon icon={LinkSquare02Icon} size={12} strokeWidth={1.6} color="currentColor" />
            Open in GitHub
          </button>
        ) : null}
      </div>
      <div className="haru-scm-pr-review-summary-list">
        {groups.map((group) => {
          const open = openPath === group.path;
          const preview = group.comments[0]?.body.replace(/\s+/g, ' ').slice(0, 90) ?? '';
          return (
            <div key={group.path} className="haru-scm-pr-review-summary-group">
              <button
                type="button"
                className="haru-scm-pr-review-summary-row"
                aria-expanded={open}
                onClick={() => setOpenPath(open ? null : group.path)}
              >
                <PhosphorIcon
                  icon={Comment01Icon}
                  size={13}
                  strokeWidth={1.6}
                  color="var(--text-dim)"
                />
                <span className="file">{group.path}</span>
                <span className="preview">{preview}</span>
                <span className="count">{group.comments.length}</span>
                <PhosphorIcon
                  icon={open ? ChevronUpIcon : ChevronDownIcon}
                  size={12}
                  strokeWidth={1.8}
                  color="var(--text-dim)"
                />
              </button>
              {open && (
                <div className="haru-scm-pr-review-summary-threads">
                  {group.comments.map((comment) => (
                    <InlineCommentRow key={comment.id} comment={comment} />
                  ))}
                </div>
              )}
            </div>
          );
        })}
      </div>
    </section>
  );
}

function moveSection(event: KeyboardEvent<HTMLDivElement>) {
  if (event.altKey || event.ctrlKey || event.metaKey) return;
  const tabs = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="tab"]'));
  const position = tabs.findIndex((tab) => tab === event.target);
  if (position < 0) return;
  let index: number;
  switch (event.key) {
    case 'Home': index = 0; break;
    case 'End': index = tabs.length - 1; break;
    case 'ArrowLeft': index = (position + tabs.length - 1) % tabs.length; break;
    case 'ArrowRight': index = (position + 1) % tabs.length; break;
    default: return;
  }
  event.preventDefault();
  event.stopPropagation();
  tabs[index].focus({ preventScroll: true });
  tabs[index].click();
}

export function PullRequestDetailTab({ repoPath, prNumber, onStatusMessage }: PullRequestsTabProps) {
  const { refreshPullRequests, refreshRepo, connections } = useScmStore();
  const [detail, setDetail] = useState<ScmPullRequestDetail | null>(null);
  const [proof, setProof] = useState<MergeProof | null>(null);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [subTab, setSubTab] = useState<'overview' | 'files' | 'commits' | 'checks'>('overview');
  const [discussionFilter, setDiscussionFilter] = useState<'all' | 'reviews' | 'comments'>('all');
  const [mergeStrategy, setMergeStrategy] = useState<'merge' | 'squash' | 'rebase'>('squash');
  const [busy, setBusy] = useState(false);
  const [confirmReq, setConfirmReq] = useState<ScmConfirmRequest | null>(null);

  const request = useRef({ sequence: 0, pending: false });
  const loadDetail = useCallback(async (silent = false) => {
    if (silent && request.current.pending) return;
    const sequence = ++request.current.sequence;
    request.current.pending = true;
    if (!silent) setLoading(true);
    if (!silent) setError(null);
    try {
      const [res, proofRes] = await Promise.all([
        scmGetPullRequest(repoPath, prNumber),
        scmMergeProof({ repoPath, number: prNumber }).catch(() => null),
      ]);
      if (sequence !== request.current.sequence) return;
      setDetail(res);
      setProof(proofRes);
      if (silent) setError(null);
    } catch (e) {
      if (sequence !== request.current.sequence) return;
      setProof(null);
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      if (sequence === request.current.sequence) {
        request.current.pending = false;
        setLoading(false);
      }
    }
  }, [repoPath, prNumber]);

  useEffect(() => {
    void loadDetail();
  }, [loadDetail]);

  // Keep the open PR viewer in sync with GitHub while it is visible.
  useEffect(() => {
    const refreshVisible = () => {
      if (document.visibilityState === 'visible' && !busy) void loadDetail(true);
    };
    const timer = window.setInterval(refreshVisible, 30000);
    document.addEventListener('visibilitychange', refreshVisible);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener('visibilitychange', refreshVisible);
    };
  }, [loadDetail, busy]);

  const timeline = useMemo(() => {
    if (!detail) return [];
    const items = [
      ...detail.reviews.map((rv) => ({
        kind: 'review' as const,
        id: `rv-${rv.id}`,
        author: rv.author,
        state: rv.state,
        body: rv.body,
        time: rv.submittedAt,
        path: null as string | null,
        line: null as number | null,
      })),
      ...detail.comments.map((cm) => ({
        kind: 'comment' as const,
        id: cm.id,
        author: cm.author,
        state: '',
        body: cm.body,
        time: cm.createdAt,
        path: cm.path,
        line: cm.line,
      })),
    ];
    return items.sort((a, b) => (a.time || '').localeCompare(b.time || ''));
  }, [detail]);

  const latestReviews = useMemo(() => {
    const sorted = [...(detail?.reviews ?? [])].sort((a, b) =>
      (a.submittedAt || '').localeCompare(b.submittedAt || ''),
    );
    const latest = new Map<string, NonNullable<typeof detail>['reviews'][number]>();
    for (const review of sorted) {
      latest.set(review.author.toLowerCase(), review);
    }
    return [...latest.values()].sort((a, b) =>
      (b.submittedAt || '').localeCompare(a.submittedAt || ''),
    );
  }, [detail]);

  const visibleTimeline = useMemo(() => {
    if (discussionFilter === 'all') return timeline;
    return timeline.filter((item) =>
      discussionFilter === 'reviews' ? item.kind === 'review' : item.kind === 'comment',
    );
  }, [timeline, discussionFilter]);
  const reviewCount = timeline.filter((item) => item.kind === 'review').length;
  const commentCount = timeline.filter((item) => item.kind === 'comment').length;

  const inlineComments = useMemo(
    () => (detail?.comments ?? []).filter((comment) => Boolean(comment.path)),
    [detail],
  );
  const [selectedFile, setSelectedFile] = useState<string | null>(null);
  const [viewedFiles, setViewedFiles] = useState<Set<string>>(() => new Set());
  const [collapsedFiles, setCollapsedFiles] = useState<Set<string>>(() => new Set());
  const [jumpTarget, setJumpTarget] = useState<{ path: string; nonce: number } | null>(null);
  const cardRefs = useRef(new Map<string, HTMLDivElement>());

  useEffect(() => {
    setSelectedFile(null);
    setViewedFiles(new Set());
    setCollapsedFiles(new Set());
    setJumpTarget(null);
    cardRefs.current.clear();
  }, [repoPath, prNumber]);

  useEffect(() => {
    const files = detail?.files ?? [];
    const paths = new Set(files.map((file) => file.path));
    setSelectedFile((current) => (current && paths.has(current) ? current : files[0]?.path ?? null));
    setViewedFiles((current) => {
      if (current.size === 0) return current;
      let changed = false;
      const next = new Set<string>();
      for (const path of current) {
        if (paths.has(path)) next.add(path);
        else changed = true;
      }
      return changed ? next : current;
    });
    setCollapsedFiles((current) => {
      if (current.size === 0) return current;
      let changed = false;
      const next = new Set<string>();
      for (const path of current) {
        if (paths.has(path)) next.add(path);
        else changed = true;
      }
      return changed ? next : current;
    });
  }, [detail]);

  const setFileViewed = useCallback((path: string, viewed: boolean) => {
    setViewedFiles((current) => {
      if (current.has(path) === viewed) return current;
      const next = new Set(current);
      if (viewed) next.add(path);
      else next.delete(path);
      return next;
    });
  }, []);

  const setFileCollapsed = useCallback((path: string, collapsed: boolean) => {
    setCollapsedFiles((current) => {
      if (current.has(path) === collapsed) return current;
      const next = new Set(current);
      if (collapsed) next.add(path);
      else next.delete(path);
      return next;
    });
  }, []);

  const jumpToFile = useCallback((path: string) => {
    setSubTab('files');
    setSelectedFile(path);
    setCollapsedFiles((current) => {
      if (!current.has(path)) return current;
      const next = new Set(current);
      next.delete(path);
      return next;
    });
    setJumpTarget((current) => ({ path, nonce: (current?.nonce ?? 0) + 1 }));
  }, []);

  const stepFile = useCallback(
    (delta: 1 | -1) => {
      const files = detail?.files ?? [];
      if (files.length === 0) return;
      const index = selectedFile ? files.findIndex((file) => file.path === selectedFile) : -1;
      const nextIndex =
        index === -1
          ? delta > 0
            ? 0
            : files.length - 1
          : (index + delta + files.length) % files.length;
      jumpToFile(files[nextIndex].path);
    },
    [detail, selectedFile, jumpToFile],
  );

  useEffect(() => {
    if (!jumpTarget || subTab !== 'files') return;
    const node = cardRefs.current.get(jumpTarget.path);
    if (!node) return;
    const reduceMotion =
      typeof window.matchMedia === 'function' &&
      window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    if (typeof node.scrollIntoView === 'function') {
      node.scrollIntoView({ block: 'start', behavior: reduceMotion ? 'auto' : 'smooth' });
    }
    setJumpTarget(null);
  }, [jumpTarget, subTab, collapsedFiles]);

  usePrFileShortcuts({
    enabled: subTab === 'files' && (detail?.files.length ?? 0) > 0,
    onPrev: () => stepFile(-1),
    onNext: () => stepFile(1),
  });

  const currentAccount =
    connections.find((c) => c.provider === 'github' && c.connected)?.account || 'you';

  const handleComposerSubmitted = async (mode: ReviewComposerMode) => {
    if (mode === 'discussion') {
      await loadDetail(true);
    } else {
      await Promise.all([loadDetail(), refreshPullRequests('all')]);
    }
  };

  const handleMerge = async () => {
    if (!detail || busy) return;
    const current = detail.summary;
    if (
      current.state !== 'open' ||
      current.draft ||
      current.hasConflicts ||
      current.mergeable !== true
    ) {
      return;
    }
    setBusy(true);
    try {
      const freshProof = await scmMergeProof({ repoPath, number: prNumber });
      setProof(freshProof);
      if (!freshProof.ready) {
        const reasons = mergeProofLines(freshProof);
        onStatusMessage(
          `Merge blocked: ${reasons.length > 0 ? reasons.join('; ') : 'merge proof has not passed'}`,
          'error',
        );
        return;
      }
      setConfirmReq({
        title: `Merge PR #${current.number} (${mergeStrategy})?`,
        description: `Merge "${current.headBranch}" into "${current.baseBranch}" using ${mergeStrategy} strategy. Merge proof passed: checks are green and the diff has no red flags.`,
        confirmLabel: 'Merge pull request',
        danger: true,
        onConfirm: async () => {
          try {
            await scmMergePullRequest({
              repoPath,
              number: prNumber,
              strategy: mergeStrategy,
            });
            await Promise.all([loadDetail(), refreshPullRequests('all'), refreshRepo(repoPath)]);
            onStatusMessage(`Merged PR #${prNumber}`, 'success');
          } catch (e) {
            onStatusMessage(e instanceof Error ? e.message : String(e), 'error');
            void loadDetail(true);
          }
        },
      });
    } catch (e) {
      setProof(null);
      onStatusMessage(
        `Merge proof unavailable: ${e instanceof Error ? e.message : String(e)}`,
        'error',
      );
    } finally {
      setBusy(false);
    }
  };

  if (loading && !detail) {
    return <div className="haru-scm-empty-state">Loading pull request #{prNumber}…</div>;
  }
  if (error && !detail) {
    return (
      <div className="haru-scm-empty-state">
        <PhosphorIcon icon={Alert02Icon} size={20} strokeWidth={1.6} color="var(--error)" />
        <span>{error}</span>
        <button type="button" className="haru-scm-btn" onClick={() => void loadDetail()}>
          Retry
        </button>
      </div>
    );
  }
  if (!detail) return null;

  const {
    summary,
    body,
    files,
    comments,
    checks,
    labels,
    requestedReviewers,
    assignees,
    commits,
    mergedAt,
  } = detail;
  const decision = (() => {
    if (latestReviews.length === 0) return { label: 'No reviews yet', tone: 'muted' };
    const states = latestReviews.map((review) => review.state.toLowerCase());
    if (states.includes('changes_requested')) return reviewDecisionMeta('changes_requested');
    if (states.includes('approved')) return reviewDecisionMeta('approved');
    if (states.includes('commented')) return { label: 'Commented', tone: 'muted' };
    if (states.includes('pending')) return { label: 'Pending', tone: 'warning' };
    return { label: reviewStateMeta(latestReviews[0].state).label, tone: 'muted' };
  })();
  const passedChecks = checks.filter((ck) => checkBucket(ck) === 'passing').length;
  const failedChecks = checks.filter((ck) => checkBucket(ck) === 'failing').length;
  const pendingChecks = checks.filter((ck) => checkBucket(ck) === 'pending').length;
  const checksSummary =
    checks.length === 0
      ? 'No checks'
      : `${passedChecks}/${checks.length} passing${failedChecks ? ` · ${failedChecks} failing` : ''}${pendingChecks ? ` · ${pendingChecks} pending` : ''}`;
  const checksTone =
    checks.length === 0
      ? 'muted'
      : failedChecks > 0
        ? 'error'
        : pendingChecks > 0
          ? 'warning'
          : passedChecks === checks.length
            ? 'success'
            : 'warning';
  const stateTone =
    summary.draft
      ? 'draft'
      : summary.state === 'merged'
        ? 'merged'
        : summary.state === 'open'
          ? 'open'
          : 'closed';
  const stateLabel = summary.draft ? 'Draft' : summary.state;
  const repositoryValue = {
    repo: summary.url?.match(/^https:\/\/github\.com\/([^/]+\/[^/]+)\/pull\//i)?.[1] ?? summary.repoName,
    refName: summary.headSha || summary.headBranch,
  };
  const proofDetails = proof ? mergeProofLines(proof) : [];
  const proofPassed =
    Boolean(proof?.ready) &&
    summary.mergeable === true &&
    !summary.hasConflicts &&
    !summary.draft;
  const mergeDisabled = busy || loading || !!error || !proofPassed;
  const mergeTitle = busy
    ? 'Working…'
    : summary.draft
      ? 'Draft pull requests cannot be merged'
      : summary.hasConflicts
        ? 'Resolve conflicts before merging'
        : summary.mergeable === null
          ? 'Mergeability is not known yet'
          : summary.mergeable === false
            ? 'Pull request cannot be merged'
            : !proof
              ? 'Merge proof is unavailable'
              : !proof.ready
                ? proofDetails[0] ?? 'Merge proof has not passed'
                : `Merge PR #${summary.number}`;
  const mergeState = summary.hasConflicts
    ? { label: 'Conflicts', tone: 'error' }
    : summary.mergeable === true
      ? { label: 'Mergeable', tone: 'success' }
      : summary.mergeable === false
        ? { label: 'Not mergeable', tone: 'error' }
        : { label: 'Unknown', tone: 'warning' };

  return (
    <RepositoryContext.Provider value={repositoryValue}>
    <AvatarContext.Provider value={detail.avatarUrls}>
    <div className="haru-scm-pr-shell">
      {/* Top bar */}
      <div className="haru-scm-pr-topbar">
        <div className="haru-scm-pr-crumbs">
          <PhosphorIcon icon={GitPullRequestIcon} size={14} strokeWidth={1.7} color="var(--text-dim)" />
          <span className="haru-scm-pr-crumb-title" title={summary.title}>
            {summary.title}
          </span>
          <span className="haru-scm-pr-crumb-stat add">+{summary.additions}</span>
          <span className="haru-scm-pr-crumb-stat del">−{summary.deletions}</span>
          <span className="haru-scm-pr-crumb-repo">
            {summary.repoName}#{summary.number}
          </span>
        </div>
        <div className="haru-scm-pr-topbar-actions">
          {summary.state === 'open' && (
            <>
              <select
                className="haru-scm-select haru-scm-merge-select"
                value={mergeStrategy}
                onChange={(e) => setMergeStrategy(e.target.value as 'merge' | 'squash' | 'rebase')}
                aria-label="Merge strategy"
              >
                <option value="squash">Squash</option>
                <option value="merge">Merge commit</option>
                <option value="rebase">Rebase</option>
              </select>
              <button
                type="button"
                className="haru-scm-btn haru-scm-btn-primary haru-scm-pr-merge-btn"
                disabled={mergeDisabled}
                title={mergeTitle}
                onClick={() => void handleMerge()}
              >
                <PhosphorIcon icon={GitMergeIcon} size={13} strokeWidth={1.7} color="currentColor" />
                <span>Merge</span>
              </button>
            </>
          )}
        </div>
      </div>

      {/* Tabs + quick actions */}
      <div className="haru-scm-pr-tabsbar">
        <div className="haru-scm-segmented haru-scm-pr-tabs" role="tablist" aria-label="Pull request sections" onKeyDown={moveSection}>
          <button
            type="button"
            role="tab"
            aria-selected={subTab === 'overview'}
            tabIndex={subTab === 'overview' ? 0 : -1}
            className={subTab === 'overview' ? 'active' : ''}
            onClick={() => setSubTab('overview')}
          >
            Overview
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={subTab === 'files'}
            tabIndex={subTab === 'files' ? 0 : -1}
            className={subTab === 'files' ? 'active' : ''}
            onClick={() => setSubTab('files')}
          >
            Diff ({files.length})
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={subTab === 'commits'}
            tabIndex={subTab === 'commits' ? 0 : -1}
            className={subTab === 'commits' ? 'active' : ''}
            onClick={() => setSubTab('commits')}
          >
            Commits ({commits.length})
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={subTab === 'checks'}
            tabIndex={subTab === 'checks' ? 0 : -1}
            className={subTab === 'checks' ? 'active' : ''}
            onClick={() => setSubTab('checks')}
          >
            Checks ({checks.length})
          </button>
        </div>
        <div className="haru-scm-pr-tabs-actions">
          <button
            type="button"
            className="haru-scm-icon-btn"
            title="Refresh pull request"
            aria-label="Refresh pull request"
            disabled={loading || busy}
            aria-busy={loading}
            onClick={() => void loadDetail()}
          >
            <PhosphorIcon icon={RefreshIcon} size={14} strokeWidth={1.6} color="currentColor" />
          </button>
          {summary.url && (
            <button
              type="button"
              className="haru-scm-icon-btn"
              title="Open on GitHub"
              aria-label="Open on GitHub"
              onClick={() => void openExternalUrl(summary.url)}
            >
              <PhosphorIcon icon={LinkSquare02Icon} size={14} strokeWidth={1.6} color="currentColor" />
            </button>
          )}
        </div>
      </div>

      {error && (
        <div className="haru-scm-toast error" role="status">
          <span>Showing the last loaded revision. Refresh failed: {error}</span>
          <button type="button" disabled={loading} className="haru-scm-btn haru-scm-btn-xs" onClick={() => void loadDetail()}>Retry</button>
        </div>
      )}
      <div className="haru-scm-pr-layout" style={subTab === 'files' ? { gridTemplateColumns: 'minmax(0, 1fr)', maxWidth: 'none' } : undefined}>
        <div className="haru-scm-pr-main" role="tabpanel" aria-label={subTab === 'files' ? 'Diff' : subTab} tabIndex={0}>
          {/* Overview */}
          {subTab === 'overview' && (
            <div className="haru-scm-pr-overview">
              <div className="haru-scm-pr-hero">
                <h1 className="haru-scm-pr-title">{summary.title}</h1>
                <div className="haru-scm-pr-byline">
                  <AuthorAvatar login={summary.author} />
                  <strong>{summary.author}</strong>
                  <span className="haru-scm-pr-branch-path">
                    <span>{summary.baseBranch}</span>
                    <span className="arrow">←</span>
                    <span>{summary.headBranch}</span>
                  </span>
                </div>
                {(labels.length > 0 ||
                  assignees.length > 0 ||
                  mergedAt ||
                  summary.hasConflicts) && (
                  <div className="haru-scm-pr-tags-row">
                    {labels.map((label) => (
                      <span key={label} className="haru-scm-label-chip">
                        {label}
                      </span>
                    ))}
                    {assignees.map((assignee) => (
                      <span key={assignee} className="haru-scm-reviewer-chip">
                        Assignee · {assignee}
                      </span>
                    ))}
                    {mergedAt ? (
                      <span className="haru-scm-reviewer-chip success">
                        Merged {formatTimestamp(mergedAt)}
                      </span>
                    ) : null}
                    {summary.hasConflicts ? (
                      <span className="haru-scm-pr-flag error">Conflicts detected</span>
                    ) : null}
                  </div>
                )}
              </div>

              <div className="haru-scm-pr-description">
                {body ? (
                  <MarkdownText text={body} />
                ) : (
                  <div className="haru-scm-empty-inline">No description provided.</div>
                )}
              </div>

              <div className="haru-scm-pr-activity-head">
                <h2>Activity</h2>
                <div className="haru-scm-discussion-filter" role="tablist" aria-label="Filter discussion">
                  {(
                    [
                      ['all', 'All', timeline.length],
                      ['reviews', 'Reviews', reviewCount],
                      ['comments', 'Comments', commentCount],
                    ] as const
                  ).map(([key, label, count]) => (
                    <button
                      key={key}
                      type="button"
                      role="tab"
                      aria-selected={discussionFilter === key}
                      className={discussionFilter === key ? 'active' : ''}
                      onClick={() => setDiscussionFilter(key)}
                    >
                      {label}
                      <span>{count}</span>
                    </button>
                  ))}
                </div>
              </div>

              <div className="haru-scm-pr-activity">
                <div className="haru-scm-pr-event-row">
                  <PhosphorIcon icon={GitPullRequestIcon} size={13} strokeWidth={1.6} color="var(--success)" />
                  <span>
                    Opened by <strong>{summary.author}</strong>
                    {summary.createdAt ? ` · ${formatTimestamp(summary.createdAt)}` : ''}
                  </span>
                </div>

                {visibleTimeline.map((item) => {
                  const reviewMeta = item.kind === 'review' ? reviewStateMeta(item.state) : null;
                  return (
                    <div key={item.id} className="haru-scm-pr-comment-card">
                      <div className="haru-scm-pr-comment-head">
                        <AuthorAvatar login={item.author} />
                        <strong>{item.author}</strong>
                        {reviewMeta ? (
                          <span className={`haru-scm-review-badge ${reviewMeta.tone}`}>
                            {reviewMeta.label}
                          </span>
                        ) : null}
                        {item.path ? (
                          <span className="haru-scm-kind-tag">
                            {item.path}
                            {item.line ? `:${item.line}` : ''}
                          </span>
                        ) : null}
                        <span className="haru-scm-timeline-time" title={item.time}>
                          {formatTimestamp(item.time)}
                        </span>
                      </div>
                      {item.body ? (
                        <div className="haru-scm-pr-comment-body">
                          <TimelineBody text={item.body} />
                        </div>
                      ) : null}
                    </div>
                  );
                })}
                {visibleTimeline.length === 0 && (
                  <div className="haru-scm-empty-inline">
                    {timeline.length === 0
                      ? 'No reviews or comments yet.'
                      : `No ${discussionFilter} on this pull request yet.`}
                  </div>
                )}
              </div>

              <ReviewCommentsCard comments={inlineComments} url={summary.url || undefined} />

              <ReviewComposer
                repoPath={repoPath}
                prNumber={prNumber}
                account={currentAccount}
                files={files}
                headSha={summary.headSha}
                repo={repositoryValue.repo}
                refName={repositoryValue.refName}
                reviewEnabled={summary.state === 'open'}
                onStatusMessage={onStatusMessage}
                onSubmitted={handleComposerSubmitted}
              />
            </div>
          )}

          {/* Files & Diffs */}
          {subTab === 'files' && (
            <div className="haru-scm-pr-stack">
              {files.length === 0 ? (
                <div className="haru-scm-empty-note">No changed files reported for this pull request.</div>
              ) : (
                <div className="haru-pr-diff-layout">
                  <aside className="haru-pr-diff-files" aria-label="Changed files">
                    <PrFileNavigator
                      files={files}
                      selectedPath={selectedFile}
                      viewedPaths={viewedFiles}
                      onSelectFile={jumpToFile}
                      onSetViewed={setFileViewed}
                      onPrevFile={() => stepFile(-1)}
                      onNextFile={() => stepFile(1)}
                      variant="panel"
                    />
                  </aside>
                  <div className="haru-scm-pr-stack haru-pr-diff-cards">
                    <div className="haru-scm-files-summary">
                      <span>{files.length} files changed</span>
                      <span className="add">+{summary.additions}</span>
                      <span className="del">−{summary.deletions}</span>
                      <span className="muted">Click + on a line to leave an inline comment</span>
                    </div>
                    {files.map((f) => (
                      <FileDiffCard
                        key={f.path}
                        file={f}
                        comments={comments}
                        repoPath={repoPath}
                        prNumber={prNumber}
                        headSha={summary.headSha}
                        onPosted={() => void loadDetail(true)}
                        onStatusMessage={onStatusMessage}
                        viewed={viewedFiles.has(f.path)}
                        onViewedChange={(next) => setFileViewed(f.path, next)}
                        collapsed={collapsedFiles.has(f.path)}
                        onCollapsedChange={(next) => setFileCollapsed(f.path, next)}
                        selected={selectedFile === f.path}
                        cardRef={(node) => {
                          if (node) cardRefs.current.set(f.path, node);
                          else cardRefs.current.delete(f.path);
                        }}
                      />
                    ))}
                  </div>
                </div>
              )}
            </div>
          )}

          {/* Commits */}
          {subTab === 'commits' && (
            <div className="haru-scm-pr-stack">
              <div className="haru-scm-table-list">
                {commits.map((commit) => (
                  <div key={commit.sha} className="haru-scm-table-row">
                    <div style={{ display: 'flex', alignItems: 'center', gap: 9, minWidth: 0 }}>
                      <span className="haru-scm-sha">{commit.shortSha}</span>
                      <div style={{ minWidth: 0 }}>
                        <div className="haru-scm-commit-summary">{commit.summary || '(no message)'}</div>
                        <div className="haru-scm-commit-sub">
                          {commit.author}
                          {commit.relativeTime ? ` · ${commit.relativeTime}` : ''}
                        </div>
                      </div>
                    </div>
                    <div className="haru-scm-row-actions">
                      <button
                        type="button"
                        className="haru-scm-btn haru-scm-btn-xs"
                        title={`Copy ${commit.sha}`}
                        onClick={() => void navigator.clipboard?.writeText(commit.sha)}
                      >
                        Copy SHA
                      </button>
                      {summary.url && (
                        <button
                          type="button"
                          className="haru-scm-btn haru-scm-btn-xs"
                          onClick={() => void openExternalUrl(`${summary.url}/commits/${commit.sha}`)}
                        >
                          Open
                        </button>
                      )}
                    </div>
                  </div>
                ))}
                {commits.length === 0 && (
                  <div className="haru-scm-empty-note">No commits reported for this pull request.</div>
                )}
              </div>
            </div>
          )}

          {/* Checks */}
          {subTab === 'checks' && (
            <div className="haru-scm-pr-stack">
              <div className="haru-scm-checks-summary">
                <span
                  className={`haru-scm-review-badge ${checks.length === 0 ? '' : checksTone}`}
                >
                  {checksSummary}
                </span>
              </div>
              <div className="haru-scm-table-list">
                {checks.map((ck, i) => {
                  const bucket = checkBucket(ck);
                  const tone =
                    bucket === 'passing'
                      ? 'var(--success)'
                      : bucket === 'failing'
                        ? 'var(--error)'
                        : 'var(--warning)';
                  const icon =
                    bucket === 'passing'
                      ? CheckmarkCircle01Icon
                      : bucket === 'failing'
                        ? Alert02Icon
                        : Clock01Icon;
                  const stateLabel = (ck.conclusion || ck.status || 'pending')
                    .toLowerCase()
                    .replace(/_/g, ' ');
                  return (
                    <div key={`${ck.name}-${i}`} className="haru-scm-table-row">
                      <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                        <PhosphorIcon icon={icon} size={14} strokeWidth={1.7} color={tone} />
                        <div>
                          <div style={{ fontSize: 12.5, fontWeight: 500 }}>{ck.name}</div>
                          {ck.description && (
                            <div style={{ fontSize: 11, color: 'var(--text-dim)' }}>{ck.description}</div>
                          )}
                        </div>
                      </div>
                      <div className="haru-scm-row-actions">
                        <span className="haru-scm-kind-tag">{stateLabel}</span>
                        {ck.detailsUrl && (
                          <button
                            type="button"
                            className="haru-scm-btn haru-scm-btn-xs"
                            onClick={() => void openExternalUrl(ck.detailsUrl!)}
                          >
                            Details
                          </button>
                        )}
                      </div>
                    </div>
                  );
                })}
                {checks.length === 0 && (
                  <div className="haru-scm-empty-note">No CI checks reported for this commit.</div>
                )}
              </div>
            </div>
          )}
        </div>

        {/* Right sidebar */}
        {subTab !== 'files' && <aside className="haru-scm-pr-side">
          <section className="haru-scm-pr-side-section">
            <h3>Status</h3>
            <div className={`haru-scm-pr-side-status tone-${stateTone}`}>
              <PhosphorIcon icon={GitPullRequestIcon} size={14} strokeWidth={1.7} color="currentColor" />
              <span>{stateLabel}</span>
            </div>
            <div className="haru-scm-pr-side-kv">
              <span>Review</span>
              <strong className={`tone-${decision.tone}`}>{decision.label}</strong>
            </div>
            <div className="haru-scm-pr-side-kv">
              <span>Checks</span>
              <strong className={`tone-${checksTone}`}>{checksSummary}</strong>
            </div>
            {mergedAt && (
              <div className="haru-scm-pr-side-kv">
                <span>Merged</span>
                <strong className="tone-success">{formatTimestamp(mergedAt)}</strong>
              </div>
            )}
          </section>

          <section className="haru-scm-pr-side-section">
            <h3>Reviewers</h3>
            <div className="haru-scm-pr-reviewer-group">
              <div className="haru-scm-pr-reviewer-label">
                <span className="haru-scm-pr-radio" aria-hidden="true" />
                Requested
              </div>
              {requestedReviewers.length === 0 ? (
                <div className="haru-scm-pr-reviewer-empty">No reviewers requested</div>
              ) : (
                requestedReviewers.map((reviewer) => (
                  <div key={reviewer} className="haru-scm-pr-reviewer-row">
                    <AuthorAvatar login={reviewer} />
                    <span className="name">{reviewer}</span>
                    <span className="haru-scm-review-badge warning">Requested</span>
                  </div>
                ))
              )}
            </div>
            <div className="haru-scm-pr-reviewer-group">
              <div className="haru-scm-pr-reviewer-label">
                <span className="haru-scm-pr-radio" aria-hidden="true" />
                Reviews
              </div>
              {latestReviews.length === 0 ? (
                <div className="haru-scm-pr-reviewer-empty">No reviews submitted</div>
              ) : (
                latestReviews.map((review) => {
                  const meta = reviewStateMeta(review.state);
                  return (
                    <div key={review.id} className="haru-scm-pr-reviewer-row">
                      <AuthorAvatar login={review.author} />
                      <span className="name">{review.author}</span>
                      <span
                        className={`haru-scm-review-badge ${meta.tone}`}
                        title={review.submittedAt ? formatTimestamp(review.submittedAt) : undefined}
                      >
                        {meta.label}
                      </span>
                    </div>
                  );
                })
              )}
            </div>
          </section>

          <section className="haru-scm-pr-side-section">
            <h3>Changes</h3>
            <div className="haru-scm-pr-side-kv">
              <span className="with-icon">
                <PhosphorIcon icon={GitBranchIcon} size={12} strokeWidth={1.6} color="var(--success)" />
                Branch
              </span>
              <strong>{summary.headBranch}</strong>
            </div>
            <div className="haru-scm-pr-side-kv">
              <span className="with-icon">
                <PhosphorIcon
                  icon={
                    mergeState.tone === 'success'
                      ? CheckmarkCircle01Icon
                      : mergeState.tone === 'error'
                        ? Alert02Icon
                        : Clock01Icon
                  }
                  size={12}
                  strokeWidth={1.6}
                  color={
                    mergeState.tone === 'success'
                      ? 'var(--success)'
                      : mergeState.tone === 'error'
                        ? 'var(--error)'
                        : 'var(--warning)'
                  }
                />
                Merge state
              </span>
              <strong className={`tone-${mergeState.tone}`}>{mergeState.label}</strong>
            </div>
            {summary.state === 'open' && !summary.draft ? (
              proof ? (
                <div className={`haru-scm-merge-proof ${proofPassed ? 'ready' : 'blocked'}`}>
                  <div className="haru-scm-merge-proof-title">
                    <PhosphorIcon
                      icon={proofPassed ? CheckmarkCircle01Icon : Alert02Icon}
                      size={13}
                      strokeWidth={1.7}
                      color={proofPassed ? 'var(--success)' : 'var(--warning)'}
                    />
                    {proofPassed ? 'Ready to merge' : 'Merge proof blocked'}
                  </div>
                  {proofDetails.length > 0 ? (
                    <ul className="haru-scm-merge-proof-list">
                      {proofDetails.map((detail, index) => (
                        <li key={`${detail}-${index}`}>{detail}</li>
                      ))}
                    </ul>
                  ) : !proofPassed ? (
                    <div className="haru-scm-card-sub">
                      {summary.hasConflicts
                        ? 'Resolve conflicts before merging.'
                        : summary.mergeable !== true
                          ? 'Mergeability has not been confirmed.'
                          : 'Merge proof has not passed.'}
                    </div>
                  ) : null}
                </div>
              ) : (
                <div className="haru-scm-merge-proof blocked">
                  <div className="haru-scm-merge-proof-title">
                    <PhosphorIcon icon={Alert02Icon} size={13} strokeWidth={1.7} color="var(--warning)" />
                    Merge proof unavailable
                  </div>
                </div>
              )
            ) : null}
          </section>

          <section className="haru-scm-pr-side-section">
            <h3>Files changed</h3>
            <PrFileNavigator
              files={files}
              selectedPath={selectedFile}
              viewedPaths={viewedFiles}
              onSelectFile={jumpToFile}
              onSetViewed={setFileViewed}
              onPrevFile={() => stepFile(-1)}
              onNextFile={() => stepFile(1)}
              variant="sidebar"
              ariaLabel="Changed files in sidebar"
              emptyLabel="No files changed"
            />
          </section>
        </aside>}
      </div>

      <ScmConfirmDialog request={confirmReq} onClose={() => setConfirmReq(null)} />
    </div>
    </AvatarContext.Provider>
    </RepositoryContext.Provider>
  );
}

function reviewStateMeta(state: string) {
  const normalized = state.trim().toLowerCase();
  const readable = normalized.replace(/_/g, ' ');
  const label =
    normalized === 'approved'
      ? 'Approved'
      : normalized === 'changes_requested'
        ? 'Changes requested'
        : normalized === 'commented'
          ? 'Commented'
          : normalized === 'dismissed'
            ? 'Dismissed'
            : normalized === 'pending'
              ? 'Pending'
              : readable
                ? readable.charAt(0).toUpperCase() + readable.slice(1)
                : 'Review';
  const tone =
    normalized === 'dismissed'
      ? 'muted'
      : normalized === 'pending'
        ? 'warning'
        : reviewStateTone(state);
  return { label, tone };
}

function checkBucket(check: { status: string; conclusion: string }) {
  const status = (check.status || '').trim().toLowerCase();
  const conclusion = (check.conclusion || '').trim().toLowerCase();
  if (status !== 'completed' || !conclusion || conclusion === 'pending') return 'pending';
  if (conclusion === 'success' || conclusion === 'neutral' || conclusion === 'skipped') {
    return 'passing';
  }
  return 'failing';
}

function mergeProofLines(proof: MergeProof) {
  const lines = [...proof.reasons, ...proof.redFlags.map((flag) => `red flag: ${flag}`)];
  if (
    proof.pendingChecks.length > 0 &&
    !proof.reasons.some((reason) => reason.toLowerCase().includes('checks still running'))
  ) {
    lines.push(`pending checks: ${proof.pendingChecks.join(', ')}`);
  }
  if (
    proof.failingChecks.length > 0 &&
    !proof.reasons.some((reason) => reason.toLowerCase().includes('failing checks'))
  ) {
    lines.push(`failing checks: ${proof.failingChecks.join(', ')}`);
  }
  return lines;
}

export function NewPullRequestModal({
  open,
  repoPath,
  onClose,
  onStatusMessage,
}: {
  open: boolean;
  repoPath: string | null;
  onClose: () => void;
  onStatusMessage: (msg: string, tone?: 'info' | 'error' | 'success') => void;
}) {
  const { openPrInWorkspace, refreshPullRequests } = useScmStore();
  const [title, setTitle] = useState('');
  const [body, setBody] = useState('');
  const [headBranch, setHeadBranch] = useState('');
  const [baseBranch, setBaseBranch] = useState('main');
  const [draft, setDraft] = useState(false);
  const [branches, setBranches] = useState<string[]>([]);
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    if (!open || !repoPath) return;
    void scmBranches(repoPath)
      .then((list) => {
        const locals = list.filter((b) => !b.isRemote);
        setBranches(locals.map((b) => b.name));
        const cur = locals.find((b) => b.isCurrent)?.name ?? locals[0]?.name ?? '';
        setHeadBranch(cur);
        const defBase = locals.find((b) => b.name === 'main' || b.name === 'master')?.name ?? locals[0]?.name ?? 'main';
        setBaseBranch(defBase);
      })
      .catch(() => {});
  }, [open, repoPath]);

  if (!open || !repoPath) return null;

  const submit = async () => {
    if (!title.trim() || !headBranch.trim() || !baseBranch.trim()) return;
    setSubmitting(true);
    try {
      const created = await scmCreatePullRequest({
        repoPath,
        title: title.trim(),
        body: body.trim(),
        headBranch: headBranch.trim(),
        baseBranch: baseBranch.trim(),
        draft,
      });
      await refreshPullRequests('all');
      openPrInWorkspace(created);
      onStatusMessage(`Created PR #${created.number}`, 'success');
      onClose();
    } catch (e) {
      onStatusMessage(e instanceof Error ? e.message : String(e), 'error');
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div
      className="haru-scm-modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-labelledby="scm-new-pr-title"
      onClick={(e) => {
        if (e.target === e.currentTarget && !submitting) onClose();
      }}
    >
      <div className="haru-scm-modal" style={{ maxWidth: 500 }}>
        <div className="haru-scm-modal-header">
          <h3 id="scm-new-pr-title" className="haru-scm-modal-title">
            Create Pull Request
          </h3>
          <button type="button" className="haru-scm-icon-btn" onClick={onClose}>
            <PhosphorIcon icon={Cancel01Icon} size={14} strokeWidth={1.6} color="currentColor" />
          </button>
        </div>

        <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8 }}>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11, color: 'var(--text-dim)' }}>
            Source branch
            <select
              className="haru-scm-select"
              value={headBranch}
              onChange={(e) => setHeadBranch(e.target.value)}
            >
              {branches.map((b) => (
                <option key={b} value={b}>{b}</option>
              ))}
            </select>
          </label>
          <label style={{ display: 'flex', flexDirection: 'column', gap: 4, fontSize: 11, color: 'var(--text-dim)' }}>
            Target branch
            <select
              className="haru-scm-select"
              value={baseBranch}
              onChange={(e) => setBaseBranch(e.target.value)}
            >
              {branches.map((b) => (
                <option key={b} value={b}>{b}</option>
              ))}
            </select>
          </label>
        </div>

        <input
          type="text"
          className="haru-scm-mini-input"
          placeholder="Pull request title…"
          value={title}
          onChange={(e) => setTitle(e.target.value)}
          autoFocus
        />

        <textarea
          className="haru-scm-textarea"
          style={{ minHeight: 100 }}
          placeholder="Describe your changes…"
          value={body}
          onChange={(e) => setBody(e.target.value)}
        />

        <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--text-muted)' }}>
          <input type="checkbox" checked={draft} onChange={(e) => setDraft(e.target.checked)} />
          Create as draft pull request
        </label>

        <div className="haru-scm-modal-actions">
          <button type="button" className="haru-scm-btn haru-scm-btn-ghost" onClick={onClose}>
            Cancel
          </button>
          <button
            type="button"
            className="haru-scm-btn haru-scm-btn-primary"
            disabled={submitting || !title.trim()}
            onClick={() => void submit()}
          >
            {submitting ? 'Creating…' : 'Create Pull Request'}
          </button>
        </div>
      </div>
    </div>
  );
}
