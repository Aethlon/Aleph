import React, { useEffect, useState, useRef, useMemo, useCallback } from 'react';
import { useStore } from '../store';
import { useConflictStore } from '../store/conflictStore';
import type { GitRemote } from '../store/types';
import { invoke } from '../lib/transport';
import { PhosphorIcon } from './PhosphorIcon';
import {
  GitBranchIcon,
  ArrowClockwiseIcon as RefreshIcon,
  CheckIcon as Tick02Icon,
  PlusIcon as Add01Icon,
  ArrowUpIcon as ArrowUp02Icon,
  ArrowDownIcon as ArrowDown02Icon,
  MinusIcon as MinusSignIcon,
  ArrowUUpLeftIcon as UndoIcon,
  CaretUpIcon as ArrowUp01Icon,
  CaretDownIcon as ArrowDown01Icon,
  ArrowLeftIcon as ArrowLeft01Icon,
  ListIcon as ListViewIcon,
  MagnifyingGlassIcon as Search01Icon,
  ArrowUpRightIcon as ArrowUpRight01Icon,
  CaretDownIcon as ChevronDownIcon,
  CaretUpIcon as ChevronUpIcon,
  XIcon as Cancel01Icon,
  MagicWandIcon as MagicWand01Icon,
  GitMergeIcon,
  GitCommitIcon,
  TagIcon as Tag01Icon,
  StackIcon as Layers01Icon,
  GlobeIcon as Globe02Icon,
  TrashIcon as Delete01Icon,
  CopyIcon as Copy01Icon,
  ArrowsDownUpIcon as ArrowUpDownIcon,
  WarningCircleIcon as AlertCircleIcon,
  LightningIcon as FlashIcon,
  CodeIcon,
} from '@phosphor-icons/react';
import { getBlame } from '../lib/api/zed_git';
import type { BlameEntry } from '../lib/api/zed_git';
import { fsExists, fsDeletePath } from '../lib/api/files';
import type { ConflictFile, ConflictRegion } from '../lib/api/git';
import {
  computeLanes,
  parseCommitMessage,
  parseMergeSubject,
  parseRichLogLine,
  type ParsedCommit,
} from '../lib/git/lanes';

const FONTS = {
  sans: "'Inter', -apple-system, BlinkMacSystemFont, 'Segoe UI', sans-serif",
  mono: "'JetBrains Mono', ui-monospace, Consolas, monospace",
};

interface Hunk {
  header: string; lines: string[]; oldStart: number; newStart: number; idx: number;
}

type GitView = 'graph' | 'changes' | 'stash' | 'remotes' | 'tags';

const LANE_COLORS = [
  'var(--info)', 'var(--accent-2)', 'var(--warning)', 'var(--success)', 'var(--error)',
  'color-mix(in srgb, var(--info) 60%, var(--accent-2))',
  'color-mix(in srgb, var(--error) 55%, var(--accent-2))',
  'color-mix(in srgb, var(--success) 70%, var(--warning))',
  'color-mix(in srgb, var(--warning) 70%, var(--error))',
  'color-mix(in srgb, var(--success) 55%, var(--info))',
  'color-mix(in srgb, var(--error) 60%, var(--warning))',
  'color-mix(in srgb, var(--info) 40%, var(--success))',
  'color-mix(in srgb, var(--accent-2) 70%, var(--success))',
  'color-mix(in srgb, var(--warning) 80%, var(--accent-2))',
  'color-mix(in srgb, var(--accent-2) 55%, var(--error))',
];
const laneColor = (l: number) => LANE_COLORS[l % LANE_COLORS.length];

const errText = (e: unknown) => (e instanceof Error ? e.message : String(e ?? 'unknown error'));

/** Payload the destructive-action cards hand to the shared confirm dialog. */
interface ConfirmState {
  title: string;
  message: string;
  confirmLabel?: string;
  danger?: boolean;
  onConfirm: () => void;
}

const GRAPH_ROW_H = 54;
const LANE_W = 16;
const DOT_R = 4.5;
const GRAPH_PADDING = 10;

function getTagStyles(tag: string) {
  // Colours are derived from semantic tokens, never a fixed palette: the Git
  // panel is used in all 16 themes, and the old dark-only literals made the
  // commit tags invisible on the light half.
  const tone = (token: string, strength = 10) => ({
    bg: `color-mix(in srgb, ${token} ${strength}%, transparent)`,
    border: `color-mix(in srgb, ${token} 28%, transparent)`,
    color: token,
  });
  switch (tag) {
    case 'feat': return tone('var(--success)');
    case 'fix': return tone('var(--error)');
    case 'refactor': case 'style': return tone('var(--accent-2)');
    case 'docs': return tone('var(--info)');
    case 'test': return tone('var(--warning)');
    case 'perf': return tone('var(--warning)', 15);
    default: return { bg: 'var(--overlay-hover)', border: 'var(--border)', color: 'var(--text-muted)' };
  }
}

/** Path of the git index lock for a working dir: <dir>\.git\index.lock */
function gitLockPath(dir: string): string {
  const sep = dir.includes('\\') ? '\\' : '/';
  const base = dir.replace(/[\\/]+$/, '');
  return `${base}${sep}.git${sep}index.lock`;
}

function parseHunks(lines: string[]): Hunk[] {
  const hunks: Hunk[] = [];
  let cur: Hunk | null = null;
  for (const line of lines) {
    if (line.startsWith('@@')) {
      if (cur) hunks.push(cur);
      const m = line.match(/@@ -(\d+)(?:,\d+)? \+(\d+)/);
      cur = { header: line, lines: [line], oldStart: m ? parseInt(m[1]) : 0, newStart: m ? parseInt(m[2]) : 0, idx: hunks.length };
    } else if (cur) cur.lines.push(line);
  }
  if (cur) hunks.push(cur);
  return hunks;
}

function buildPatch(diffLines: string[], hunkLines: string[]): string {
  const header: string[] = [];
  for (const l of diffLines) { if (l.startsWith('@@')) break; header.push(l); }
  return [...header, ...hunkLines].join('\n') + '\n';
}

/* ─── Styled components ─── */

const pillBtn: React.CSSProperties = {
  padding: '4px 10px', fontSize: 'var(--font-2xs)', fontWeight: 500, borderRadius: 6,
  border: '1px solid var(--border-subtle)', background: 'var(--overlay-hover)',
  color: 'var(--text-muted)', cursor: 'pointer', transition: 'all 0.15s',
  fontFamily: FONTS.sans, display: 'flex', alignItems: 'center', gap: 5,
};

const iconBtn = (active: boolean): React.CSSProperties => ({
  width: 26, height: 26, display: 'flex', alignItems: 'center', justifyContent: 'center',
  border: 'none',
  borderRadius: 6, background: active ? 'color-mix(in srgb, var(--accent) 12%, transparent)' : 'transparent',
  color: active ? 'var(--accent)' : 'var(--text-dim)',
  cursor: 'pointer', transition: 'all 0.15s',
});

const spinner = <span style={{ display: 'inline-block', animation: 'spinAnim 0.8s linear infinite', fontSize: 'inherit' }}>◌</span>;

/* ─── Main component ─── */

export default function GitPanel({ isExpanded = false, onToggleExpand }: { isExpanded?: boolean; onToggleExpand?: () => void }) {
  const gitLogRich = useStore(s => s.gitLogRich);
  const gitFileList = useStore(s => s.gitFileList);
  const gitDiffLines = useStore(s => s.gitDiffLines);
  const gitBranches = useStore(s => s.gitBranches);
  const gitActiveFile = useStore(s => s.gitActiveFile);
  const currentDir = useStore(s => s.currentDir);
  const gitStatus = useStore(s => s.gitStatus);
  const gitRemotes = useStore(s => s.gitRemotes);
  const gitStashes = useStore(s => s.gitStashes);

  const loadGitDiff = useStore(s => s.loadGitDiff);
  const stageFile = useStore(s => s.stageFile);
  const unstageFile = useStore(s => s.unstageFile);
  const commitChanges = useStore(s => s.commitChanges);
  const gitPush = useStore(s => s.gitPush);
  const gitPull = useStore(s => s.gitPull);
  const gitFetch = useStore(s => s.gitFetch);
  const addNotification = useStore(s => s.addNotification);

  const [view, setView] = useState<GitView>('graph');
  const [commitMsg, setCommitMsg] = useState('');
  const [refreshing, setRefreshing] = useState(false);
  const [loading, setLoading] = useState(true);
  const [showDiff, setShowDiff] = useState(false);
  const [searchQuery, setSearchQuery] = useState('');
  const [mergesOnly, setMergesOnly] = useState(false);
  const [showSearch, setShowSearch] = useState(false);
  const [pushing, setPushing] = useState(false);
  const [pulling, setPulling] = useState(false);
  const [fetching, setFetching] = useState(false);
  const searchRef = useRef<HTMLInputElement>(null);
  const [isFirstLoad, setIsFirstLoad] = useState(true);
  const [gitTags, setGitTags] = useState<string[]>([]);
  const [blameEntries, setBlameEntries] = useState<BlameEntry[] | null>(null);
  const [blameLoading, setBlameLoading] = useState(false);

  const [ctxMenu, setCtxMenu] = useState<{ x: number; y: number; commit: ParsedCommit } | null>(null);
  const [pendingOp, setPendingOp] = useState<string | null>(null);
  const [confirmState, setConfirmState] = useState<ConfirmState | null>(null);

  // Stale git-lock recovery: the store pipeline swallows refresh errors
  // (console only), so we probe git ourselves and surface an inline recovery
  // card when every command dies on index.lock.
  type StaleLockSource = 'repo-check' | 'status';
  const [staleLock, setStaleLock] = useState<{ lockPath: string; source: StaleLockSource } | null>(null);
  const [removingLock, setRemovingLock] = useState(false);
  // Panel-load failure. The store keeps serving the last good payload, so a
  // dead backend is otherwise indistinguishable from "still loading".
  const [loadError, setLoadError] = useState<string | null>(null);
  const notifiedError = useRef<string | null>(null);

  const reportLoadError = useCallback((what: string, e: unknown) => {
    const detail = errText(e);
    setLoadError(`${what} failed: ${detail}`);
    if (notifiedError.current === detail) return;
    notifiedError.current = detail;
    addNotification(`Git ${what} failed — ${detail}`, 'error');
  }, [addNotification]);

  const loadTags = useCallback(async () => {
    try {
      const tags = await invoke<string[]>('git_tags', { dir: currentDir });
      setGitTags(tags);
    } catch (e) {
      // Tags are a secondary view - a failure here must not blank the panel,
      // but the user still needs to know the list is empty *because* it failed.
      addNotification(`Could not load tags — ${errText(e)}`, 'error');
    }
  }, [currentDir, addNotification]);

  // `isFirstLoad` is read through a ref rather than depended on: it flips to
  // false as soon as the first status payload lands, which is exactly the effect
  // below, so listing it would make every first load run a second refresh
  // (one more `git_status` + `git_tags` round trip) for a state that is only
  // read on the way in.
  const isFirstLoadRef = useRef(isFirstLoad);
  useEffect(() => { isFirstLoadRef.current = isFirstLoad; }, [isFirstLoad]);

  // Soft refresh: coalesced (debounced + in-flight deduped + hash-gated) via
  // the store pipeline. Safe to call from effects on every mount/dir change.
  // Conflicts ride along: they are not in `git_status`'s payload (only the count
  // is), so the panel asks for them itself.
  const refreshConflicts = useCallback(() => {
    void useConflictStore.getState().refresh(currentDir);
  }, [currentDir]);

  // A merge that stops on a conflict is the moment the conflicts section
  // becomes the most useful thing in this panel, so it is also the view shown.
  const showConflicts = useCallback(() => {
    setView('changes');
    refreshConflicts();
  }, [refreshConflicts]);

  const softRefresh = useCallback(() => {
    setRefreshing(true);
    if (isFirstLoadRef.current) setLoading(true);
    useStore.getState().refreshGit(currentDir);
    refreshConflicts();
    void loadTags();
  }, [currentDir, loadTags, refreshConflicts]);

  // Hard refresh: bypasses the hash gate - use after mutations.
  const forceRefresh = () => {
    setRefreshing(true);
    useStore.getState().forceRefreshGit(currentDir);
    refreshConflicts();
    void loadTags();
  };

  useEffect(() => { softRefresh(); }, [softRefresh]);
  useEffect(() => { if (showSearch) searchRef.current?.focus(); }, [showSearch]);

  // Probe git_is_repo + git_status directly: covers BOTH failure paths (repo
  // check and status read). Re-runs whenever a fresh gitStatus lands so the
  // card clears itself once the repo becomes healthy again.
  useEffect(() => {
    if (!currentDir) return;
    let cancelled = false;
    (async () => {
      let source: StaleLockSource = 'repo-check';
      try {
        const present = await invoke<boolean>('git_is_repo', { dir: currentDir });
        if (cancelled) return;
        if (!present) { setStaleLock(null); setLoadError(null); notifiedError.current = null; return; }
        source = 'status';
        await invoke('git_status', { dir: currentDir });
        if (cancelled) return;
        setStaleLock(null);
        setLoadError(null);
        notifiedError.current = null;
      } catch (e) {
        if (cancelled) return;
        if (/index\.lock/i.test(String(e ?? ''))) {
          setStaleLock({ lockPath: gitLockPath(currentDir), source });
        } else {
          setStaleLock(null);
          reportLoadError(source === 'status' ? 'status' : 'repository check', e);
        }
      }
    })();
    return () => { cancelled = true; };
  }, [currentDir, gitStatus, reportLoadError]);

  const handleRemoveStaleLock = async () => {
    if (!staleLock || removingLock) return;
    setRemovingLock(true);
    try {
      const exists = await fsExists(staleLock.lockPath).catch(() => false);
      if (exists) {
        await fsDeletePath(staleLock.lockPath, false);
      }
      setStaleLock(null);
      addNotification('Stale lock removed - refreshing repository…', 'success');
      useStore.getState().forceRefreshGit(currentDir);
      void loadTags();
    } catch (e) {
      addNotification(`Failed to remove stale lock: ${String(e)}`, 'error');
    } finally {
      setRemovingLock(false);
    }
  };

  // Spinners clear as soon as a fresh status payload lands (the store writes
  // it through even when the gate skips downstream loads), with a safety
  // timeout for failed/skipped probes.
  useEffect(() => {
    setRefreshing(false); setLoading(false); setIsFirstLoad(false);
  }, [gitStatus]);
  useEffect(() => {
    const t = setTimeout(() => { setRefreshing(false); setLoading(false); setIsFirstLoad(false); }, 1200);
    return () => clearTimeout(t);
  }, [currentDir]);

  useEffect(() => {
    if (!ctxMenu) return;
    const handler = () => setCtxMenu(null);
    document.addEventListener('mousedown', handler);
    return () => document.removeEventListener('mousedown', handler);
  }, [ctxMenu]);

  const handleCommit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!commitMsg.trim()) return;
    await commitChanges(commitMsg.trim());
    setCommitMsg('');
    forceRefresh();
  };

  const handlePush = async () => {
    if (pushing) return; setPushing(true);
    // The store already toasts and swallows its own git errors; this branch
    // only fires if it ever rethrows, so a rejection is never silent.
    try { await gitPush(); } catch (e) { addNotification(`Push failed — ${errText(e)}`, 'error'); } finally { setPushing(false); }
  };

  const handlePull = async () => {
    if (pulling) return; setPulling(true);
    try { await gitPull(); forceRefresh(); } catch (e) { addNotification(`Pull failed — ${errText(e)}`, 'error'); } finally { setPulling(false); }
  };

  const handleFetch = async () => {
    if (fetching) return; setFetching(true);
    try { await gitFetch(); forceRefresh(); } catch (e) { addNotification(`Fetch failed — ${errText(e)}`, 'error'); } finally { setFetching(false); }
  };

  const handleFileClick = (path: string) => { loadGitDiff(path); setShowDiff(true); };

  const stagedFiles = gitFileList.filter(f => f.x !== ' ' && f.x !== '?');
  const unstagedFiles = gitFileList.filter(f => f.x === ' ' || f.x === '?');

  const parsedCommits = useMemo(() => {
    const raw = gitLogRich.filter(Boolean).map(l => parseRichLogLine(l)).filter((c): c is ParsedCommit => c !== null);
    return computeLanes(raw);
  }, [gitLogRich]);

  const filteredCommits = useMemo(() => {
    let base = parsedCommits;
    if (mergesOnly) {
      base = base.filter((c) => c.parents.length > 1 || parseMergeSubject(c.message) !== null);
    }
    if (!searchQuery.trim()) return base;
    const q = searchQuery.toLowerCase();
    return base.filter(c => c.message.toLowerCase().includes(q) || c.hash.toLowerCase().startsWith(q) || c.author.toLowerCase().includes(q));
  }, [parsedCommits, searchQuery, mergesOnly]);

  const activeBranch = gitBranches.find(b => b.startsWith('*'))?.replace('*', '').trim().split(' ')[0] || gitStatus?.branch || 'detached';
  const gitRepoPresent = useStore(s => s.gitRepoPresent);
  const remoteUrl = gitRemotes?.[0]?.url as string | undefined;

  const localBranches = gitBranches.map(b => ({
    name: b.replace('*', '').trim().split(' ')[0],
    isActive: b.startsWith('*'),
    upstream: b.includes('  ') ? b.split('  ').slice(1).join('  ').trim() : '',
  }));

  const doDiscardFile = (path: string) => {
    setConfirmState({
      title: 'Discard Changes',
      message: `Discard local changes in "${path}"? This is permanent.`,
      confirmLabel: 'Discard', danger: true,
      onConfirm: async () => {
        try {
          await invoke('git_discard_file', { dir: currentDir, path });
          addNotification(`Discarded changes in ${path}`, 'success');
          forceRefresh();
          if (gitActiveFile === path) useStore.setState({ gitActiveFile: null, gitDiffLines: [] });
        } catch (e: unknown) { addNotification(`Discard failed: ${e}`, 'error'); }
      }
    });
  };

  const doCherryPick = async (hash: string) => {
    setPendingOp('cherry-pick:' + hash);
    try { await invoke('git_cherry_pick', { dir: currentDir, hash }); addNotification(`Cherry-picked ${hash.slice(0, 7)}`, 'success'); forceRefresh(); }
    catch (e: unknown) { addNotification(`Cherry-pick failed: ${e}`, 'error'); showConflicts(); } finally { setPendingOp(null); }
  };

  const doResetTo = async (hash: string, mode: string) => {
    setConfirmState({
      title: `Reset (${mode})`,
      message: `Reset current branch to ${hash.slice(0, 7)}? ${mode === 'hard' ? 'Will discard all uncommitted changes.' : ''}`,
      confirmLabel: 'Reset', danger: mode === 'hard',
      onConfirm: async () => {
        setPendingOp('reset:' + hash);
        try { await invoke('git_reset', { dir: currentDir, target: hash, mode }); addNotification(`Reset (${mode}) to ${hash.slice(0, 7)}`, 'success'); forceRefresh(); }
        catch (e: unknown) { addNotification(`Reset failed: ${e}`, 'error'); } finally { setPendingOp(null); }
      }
    });
  };

  const doMergeBranch = async (branch: string, noFf = true) => {
    setPendingOp('merge:' + branch);
    try { await invoke('git_merge_branch', { dir: currentDir, branch, noFf }); addNotification(`Merged ${branch}`, 'success'); forceRefresh(); }
    catch (e: unknown) {
      // A failed merge is usually a conflicted one, so the conflicts are read
      // again and shown - the section in Changes is the path out of it.
      addNotification(`Merge failed: ${e}`, 'error');
      showConflicts();
    } finally { setPendingOp(null); }
  };

  const doRebaseBranch = async (branch: string) => {
    setConfirmState({
      title: 'Rebase', message: `Rebase current branch onto "${branch}"? This rewrites history.`,
      confirmLabel: 'Rebase', danger: true,
      onConfirm: async () => {
        setPendingOp('rebase:' + branch);
        try { await invoke('git_rebase_branch', { dir: currentDir, branch }); addNotification(`Rebased onto ${branch}`, 'success'); forceRefresh(); }
        catch (e: unknown) { addNotification(`Rebase failed: ${e}`, 'error'); showConflicts(); } finally { setPendingOp(null); }
      }
    });
  };

  // Stale-lock recovery card takes precedence - a locked repo makes every
  // view (and the repo-present check itself) fail, so surface it first.
  if (staleLock) {
    return (
      <div style={{
        height: '100%', display: 'flex', alignItems: 'center', justifyContent: 'center',
        padding: 24, fontFamily: FONTS.sans,
      }}>
        <div style={{
          maxWidth: 380, width: '100%', display: 'flex', flexDirection: 'column', gap: 10,
          padding: 16, borderRadius: 10,
          border: '1px solid color-mix(in srgb, var(--warning) 30%, transparent)',
          background: 'color-mix(in srgb, var(--warning) 6%, transparent)',
        }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <PhosphorIcon icon={AlertCircleIcon} size={16} strokeWidth={1.5} color="var(--warning)" style={{ flexShrink: 0 }} />
            <span style={{ fontSize: 'var(--font-sm)', fontWeight: 500, color: 'var(--text-main)' }}>Git repository is locked</span>
          </div>
          <span style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', lineHeight: 1.55 }}>
            Git commands keep failing because a stale <code style={{ fontFamily: FONTS.mono, fontSize: 'var(--font-2xs)' }}>index.lock</code> is
            blocking the repository{staleLock.source === 'repo-check' ? ' (detected while checking the repo)' : ' (detected while reading status)'}.
            This usually means a previous git operation crashed.
          </span>
          <code style={{
            fontSize: 'var(--font-2xs)', fontFamily: FONTS.mono, color: 'var(--text-dim)',
            background: 'var(--bg-deep)', border: '1px solid var(--border-subtle)',
            borderRadius: 5, padding: '4px 8px', wordBreak: 'break-all',
          }}>{staleLock.lockPath}</code>
          <button onClick={handleRemoveStaleLock} disabled={removingLock} style={{
            ...pillBtn, justifyContent: 'center',
            borderColor: 'color-mix(in srgb, var(--warning) 35%, transparent)', background: 'color-mix(in srgb, var(--warning) 12%, transparent)',
            color: removingLock ? 'var(--text-dim)' : 'var(--warning)',
            cursor: removingLock ? 'default' : 'pointer', opacity: removingLock ? 0.6 : 1,
          }}>
            {removingLock ? spinner : <PhosphorIcon icon={Delete01Icon} size={12} strokeWidth={1.5} color="currentColor" />}
            Remove stale lock (advanced)
          </button>
          <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', lineHeight: 1.5 }}>
            Only proceed if no git operation is currently running - check terminals and agents first. Aleph will delete the leftover lock file and refresh this panel.
          </span>
        </div>
      </div>
    );
  }

  if (loadError) {
    return (
      <ErrorCard
        title="Git data unavailable"
        detail={loadError}
        actionLabel={refreshing ? 'Retrying…' : 'Retry'}
        busy={refreshing}
        onRetry={() => { setLoadError(null); forceRefresh(); }}
      />
    );
  }

  if (!gitRepoPresent) {
    return (
      <div style={{
        height: '100%', display: 'flex', alignItems: 'center', justifyContent: 'center',
        flexDirection: 'column', gap: 14,
        color: 'var(--text-muted)', padding: 40, textAlign: 'center',
      }}>
        <div style={{
          width: 56, height: 56, borderRadius: 14,
          background: 'color-mix(in srgb, var(--info) 6%, transparent)', border: '1px solid color-mix(in srgb, var(--info) 10%, transparent)',
          display: 'grid', placeItems: 'center',
        }}>
          <PhosphorIcon icon={GitBranchIcon} size={24} strokeWidth={1.5} color="var(--info)" />
        </div>
        <span style={{ fontSize: 'var(--font-md)', fontWeight: 500, color: 'var(--text-main)' }}>Not a git repository</span>
        <span style={{ fontSize: 'var(--font-xs)', color: 'var(--text-dim)', maxWidth: 280, lineHeight: 1.5 }}>
          Open a folder containing a Git repository to get started.
        </span>
      </div>
    );
  }

  return (
    <div style={{ height: '100%', display: 'flex', flexDirection: 'column', overflow: 'hidden', position: 'relative', fontFamily: FONTS.sans }}>
      <style>{`
        @keyframes spinAnim { from { transform: rotate(0deg); } to { transform: rotate(360deg); } }
        .git-row-enter { animation: rowEnter 0.25s cubic-bezier(0.16,1,0.3,1) both; }
        @keyframes rowEnter { from { opacity: 0; transform: translateX(-6px); } to { opacity: 1; transform: translateX(0); } }
        @keyframes ctxIn { from { opacity:0; transform:scale(0.95) translateY(-4px); } to { opacity:1; transform:scale(1) translateY(0); } }
        .git-header-actions button:hover { background: var(--overlay-hover) !important; color: var(--text-main) !important; }
        .git-file-row:hover .file-actions { opacity: 1 !important; }
        .git-file-row:focus-visible { outline: 2px solid var(--accent); outline-offset: -2px; }
      `}</style>

      {ctxMenu && (
        <CommitContextMenu commit={ctxMenu.commit} x={ctxMenu.x} y={ctxMenu.y}
          localBranches={localBranches.map(b => b.name).filter(b => b !== activeBranch)}
          pendingOp={pendingOp} onClose={() => setCtxMenu(null)}
          onCherryPick={doCherryPick} onResetTo={doResetTo}
          onMerge={doMergeBranch} onRebase={doRebaseBranch}
          onCopyHash={(h) => { navigator.clipboard.writeText(h); addNotification('Hash copied', 'info'); }}
          remoteUrl={remoteUrl}
        />
      )}

      {/* ── Header ── */}
      <div style={{ flexShrink: 0, borderBottom: '1px solid var(--border-subtle)' }}>
        {/* Branch row */}
        <div style={{ display: 'flex', alignItems: 'center', gap: 6, padding: '4px 12px 2px' }}>
          <div style={{
            display: 'flex', alignItems: 'center', gap: 8, flex: 1, minWidth: 0,
            padding: '4px 2px',
          }}>
            <PhosphorIcon icon={GitBranchIcon} size={14} strokeWidth={1.5} color="var(--accent)" style={{ flexShrink: 0 }} />
            <span style={{
              fontSize: 'var(--font-sm)', fontWeight: 500, color: 'var(--text-main)',
              overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap',
            }}>{activeBranch}</span>
            {gitStatus && (
              <span style={{ fontSize: 'var(--font-3xs)', fontFamily: FONTS.mono, color: 'var(--text-dim)', display: 'flex', gap: 5, marginLeft: 'auto', flexShrink: 0 }}>
                {gitStatus.staged > 0 && <span style={{ color: 'var(--success)' }}>+{gitStatus.staged}</span>}
                {gitStatus.modified > 0 && <span style={{ color: 'var(--warning)' }}>~{gitStatus.modified}</span>}
                {gitStatus.ahead > 0 && <span style={{ color: 'var(--info)', display: 'inline-flex', alignItems: 'center', gap: 2 }}><PhosphorIcon icon={ArrowUp01Icon} size={9} strokeWidth={2} color="currentColor" />{gitStatus.ahead}</span>}
                {gitStatus.behind > 0 && <span style={{ color: 'var(--error)', display: 'inline-flex', alignItems: 'center', gap: 2 }}><PhosphorIcon icon={ArrowDown01Icon} size={9} strokeWidth={2} color="currentColor" />{gitStatus.behind}</span>}
              </span>
            )}
          </div>

          <div className="git-header-actions" style={{ display: 'flex', gap: 3 }}>
            <button onClick={handlePull} disabled={pulling} title="Pull" style={iconBtn(false)}>
              {pulling ? spinner : <PhosphorIcon icon={ArrowDown02Icon} size={12} strokeWidth={1.5} color="currentColor" />}
            </button>
            <button onClick={handlePush} disabled={pushing} title="Push" style={iconBtn(false)}>
              {pushing ? spinner : <PhosphorIcon icon={ArrowUp02Icon} size={12} strokeWidth={1.5} color="currentColor" />}
            </button>
            <button onClick={handleFetch} disabled={fetching} title="Fetch" style={iconBtn(false)}>
              {fetching ? spinner : <PhosphorIcon icon={RefreshIcon} size={12} strokeWidth={1.5} color="currentColor" />}
            </button>
            <button onClick={async () => {
              if (blameLoading) return;
              if (blameEntries) { setBlameEntries(null); return; }
              if (!gitActiveFile) return;
              setBlameLoading(true);
              try { setBlameEntries(await getBlame(gitActiveFile)); }
              catch (e: unknown) { addNotification(`Blame failed: ${e}`, 'error'); }
              finally { setBlameLoading(false); }
            }} title="Blame" style={iconBtn(!!blameEntries)}>
              {blameLoading ? spinner : <PhosphorIcon icon={CodeIcon} size={12} strokeWidth={1.5} color="currentColor" />}
            </button>
            <button onClick={forceRefresh} title="Refresh" style={iconBtn(false)}>
              <PhosphorIcon icon={RefreshIcon} size={12} strokeWidth={1.5} color="currentColor" className={refreshing ? 'spin-anim' : ''} />
            </button>
            {onToggleExpand && (
              <button onClick={onToggleExpand} title={isExpanded ? "Collapse" : "Expand"} style={iconBtn(false)}>
                {isExpanded ? <PhosphorIcon icon={ArrowDown02Icon} size={12} strokeWidth={1.5} color="currentColor" /> : <PhosphorIcon icon={ArrowUp02Icon} size={12} strokeWidth={1.5} color="currentColor" />}
              </button>
            )}
          </div>
        </div>

        {/* Tab bar */}
        <div role="tablist" aria-label="Git views" style={{ display: 'flex', gap: 2, padding: '0 8px' }}>
          {([
            { id: 'graph' as GitView, label: 'Graph', icon: <PhosphorIcon icon={GitCommitIcon} size={12} strokeWidth={1.5} color="currentColor" />, badge: undefined },
            { id: 'changes' as GitView, label: 'Changes', icon: <PhosphorIcon icon={ListViewIcon} size={12} strokeWidth={1.5} color="currentColor" />, badge: gitFileList.length || undefined },
            { id: 'stash' as GitView, label: 'Stash', icon: <PhosphorIcon icon={Layers01Icon} size={12} strokeWidth={1.5} color="currentColor" />, badge: gitStashes.filter(s => !s.startsWith('(')).length || undefined },
            { id: 'remotes' as GitView, label: 'Remotes', icon: <PhosphorIcon icon={Globe02Icon} size={12} strokeWidth={1.5} color="currentColor" />, badge: undefined },
            { id: 'tags' as GitView, label: 'Tags', icon: <PhosphorIcon icon={Tag01Icon} size={12} strokeWidth={1.5} color="currentColor" />, badge: undefined },
          ] as const).map(tab => (
            <button key={tab.id} role="tab" aria-selected={view === tab.id}
              onClick={() => { setView(tab.id); setShowDiff(false); }}
              style={{
                display: 'flex', alignItems: 'center', gap: 6,
                padding: '8px 10px', fontSize: 'var(--font-xs)', fontWeight: view === tab.id ? 500 : 400,
                border: 'none', cursor: 'pointer',
                background: 'transparent',
                color: view === tab.id ? 'var(--text-main)' : 'var(--text-dim)',
                borderBottom: `1.5px solid ${view === tab.id ? 'var(--accent)' : 'transparent'}`,
                transition: 'color 0.15s ease, border-color 0.15s ease', whiteSpace: 'nowrap',
                opacity: view === tab.id ? 1 : 0.7,
                fontFamily: FONTS.sans,
              }}>
              {tab.icon}
              {tab.label}
              {tab.badge !== undefined && tab.badge > 0 && (
                <span style={{ fontSize: 'var(--font-3xs)', fontWeight: 500, padding: '0 5px', borderRadius: 999, background: 'var(--overlay-hover)', color: 'var(--text-muted)', lineHeight: 1.5, minWidth: 15, textAlign: 'center' }}>
                  {tab.badge}
                </span>
              )}
            </button>
          ))}
        </div>
      </div>

      {/* Search */}
      <div style={{ overflow: 'hidden', maxHeight: showSearch && view === 'graph' ? 44 : 0, transition: 'max-height 0.25s ease', flexShrink: 0 }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '6px 12px', borderBottom: '1px solid var(--border-subtle)', background: 'color-mix(in srgb, var(--bg-deep) 60%, transparent)' }}>
          <PhosphorIcon icon={Search01Icon} size={12} strokeWidth={1.5} color="var(--text-dim)" style={{ flexShrink: 0 }} />
          <input ref={searchRef} value={searchQuery} onChange={e => setSearchQuery(e.target.value)}
            placeholder="Search commits, authors, hashes…"
            style={{ flex: 1, background: 'transparent', border: 'none', outline: 'none', fontSize: 'var(--font-xs)', color: 'var(--text-main)', fontFamily: FONTS.sans }} />
          {searchQuery && <button onClick={() => setSearchQuery('')} style={{ background: 'none', border: 'none', cursor: 'pointer', color: 'var(--text-dim)', padding: 0 }}><PhosphorIcon icon={Cancel01Icon} size={11} strokeWidth={1.5} color="currentColor" /></button>}
          <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: FONTS.mono }}>{filteredCommits.length} results</span>
        </div>
      </div>

      {/* Blame overlay */}
      {blameEntries && <BlameView entries={blameEntries} onClose={() => setBlameEntries(null)} />}

      {/* ── Content ── */}
      <div style={{ flex: 1, overflow: 'hidden', position: 'relative' }}>
        {showDiff && gitActiveFile ? (
          <>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '6px 12px', borderBottom: '1px solid var(--border-subtle)', background: 'color-mix(in srgb, var(--bg-deep) 45%, transparent)', flexShrink: 0 }}>
              <button onClick={() => setShowDiff(false)} style={{
                ...pillBtn, fontSize: 'var(--font-2xs)', display: 'inline-flex', alignItems: 'center', gap: 4,
              }}>
                <PhosphorIcon icon={ArrowLeft01Icon} size={11} strokeWidth={1.75} color="currentColor" />
                Back
              </button>
              <span style={{ fontSize: 'var(--font-xs)', color: 'var(--text-dim)', fontFamily: FONTS.mono, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{gitActiveFile}</span>
            </div>
            <HunkDiffView lines={gitDiffLines} dir={currentDir}
              onRefresh={() => { forceRefresh(); if (gitActiveFile) loadGitDiff(gitActiveFile); }}
              addNotification={addNotification}
            />
          </>
        ) : view === 'graph' ? (
          <div style={{ height: '100%', display: 'flex', flexDirection: 'column' }}>
            <div style={{ display: 'flex', alignItems: 'center', gap: 6, padding: '5px 10px', borderBottom: '1px solid var(--border-subtle)', flexShrink: 0 }}>
              <button onClick={() => setShowSearch(s => !s)} style={iconBtn(showSearch)} title="Search"><PhosphorIcon icon={Search01Icon} size={11} strokeWidth={1.5} color="currentColor" /></button>
              <button onClick={() => setMergesOnly(m => !m)} style={{ ...pillBtn, padding: '2px 8px', background: mergesOnly ? 'color-mix(in srgb, var(--accent) 14%, transparent)' : 'transparent', color: mergesOnly ? 'var(--accent)' : 'var(--text-dim)' }} title="Show merge commits only">
                <PhosphorIcon icon={GitMergeIcon} size={11} strokeWidth={1.6} color="currentColor" />
                Merges
              </button>
              <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: FONTS.mono, marginLeft: 'auto' }}>
                {filteredCommits.length} commit{filteredCommits.length !== 1 ? 's' : ''}
              </span>
            </div>
            <div style={{ flex: 1, overflow: 'hidden' }}>
              <GraphView commits={filteredCommits} loading={loading} onContextMenu={(commit, x, y) => setCtxMenu({ commit, x, y })} pendingOp={pendingOp} />
            </div>
          </div>
        ) : view === 'changes' ? (
          <ChangesView loading={loading} stagedFiles={stagedFiles} unstagedFiles={unstagedFiles}
            gitActiveFile={gitActiveFile} stageFile={stageFile} unstageFile={unstageFile}
            discardFile={doDiscardFile} onFileClick={handleFileClick}
            commitMsg={commitMsg} setCommitMsg={setCommitMsg} onCommit={handleCommit}
          />
        ) : view === 'stash' ? (
          <StashView stashes={gitStashes} currentDir={currentDir} addNotification={addNotification} onRefresh={forceRefresh} showConfirm={setConfirmState} />
        ) : view === 'remotes' ? (
          <RemotesView remotes={gitRemotes} currentDir={currentDir} addNotification={addNotification} onRefresh={forceRefresh} showConfirm={setConfirmState} />
        ) : (
          <TagsView tags={gitTags} currentDir={currentDir} addNotification={addNotification} onRefresh={loadTags} />
        )}
      </div>

      {confirmState && (
        <ConfirmModal title={confirmState.title} message={confirmState.message}
          confirmLabel={confirmState.confirmLabel} danger={confirmState.danger}
          onConfirm={() => { confirmState.onConfirm(); setConfirmState(null); }}
          onCancel={() => setConfirmState(null)}
        />
      )}
    </div>
  );
}

/* ─── Commit Context Menu ─── */

function CommitContextMenu({ commit, x, y, localBranches, pendingOp, onClose, onCherryPick, onResetTo, onMerge, onRebase, onCopyHash, remoteUrl }: {
  commit: ParsedCommit; x: number; y: number; localBranches: string[];
  pendingOp: string | null; onClose: () => void;
  onCherryPick: (hash: string) => void; onResetTo: (hash: string, mode: string) => void;
  onMerge: (branch: string, noFf?: boolean) => void; onRebase: (branch: string) => void;
  onCopyHash: (hash: string) => void; remoteUrl?: string;
}) {
  const [showResetMenu, setShowResetMenu] = useState(false);
  const [showMergeMenu, setShowMergeMenu] = useState(false);
  const [showRebaseMenu, setShowRebaseMenu] = useState(false);
  const openUrl = remoteUrl?.replace(/\.git$/, '').replace('git@github.com:', 'https://github.com/').replace('git@gitlab.com:', 'https://gitlab.com/') + `/commit/${commit.hash}`;

  return (
    <div style={{
      position: 'fixed', left: Math.min(x, window.innerWidth - 210), top: Math.min(y, window.innerHeight - 320), zIndex: 9999,
      background: 'var(--bg-panel)', border: '1px solid var(--border-subtle)', borderRadius: 10,
      boxShadow: '0 20px 60px color-mix(in srgb, var(--bg-deep) 70%, transparent)', padding: 4, width: 200,
      animation: 'ctxIn 0.15s cubic-bezier(0.16, 1, 0.3, 1)',
    }} onMouseDown={e => e.stopPropagation()}>
      <div style={{ padding: '6px 10px 4px', borderBottom: '1px solid var(--border-subtle)', marginBottom: 4 }}>
        <div style={{ fontSize: 'var(--font-xs)', fontWeight: 500, color: 'var(--text-main)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{commit.message.slice(0, 42)}</div>
        <div style={{ fontSize: 'var(--font-3xs)', color: 'var(--info)', fontFamily: FONTS.mono, marginTop: 1 }}>{commit.hash.slice(0, 7)}</div>
      </div>

      <CtxItem icon={<PhosphorIcon icon={Copy01Icon} size={13} strokeWidth={1.5} color="currentColor" />} label="Copy hash" onClick={() => { onCopyHash(commit.hash); onClose(); }} />
      {openUrl &&       <CtxItem icon={<PhosphorIcon icon={ArrowUpRight01Icon} size={13} strokeWidth={1.5} color="currentColor" />} label="Open in browser" onClick={() => {
        invoke('open_external_url', { url: openUrl })
          .catch((e) => useStore.getState().addNotification(`Could not open browser — ${errText(e)}`, 'error'));
        onClose();
      }} />}

      <div style={{ height: 1, background: 'var(--border-subtle)', margin: '3px 6px' }} />

      <CtxItem icon={<PhosphorIcon icon={FlashIcon} size={13} strokeWidth={1.5} color="currentColor" />} label="Cherry-pick" loading={pendingOp === `cherry-pick:${commit.hash}`} onClick={() => { onClose(); onCherryPick(commit.hash); }} />

      <div style={{ position: 'relative' }} onMouseEnter={() => setShowResetMenu(true)} onMouseLeave={() => setShowResetMenu(false)}>
        <CtxItem icon={<PhosphorIcon icon={UndoIcon} size={13} strokeWidth={1.5} color="currentColor" />} label="Reset to…" hasSubmenu />
        {showResetMenu && (
          <div style={{ position: 'absolute', left: '100%', top: 0, background: 'var(--bg-panel)', border: '1px solid var(--border-subtle)', borderRadius: 'var(--radius-sm)', padding: 4, width: 150, boxShadow: 'var(--elevation-modal)' }}>
            {(['soft', 'mixed', 'hard'] as const).map(mode => (
              <CtxItem key={mode} icon={<PhosphorIcon icon={ArrowUpDownIcon} size={12} strokeWidth={1.5} color="currentColor" />} label={`Reset --${mode}`}
                loading={pendingOp === `reset:${commit.hash}`} danger={mode === 'hard'}
                onClick={() => { onClose(); onResetTo(commit.hash, mode); }} />
            ))}
          </div>
        )}
      </div>

      {localBranches.length > 0 && <>
        <div style={{ position: 'relative' }} onMouseEnter={() => setShowMergeMenu(true)} onMouseLeave={() => setShowMergeMenu(false)}>
          <CtxItem icon={<PhosphorIcon icon={GitMergeIcon} size={13} strokeWidth={1.5} color="currentColor" />} label="Merge branch…" hasSubmenu />
          {showMergeMenu && (
            <div style={{ position: 'absolute', left: '100%', top: 0, background: 'var(--bg-panel)', border: '1px solid var(--border-subtle)', borderRadius: 'var(--radius-sm)', padding: 4, maxWidth: 180, maxHeight: 200, overflowY: 'auto', boxShadow: 'var(--elevation-modal)' }}>
              {localBranches.slice(0, 10).map(b => (
                <CtxItem key={b} icon={<PhosphorIcon icon={GitBranchIcon} size={12} strokeWidth={1.5} color="currentColor" />} label={b} loading={pendingOp === `merge:${b}`} onClick={() => { onClose(); onMerge(b); }} />
              ))}
            </div>
          )}
        </div>
        <div style={{ position: 'relative' }} onMouseEnter={() => setShowRebaseMenu(true)} onMouseLeave={() => setShowRebaseMenu(false)}>
          <CtxItem icon={<PhosphorIcon icon={ArrowUpDownIcon} size={13} strokeWidth={1.5} color="currentColor" />} label="Rebase onto…" hasSubmenu />
          {showRebaseMenu && (
            <div style={{ position: 'absolute', left: '100%', top: 0, background: 'var(--bg-panel)', border: '1px solid var(--border-subtle)', borderRadius: 'var(--radius-sm)', padding: 4, maxWidth: 180, maxHeight: 200, overflowY: 'auto', boxShadow: 'var(--elevation-modal)' }}>
              {localBranches.slice(0, 10).map(b => (
                <CtxItem key={b} icon={<PhosphorIcon icon={GitBranchIcon} size={12} strokeWidth={1.5} color="currentColor" />} label={b} loading={pendingOp === `rebase:${b}`} onClick={() => { onClose(); onRebase(b); }} />
              ))}
            </div>
          )}
        </div>
      </>}
    </div>
  );
}

function CtxItem({ icon, label, onClick, danger, loading, hasSubmenu }: {
  icon: React.ReactNode; label: string; onClick?: () => void;
  danger?: boolean; loading?: boolean; hasSubmenu?: boolean;
}) {
  return (
    <button onClick={onClick} style={{
      width: '100%', display: 'flex', alignItems: 'center', gap: 8, padding: '7px 8px',
      background: 'transparent', border: 'none', cursor: 'pointer', borderRadius: 6,
      color: danger ? 'var(--error)' : 'var(--text-main)', fontSize: 'var(--font-xs)', fontFamily: FONTS.sans,
      transition: 'background 0.1s', textAlign: 'left',
    }}
      onMouseEnter={e => (e.currentTarget.style.background = 'var(--border-subtle)')}
      onMouseLeave={e => (e.currentTarget.style.background = 'transparent')}
    >
      {loading ? <span style={{ animation: 'spinAnim 0.8s linear infinite', display: 'inline-block' }}>◌</span> : icon}
      <span style={{ flex: 1 }}>{label}</span>
      {hasSubmenu && <PhosphorIcon icon={ChevronDownIcon} size={10} strokeWidth={1.5} color="currentColor" style={{ transform: 'rotate(-90deg)', opacity: 0.4 }} />}
    </button>
  );
}

/* ─── Graph View ─── */

const GraphView = React.memo(function GraphView({ commits, loading, onContextMenu, pendingOp }: {
  commits: ParsedCommit[]; loading: boolean;
  onContextMenu: (commit: ParsedCommit, x: number, y: number) => void;
  pendingOp: string | null;
}) {
  if (loading && commits.length === 0) return <div style={{ height: '100%', overflowY: 'auto' }}>{skeleton(8)}</div>;
  if (commits.length === 0) return (
    <div style={{ height: '100%', display: 'flex', alignItems: 'center', justifyContent: 'center', flexDirection: 'column', gap: 10, color: 'var(--text-dim)' }}>
      <PhosphorIcon icon={GitCommitIcon} size={32} strokeWidth={1.5} color="currentColor" style={{ opacity: 0.3 }} />
      <span style={{ fontSize: 'var(--font-sm)', color: 'var(--text-muted)' }}>No commits found</span>
    </div>
  );

  const maxLane = Math.max(...commits.map(c => Math.max(c.lane, c.incoming.length, c.outgoing.length)));
  const svgW = (maxLane + 1) * LANE_W + GRAPH_PADDING;

  return (
    <div style={{ height: '100%', overflowY: 'auto', overflowX: 'hidden' }}>
      {commits.map((commit, i) => {
        const color = laneColor(commit.lane);
        const cx = commit.lane * LANE_W + LANE_W / 2;
        const cy = GRAPH_ROW_H / 2;
        const isPending = pendingOp?.includes(commit.hash);

        return (
          <div key={commit.hash + i} style={{
            display: 'flex', alignItems: 'stretch',
            borderBottom: '1px solid var(--overlay-hover)',
            cursor: 'pointer', position: 'relative', height: GRAPH_ROW_H,
            boxSizing: 'border-box', overflow: 'hidden',
          }}
            onMouseEnter={e => (e.currentTarget.style.background = 'var(--overlay-hover)')}
            onMouseLeave={e => (e.currentTarget.style.background = 'transparent')}
            onClick={() => navigator.clipboard.writeText(commit.hash)}
            onContextMenu={e => { e.preventDefault(); onContextMenu(commit, e.clientX, e.clientY); }}
          >
            {/* SVG Graph */}
            <div style={{ width: svgW, flexShrink: 0, position: 'relative' }}>
              <svg width={svgW} height={GRAPH_ROW_H} style={{ display: 'block', overflow: 'visible' }}>
                {commit.incoming.map((hash, laneIdx) => {
                  if (!hash) return null;
                  const sx = laneIdx * LANE_W + LANE_W / 2;
                  const isTarget = hash === commit.hash;
                  const endX = isTarget ? cx : sx;
                  const d = `M ${sx} 0 C ${sx} ${cy / 2}, ${endX} ${cy / 2}, ${endX} ${cy}`;
                  return <path key={`in-${laneIdx}`} d={d} fill="none" stroke={laneColor(laneIdx)} strokeWidth={2} strokeLinecap="round" opacity={isTarget ? 0.85 : 0.25} />;
                })}
                {commit.outgoing.map((hash, laneIdx) => {
                  if (!hash) return null;
                  if (commit.incoming[laneIdx] === hash) {
                    const x = laneIdx * LANE_W + LANE_W / 2;
                    return <line key={`pass-${laneIdx}`} x1={x} y1={cy} x2={x} y2={GRAPH_ROW_H} stroke={laneColor(laneIdx)} strokeWidth={2} strokeLinecap="round" opacity={0.25} />;
                  }
                  return null;
                })}
                {commit.parents.map((pHash, pi) => {
                  const outIdx = commit.outgoing.indexOf(pHash);
                  if (outIdx === -1) return null;
                  const endX = outIdx * LANE_W + LANE_W / 2;
                  const d = `M ${cx} ${cy} C ${cx} ${cy + cy / 2}, ${endX} ${cy + cy / 2}, ${endX} ${GRAPH_ROW_H}`;
                  return <path key={`out-${pi}`} d={d} fill="none" stroke={laneColor(outIdx)} strokeWidth={2} strokeLinecap="round" opacity={0.85} />;
                })}
                {i === 0 && (
                  <>
                    <circle cx={cx} cy={cy} r={DOT_R + 9} fill={color} opacity={0.06} />
                    <circle cx={cx} cy={cy} r={DOT_R + 5} fill={color} opacity={0.1} />
                  </>
                )}
                <circle cx={cx} cy={cy} r={commit.parents.length > 1 ? DOT_R + 1 : i === 0 ? DOT_R + 1.5 : DOT_R}
                  fill={isPending ? 'var(--warning)' : commit.parents.length > 1 ? 'var(--bg-surface)' : color}
                  stroke={commit.parents.length > 1 ? color : i === 0 ? 'var(--bg-surface)' : 'var(--border-subtle)'}
                  strokeWidth={commit.parents.length > 1 ? 2.2 : i === 0 ? 2.5 : 1.5}
                  style={isPending ? { animation: 'spinAnim 1s linear infinite' } : {}}
                />
              </svg>
            </div>

            {/* Commit text */}
            <div style={{ flex: 1, padding: '0 10px 0 4px', minWidth: 0, display: 'flex', flexDirection: 'column', justifyContent: 'center' }}>
              <div style={{ fontSize: 'var(--font-xs)', fontWeight: 450, color: 'var(--text-main)', whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis', marginBottom: 4, display: 'flex', alignItems: 'center', gap: 5 }}>
                {commit.refs.length > 0 && (
                  <span style={{ display: 'inline-flex', gap: 3, flexShrink: 0 }}>
                    {commit.refs.map((ref, ri) => {
                      const isHead = ref.includes('HEAD');
                      const isRemote = ref.startsWith('origin/') || ref.includes('/');
                      const tagRef = ref.match(/^tag: (.+)$/);
                      return (
                        <span key={ri} style={{
                          fontSize: 'var(--font-3xs)', fontWeight: 500, padding: '1px 5px', borderRadius: 'var(--radius-sm)',
                          background: isHead ? `${color}22` : tagRef ? 'color-mix(in srgb, var(--warning) 10%, transparent)' : isRemote ? 'var(--border-subtle)' : 'var(--border-subtle)',
                          color: isHead ? color : tagRef ? 'var(--warning)' : isRemote ? 'var(--info)' : 'var(--text-muted)',
                          border: `1px solid ${isHead ? `${color}44` : tagRef ? 'color-mix(in srgb, var(--warning) 20%, transparent)' : 'var(--border-subtle)'}`,
                          whiteSpace: 'nowrap',
                        }}>
                          {(tagRef ? tagRef[1] : ref.replace('HEAD -> ', '')).slice(0, 26)}
                        </span>
                      );
                    })}
                  </span>
                )}
                {commit.parents.length > 1 && (
                  <span style={{ fontSize: 'var(--font-3xs)', fontWeight: 500, padding: '1px 5px', borderRadius: 4, background: 'color-mix(in srgb, var(--info) 12%, transparent)', color: 'var(--info)', flexShrink: 0 }}>
                    merge
                  </span>
                )}
                {(() => {
                  const parsed = parseCommitMessage(commit.message);
                  if (parsed) {
                    const s = getTagStyles(parsed.tag);
                    return <><span style={{ fontSize: 'var(--font-3xs)', fontWeight: 500, padding: '1px 5px', borderRadius: 4, background: s.bg, border: `1px solid ${s.border}`, color: s.color, textTransform: 'uppercase', flexShrink: 0 }}>{parsed.tag}</span><span style={{ overflow: 'hidden', textOverflow: 'ellipsis' }}>{parsed.text}</span></>;
                  }
                  return <span style={{ overflow: 'hidden', textOverflow: 'ellipsis' }}>{commit.message}</span>;
                })()}
              </div>

              <div style={{ display: 'flex', alignItems: 'center', gap: 10, fontSize: 'var(--font-2xs)', color: 'var(--text-dim)' }}>
                <span style={{ fontFamily: FONTS.mono, opacity: 0.5 }}>{commit.hash.slice(0, 7)}</span>
                <span>{commit.author}</span>
                <span style={{ fontFamily: FONTS.mono }}>{commit.date}</span>
                {(commit.insertions > 0 || commit.deletions > 0) && (
                  <span style={{ marginLeft: 'auto', fontFamily: FONTS.mono, display: 'flex', gap: 5 }}>
                    {commit.insertions > 0 && <span style={{ color: 'var(--success)' }}>+{commit.insertions}</span>}
                    {commit.deletions > 0 && <span style={{ color: 'var(--error)' }}>-{commit.deletions}</span>}
                  </span>
                )}
              </div>
            </div>
          </div>
        );
      })}
    </div>
  );
});

/* ─── Changes View ─── */

const ChangesView = React.memo(function ChangesView({ stagedFiles, unstagedFiles, gitActiveFile, stageFile, unstageFile, discardFile, onFileClick, commitMsg, setCommitMsg, onCommit, loading }: {
  stagedFiles: { path: string; x: string; y: string }[];
  unstagedFiles: { path: string; x: string; y: string }[];
  gitActiveFile: string | null; stageFile: (p: string) => void;
  unstageFile: (p: string) => void; discardFile: (p: string) => void;
  onFileClick: (p: string) => void; commitMsg: string;
  setCommitMsg: (v: string) => void; onCommit: (e: React.FormEvent) => void; loading: boolean;
}) {
  const [generating, setGenerating] = useState(false);
  const currentDir = useStore(s => s.currentDir);
  const profile = useStore(s => s.profile);
  const stageAll = () => stageFile('.');

  const handleGenerate = async (e: React.MouseEvent) => {
    e.preventDefault();
    if (generating) return;
    const notify = useStore.getState().addNotification;
    const targetFiles = stagedFiles.length > 0 ? stagedFiles : unstagedFiles;
    if (targetFiles.length === 0) { notify('No changed files to summarize.', 'info'); return; }

    const hasKey = profile?.aiEditApiKey && profile.aiEditApiKey.trim().length > 0;
    if (!hasKey) {
      const confirmSetup = window.confirm('No AI Provider API key configured.\n\nWould you like to open Settings to set up your API key?');
      if (confirmSetup) window.dispatchEvent(new CustomEvent('haru:open-settings'));
      return;
    }

    setGenerating(true);
    setCommitMsg('Generating...');
    try {
      let fullDiff = '';
      let diffFailures = 0;
      for (const f of targetFiles.slice(0, 15)) {
        try { const lines: string[] = await invoke('git_diff', { dir: currentDir, path: f.path }); fullDiff += `--- a/${f.path}\n+++ b/${f.path}\n${lines.join('\n')}\n\n`; }
        catch (e) { diffFailures++; notify(`Could not read diff for ${f.path} — ${errText(e)}`, 'error'); }
      }
      if (diffFailures === targetFiles.length) throw new Error('no diffs could be read');
      const { generateCommitMessage } = await import('../lib/agent/context');
      const msg = await generateCommitMessage(fullDiff, targetFiles);
      if (msg) setCommitMsg(msg); else throw new Error('Empty commit message');
    } catch (err: unknown) {
      setCommitMsg('');
      const e = err as { message?: unknown } | null;
      notify(`Could not generate a commit message — ${(typeof e?.message === 'string' && e.message) || String(err)}`, 'error');
    }
    finally { setGenerating(false); }
  };

  if (loading && stagedFiles.length === 0 && unstagedFiles.length === 0) {
    return <div style={{ height: '100%', overflowY: 'auto' }}>{skeleton(8)}</div>;
  }

  return (
    <div style={{ display: 'flex', flexDirection: 'column', height: '100%', overflow: 'hidden' }}>
      {/* Conflicts first: an unresolved merge is the one thing in this view that
          blocks every other action here. */}
      <ConflictsSection />
      {/* Commit form */}
      <form onSubmit={onCommit} style={{ padding: '12px 14px', borderBottom: '1px solid var(--border-subtle)', flexShrink: 0 }}>
        <div style={{ position: 'relative' }}>
          <textarea placeholder="Commit message… (Ctrl+Enter to commit)"
            value={commitMsg} onChange={e => setCommitMsg(e.target.value)}
            onKeyDown={e => { if (e.key === 'Enter' && (e.ctrlKey || e.metaKey)) { e.preventDefault(); onCommit(e); } }}
            rows={2} disabled={generating}
            style={{
              width: '100%', padding: '9px 34px 9px 10px', fontSize: 'var(--font-sm)', resize: 'none',
              border: 'none', borderRadius: 'var(--radius-sm)',
              background: 'var(--bg-surface)', color: 'var(--text-main)', outline: 'none',
              boxShadow: 'inset 0 0 0 1px var(--border-subtle)',
              fontFamily: FONTS.sans, lineHeight: 1.5, boxSizing: 'border-box',
            }}
          />
          <button type="button" disabled={generating} onClick={handleGenerate} style={{
            position: 'absolute', right: 7, top: 7, width: 26, height: 26,
            display: 'flex', alignItems: 'center', justifyContent: 'center',
            background: 'transparent', border: 'none', color: generating ? 'var(--text-muted)' : 'color-mix(in srgb, var(--accent-purple) 70%, transparent)',
            cursor: generating ? 'not-allowed' : 'pointer', borderRadius: 5,
          }}>
            {generating ? <span style={{ animation: 'spinAnim 0.8s linear infinite' }}>?</span> : <PhosphorIcon icon={MagicWand01Icon} size={14} strokeWidth={2} color="currentColor" />}
          </button>
        </div>

        <div style={{ display: 'flex', gap: 4, flexWrap: 'wrap', marginTop: 7, marginBottom: 4 }}>
          {['feat', 'fix', 'chore', 'refactor', 'docs'].map(t => (
            <button key={t} type="button" onClick={() => {
              const match = commitMsg.match(/^(feat|fix|chore|docs|style|refactor|test|perf|build|ci)(?:\([\w-]+\))?!?\s*:\s*(.*)$/i);
              setCommitMsg(match ? `${t}: ${match[2]}` : `${t}: ${commitMsg}`);
            }} style={{
              fontSize: 'var(--font-3xs)', fontWeight: 500, padding: '2px 8px', borderRadius: 4, cursor: 'pointer',
              background: 'var(--overlay-hover)', border: '1px solid var(--border-subtle)',
              color: 'var(--text-muted)', fontFamily: FONTS.sans, transition: 'all 0.15s',
            }}
              onMouseEnter={e => { e.currentTarget.style.background = 'var(--border-subtle)'; e.currentTarget.style.color = 'var(--text-main)'; }}
              onMouseLeave={e => { e.currentTarget.style.background = 'var(--overlay-hover)'; e.currentTarget.style.color = 'var(--text-muted)'; }}
            >{t}</button>
          ))}
        </div>

        <button type="submit" disabled={stagedFiles.length === 0 || !commitMsg.trim() || generating} style={{
          width: '100%', marginTop: 7, padding: '8px', fontSize: 'var(--font-xs)', fontWeight: 500,
          border: 'none', borderRadius: 7,
          cursor: (stagedFiles.length === 0 || !commitMsg.trim() || generating) ? 'not-allowed' : 'pointer',
          background: (stagedFiles.length === 0 || !commitMsg.trim() || generating) ? 'var(--border-subtle)' : 'var(--accent)',
          color: (stagedFiles.length === 0 || !commitMsg.trim() || generating) ? 'var(--text-dim)' : 'var(--accent-fg)',
          display: 'flex', alignItems: 'center', justifyContent: 'center', gap: 6,
          fontFamily: FONTS.sans, transition: 'all 0.15s',
        }}>
          <PhosphorIcon icon={Tick02Icon} size={13} strokeWidth={2} color="currentColor" />
          Commit {stagedFiles.length > 0 && `(${stagedFiles.length} staged)`}
        </button>
      </form>

      {/* Files */}
      <div style={{ flex: 1, overflowY: 'auto' }}>
        {stagedFiles.length > 0 && (
          <div>
            <SectionHeader label={`Staged (${stagedFiles.length})`} color="var(--success)" />
            {stagedFiles.map(f => (
              <FileRow key={'s-' + f.path} path={f.path} code={f.x} isActive={gitActiveFile === f.path}
                onClick={() => onFileClick(f.path)}
                actions={<ActionBtn title="Unstage" onClick={e => { e.stopPropagation(); unstageFile(f.path); }}><PhosphorIcon icon={MinusSignIcon} size={11} strokeWidth={2} color="currentColor" /></ActionBtn>}
              />
            ))}
          </div>
        )}
        {unstagedFiles.length > 0 && (
          <div>
            <SectionHeader label={`Changes (${unstagedFiles.length})`} color="var(--warning)"
              action={<button onClick={stageAll} style={{ border: 'none', background: 'transparent', color: 'var(--text-dim)', cursor: 'pointer', fontSize: 'var(--font-3xs)', fontWeight: 500, padding: '1px 6px', fontFamily: FONTS.sans }}>Stage All</button>}
            />
            {unstagedFiles.map(f => (
              <FileRow key={'u-' + f.path} path={f.path} code={f.y === '?' ? 'U' : f.y} isActive={gitActiveFile === f.path}
                onClick={() => onFileClick(f.path)}
                actions={<>
                  <ActionBtn title="Stage" onClick={e => { e.stopPropagation(); stageFile(f.path); }}><PhosphorIcon icon={Add01Icon} size={11} strokeWidth={2} color="currentColor" /></ActionBtn>
                  <ActionBtn title="Discard" danger onClick={e => { e.stopPropagation(); discardFile(f.path); }}><PhosphorIcon icon={UndoIcon} size={11} strokeWidth={2} color="currentColor" /></ActionBtn>
                </>}
              />
            ))}
          </div>
        )}
        {stagedFiles.length === 0 && unstagedFiles.length === 0 && (
          <div style={{ padding: '60px 20px', textAlign: 'center', color: 'var(--text-dim)', fontSize: 'var(--font-xs)' }}>
            <PhosphorIcon icon={Tick02Icon} size={28} strokeWidth={1.5} color="currentColor" style={{ display: 'block', margin: '0 auto 10px', opacity: 0.2 }} />
            Working tree clean
          </div>
        )}
      </div>
    </div>
  );
});

/* ─── Conflicts ─── */

// The conflict surface. Everything it shows comes from `git_conflicts`, and
// every action it offers is an explicit user choice: take one side of one region,
// take one side of the whole file, or open the file and settle it by hand. There
// is no "resolve automatically" anywhere in this block — a merge that was guessed
// at is a merge nobody chose.
//
// The list is never edited locally. A row disappears when the backend stops
// reporting the path, which only happens once git agrees the path has left the
// unmerged set, so a file with one region resolved out of two stays here with
// the rest still open (see `store/conflictStore.ts`).

const conflictCard: React.CSSProperties = {
  borderBottom: '1px solid var(--border-subtle)',
  background: 'color-mix(in srgb, var(--warning) 6%, transparent)',
  padding: '10px 14px 8px',
  flexShrink: 0,
};

const conflictSideBtn = (tone: 'accent' | 'info'): React.CSSProperties => ({
  display: 'inline-flex', alignItems: 'center', gap: 4,
  padding: '3px 8px', fontSize: 'var(--font-3xs)', fontWeight: 500,
  borderRadius: 5, cursor: 'pointer', fontFamily: FONTS.sans,
  border: `1px solid color-mix(in srgb, var(--${tone}) 32%, transparent)`,
  background: `color-mix(in srgb, var(--${tone}) 12%, transparent)`,
  color: `var(--${tone})`,
});

function ConflictSides({ region }: { region: ConflictRegion }) {
  const empty = (text: string) => (
    <div style={{
      flex: 1, minWidth: 0, padding: '6px 8px', borderRadius: 6,
      border: '1px solid var(--border-subtle)', background: 'var(--overlay-hover)',
    }}>
      <div style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: FONTS.mono }}>{text}</div>
    </div>
  );
  const side = (label: string, text: string, tone: 'accent' | 'info') => (
    <div style={{
      flex: 1, minWidth: 0, padding: '6px 8px', borderRadius: 6,
      border: `1px solid color-mix(in srgb, var(--${tone}) 26%, transparent)`,
      background: `color-mix(in srgb, var(--${tone}) 8%, transparent)`,
    }}>
      <div style={{
        fontSize: 'var(--font-3xs)', fontWeight: 600, color: `var(--${tone})`,
        textTransform: 'uppercase', letterSpacing: '0.03em', marginBottom: 3,
        overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap',
      }}>{label}</div>
      <pre style={{
        margin: 0, fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)',
        color: 'var(--text-main)', whiteSpace: 'pre-wrap', wordBreak: 'break-word',
        maxHeight: 120, overflowY: 'auto', lineHeight: 1.45,
      }}>{text}</pre>
    </div>
  );
  return (
    <div style={{ display: 'flex', gap: 6, marginTop: 5 }}>
      {region.ours_text ? side(region.ours_label || 'Current', region.ours_text, 'accent') : empty('current side is empty')}
      {region.theirs_text ? side(region.theirs_label || 'Incoming', region.theirs_text, 'info') : empty('incoming side is empty')}
    </div>
  );
}

function ConflictRow({ file, openInEditor }: { file: ConflictFile; openInEditor: (path: string, line?: number) => void }) {
  const busyPath = useConflictStore(s => s.busyPath);
  const selectedPath = useConflictStore(s => s.selectedPath);
  const select = useConflictStore(s => s.select);
  const resolveRegion = useConflictStore(s => s.resolveRegion);
  const resolveFile = useConflictStore(s => s.resolveFile);
  const addNotification = useStore(s => s.addNotification);

  const expanded = selectedPath === file.path;
  const busy = busyPath === file.path;
  const name = file.path.split('/').pop();
  const dir = file.path.includes('/') ? file.path.split('/').slice(0, -1).join('/') + '/' : '';

  // The outcome decides the message, never the click: `resolved` comes back from
  // git, and a path that still has regions says so instead of disappearing.
  const report = (outcome: Awaited<ReturnType<typeof resolveRegion>>) => {
    if (!outcome) {
      addNotification(`Could not resolve ${file.path} — ${useConflictStore.getState().error ?? 'unknown error'}`, 'error');
      return;
    }
    addNotification(
      outcome.resolved
        ? `${file.path} is resolved`
        : `${file.path} still has ${outcome.remaining_regions} open conflict${outcome.remaining_regions === 1 ? '' : 's'}`,
      outcome.resolved ? 'success' : 'info',
    );
  };

  const takeRegion = (region: ConflictRegion, kind: 'ours' | 'theirs') =>
    resolveRegion(file.path, region.index, { kind }).then(report);

  const takeAll = (side: 'ours' | 'theirs') => resolveFile(file.path, side).then(report);

  const blocked = file.binary || file.missing_working_copy || file.markers_unbalanced;
  const blockedReason = file.binary
    ? 'This file is binary — pick a side from a terminal.'
    : file.missing_working_copy
      ? 'One side deleted this file — accept a side below to settle it.'
      : file.markers_unbalanced
        ? 'The markers in this file do not close into whole blocks. Fix them by hand in the editor, then save.'
        : '';

  return (
    <div style={{ borderTop: '1px solid var(--border-subtle)' }}>
      <div
        onClick={() => select(expanded ? null : file.path)}
        style={{ display: 'flex', alignItems: 'center', gap: 7, padding: '7px 14px', cursor: 'pointer' }}
        onMouseEnter={e => (e.currentTarget.style.background = 'var(--overlay-hover)')}
        onMouseLeave={e => (e.currentTarget.style.background = 'transparent')}
      >
        {expanded
          ? <PhosphorIcon icon={ChevronDownIcon} size={11} strokeWidth={1.5} color="var(--text-dim)" style={{ flexShrink: 0 }} />
          : <PhosphorIcon icon={ChevronUpIcon} size={11} strokeWidth={1.5} color="var(--text-dim)" style={{ flexShrink: 0 }} />}
        <PhosphorIcon icon={AlertCircleIcon} size={13} strokeWidth={1.5} color="var(--warning)" style={{ flexShrink: 0 }} />
        <span style={{ flex: 1, minWidth: 0, fontFamily: FONTS.mono, fontSize: 'var(--font-xs)', color: 'var(--text-main)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
          {name}
          {dir && <span style={{ color: 'var(--text-dim)', fontSize: 'var(--font-3xs)', marginLeft: 5 }}>{dir}</span>}
        </span>
        <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--warning)', fontFamily: FONTS.mono, flexShrink: 0 }}>
          {file.region_count} conflict{file.region_count === 1 ? '' : 's'}
        </span>
      </div>

      <div style={{ display: 'flex', alignItems: 'center', gap: 5, padding: '0 14px 8px 34px', flexWrap: 'wrap' }}>
        <button
          onClick={e => { e.stopPropagation(); void takeAll('ours'); }}
          disabled={busy}
          style={{ ...conflictSideBtn('accent'), opacity: busy ? 0.6 : 1, cursor: busy ? 'default' : 'pointer' }}
          title="Take this branch's version of every conflict in the file"
        >
          <PhosphorIcon icon={ArrowUp01Icon} size={11} strokeWidth={2} color="currentColor" />
          Accept all current
        </button>
        <button
          onClick={e => { e.stopPropagation(); void takeAll('theirs'); }}
          disabled={busy}
          style={{ ...conflictSideBtn('info'), opacity: busy ? 0.6 : 1, cursor: busy ? 'default' : 'pointer' }}
          title="Take the merged-in version of every conflict in the file"
        >
          <PhosphorIcon icon={ArrowDown01Icon} size={11} strokeWidth={2} color="currentColor" />
          Accept all incoming
        </button>
        <button
          onClick={e => { e.stopPropagation(); openInEditor(file.path, file.regions[0]?.start_line); }}
          style={sqBtn}
          title="Open the file and settle the conflict by hand"
        >
          <PhosphorIcon icon={CodeIcon} size={11} strokeWidth={1.5} color="currentColor" />
          Edit by hand
        </button>
      </div>

      {expanded && (
        <div style={{ padding: '0 14px 10px 34px' }}>
          {blockedReason && (
            <div style={{
              fontSize: 'var(--font-3xs)', color: 'var(--warning)', lineHeight: 1.5,
              marginBottom: 6,
            }}>{blockedReason}</div>
          )}
          {file.regions.map(region => (
            <div key={region.index} style={{
              padding: '6px 0 8px',
              borderTop: '1px solid var(--border-subtle)',
            }}>
              <div style={{
                display: 'flex', alignItems: 'center', gap: 6,
                fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', fontFamily: FONTS.mono,
              }}>
                <span>conflict {region.index + 1}</span>
                <span>·</span>
                <span>lines {region.start_line}–{region.end_line}</span>
                <button
                  onClick={() => openInEditor(file.path, region.start_line)}
                  style={{
                    marginLeft: 'auto', ...sqBtn, padding: '1px 6px',
                    display: 'inline-flex', alignItems: 'center', gap: 3,
                  }}
                  title="Reveal this conflict in the editor"
                >
                  <PhosphorIcon icon={ArrowUpRight01Icon} size={10} strokeWidth={1.5} color="currentColor" />
                  reveal
                </button>
              </div>
              {region.base_text !== null && (
                <div style={{
                  marginTop: 5, padding: '5px 8px', borderRadius: 6,
                  border: '1px solid var(--border-subtle)', background: 'var(--overlay-hover)',
                }}>
                  <div style={{ fontSize: 'var(--font-3xs)', fontWeight: 600, color: 'var(--text-dim)', textTransform: 'uppercase', letterSpacing: '0.03em', marginBottom: 2 }}>
                    original
                  </div>
                  <pre style={{
                    margin: 0, fontFamily: FONTS.mono, fontSize: 'var(--font-3xs)',
                    color: 'var(--text-muted)', whiteSpace: 'pre-wrap', wordBreak: 'break-word',
                    maxHeight: 80, overflowY: 'auto', lineHeight: 1.45,
                  }}>{region.base_text}</pre>
                </div>
              )}
              <ConflictSides region={region} />
              <div style={{ display: 'flex', gap: 5, marginTop: 6 }}>
                <button
                  onClick={() => void takeRegion(region, 'ours')}
                  disabled={busy}
                  style={{ ...conflictSideBtn('accent'), opacity: busy ? 0.6 : 1, cursor: busy ? 'default' : 'pointer' }}
                >
                  <PhosphorIcon icon={ArrowUp01Icon} size={11} strokeWidth={2} color="currentColor" />
                  Accept current
                </button>
                <button
                  onClick={() => void takeRegion(region, 'theirs')}
                  disabled={busy}
                  style={{ ...conflictSideBtn('info'), opacity: busy ? 0.6 : 1, cursor: busy ? 'default' : 'pointer' }}
                >
                  <PhosphorIcon icon={ArrowDown01Icon} size={11} strokeWidth={2} color="currentColor" />
                  Accept incoming
                </button>
              </div>
            </div>
          ))}
          {!blocked && (
            <div style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', lineHeight: 1.5 }}>
              To settle a conflict yourself, replace its block in the editor and save. The
              file stays conflicted until every block is gone.
            </div>
          )}
        </div>
      )}
    </div>
  );
}

function ConflictsSection() {
  const files = useConflictStore(s => s.files);
  const regionCount = useConflictStore(s => s.regionCount);
  const error = useConflictStore(s => s.error);
  const openSlidePanel = useStore(s => s.openSlidePanel);

  // One navigation path for the whole surface: put the file in a tab, then jump
  // the caret to the conflict (the event is dispatched either way, so a pane that
  // refuses the tab still lands on the line).
  const openInEditor = async (path: string, line?: number) => {
    try {
      await openSlidePanel(path);
    } catch {
      /* already open, or the pane is full */
    }
    window.dispatchEvent(new CustomEvent('haru:goto-line', { detail: { path, line: line ?? 1, column: 1 } }));
  };

  if (files.length === 0) return null;

  return (
    <div style={conflictCard}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 7 }}>
        <PhosphorIcon icon={GitMergeIcon} size={14} strokeWidth={1.5} color="var(--warning)" style={{ flexShrink: 0 }} />
        <span style={{ fontSize: 'var(--font-xs)', fontWeight: 600, color: 'var(--text-main)', fontFamily: FONTS.sans }}>
          {files.length} conflicted file{files.length === 1 ? '' : 's'} · {regionCount} conflict{regionCount === 1 ? '' : 's'}
        </span>
      </div>
      <div style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-muted)', lineHeight: 1.5, margin: '3px 0 7px' }}>
        Pick a side for each conflict, or edit the file yourself. A file leaves this
        list only when every one of its conflicts is settled.
      </div>
      {error && (
        <div style={{
          fontSize: 'var(--font-3xs)', color: 'var(--error)', lineHeight: 1.5,
          marginBottom: 6, wordBreak: 'break-word',
        }}>{error}</div>
      )}
      {files.map(file => (
        <ConflictRow key={file.path} file={file} openInEditor={openInEditor} />
      ))}
    </div>
  );
}

/* ─── Stash View ─── */

function StashView({ stashes, currentDir, addNotification, onRefresh, showConfirm }: {
  stashes: string[]; currentDir: string;
  addNotification: (msg: string, type: 'info' | 'error' | 'success') => void;
  onRefresh: () => void; showConfirm: (state: ConfirmState) => void;
}) {
  const [stashMsg, setStashMsg] = useState('');
  const [saving, setSaving] = useState(false);

  const doSave = async () => {
    setSaving(true);
    try { await invoke('git_stash_save', { dir: currentDir, message: stashMsg }); addNotification('Stash saved', 'success'); setStashMsg(''); onRefresh(); }
    catch (e: unknown) { addNotification(`Stash failed: ${e}`, 'error'); }
    finally { setSaving(false); }
  };

  const doApply = async (index: number) => {
    try { await invoke('git_stash_apply', { dir: currentDir, index }); addNotification(`Applied stash[${index}]`, 'success'); onRefresh(); }
    catch (e: unknown) { addNotification(`Apply failed: ${e}`, 'error'); }
  };

  const doDrop = async (index: number) => {
    showConfirm({ title: 'Drop Stash', message: `Drop stash[${index}]? This is permanent.`, confirmLabel: 'Drop', danger: true,
      onConfirm: async () => {
        try { await invoke('git_stash_drop', { dir: currentDir, index }); addNotification(`Dropped stash[${index}]`, 'success'); onRefresh(); }
        catch (e: unknown) { addNotification(`Drop failed: ${e}`, 'error'); }
      }
    });
  };

  const realStashes = stashes.filter(s => !s.startsWith('('));

  return (
    <div style={{ display: 'flex', flexDirection: 'column', height: '100%' }}>
      <div style={{ padding: '12px 14px', borderBottom: '1px solid var(--border-subtle)', flexShrink: 0 }}>
        <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
          <input value={stashMsg} onChange={e => setStashMsg(e.target.value)}
            placeholder="Optional stash message…" onKeyDown={e => e.key === 'Enter' && doSave()}
            style={{
              flex: 1, padding: '7px 10px', background: 'color-mix(in srgb, var(--bg-deep) 60%, transparent)',
              border: '1px solid var(--border-subtle)', borderRadius: 6,
              fontSize: 'var(--font-sm)', color: 'var(--text-main)', outline: 'none', fontFamily: FONTS.sans,
            }} />
          <button onClick={doSave} disabled={saving} style={{
            padding: '7px 14px', background: 'var(--border-subtle)',
            border: '1px solid var(--border-subtle)', borderRadius: 6, cursor: 'pointer',
            color: 'var(--text-main)', fontSize: 'var(--font-xs)', fontWeight: 500, fontFamily: FONTS.sans,
            display: 'flex', alignItems: 'center', gap: 5,
          }}>
            {saving ? <span style={{ animation: 'spinAnim 0.8s linear infinite' }}>?</span> : <PhosphorIcon icon={Layers01Icon} size={13} strokeWidth={1.5} color="currentColor" />}
            Stash
          </button>
        </div>
      </div>

      <div style={{ flex: 1, overflowY: 'auto' }}>
        {realStashes.length === 0 ? (
          <div style={{ padding: '50px 20px', textAlign: 'center', color: 'var(--text-dim)', fontSize: 'var(--font-xs)' }}>
            <PhosphorIcon icon={Layers01Icon} size={28} strokeWidth={1.5} color="currentColor" style={{ display: 'block', margin: '0 auto 10px', opacity: 0.2 }} />
            No stashes
          </div>
        ) : realStashes.map((stash, idx) => (
          <div key={idx} style={{
            display: 'flex', alignItems: 'center', gap: 10, padding: '9px 14px',
            borderBottom: '1px solid var(--overlay-hover)',
          }}
            onMouseEnter={e => (e.currentTarget.style.background = 'var(--overlay-hover)')}
            onMouseLeave={e => (e.currentTarget.style.background = 'transparent')}>
            <PhosphorIcon icon={Layers01Icon} size={14} strokeWidth={1.5} color="var(--info)" style={{ flexShrink: 0 }} />
            <div style={{ flex: 1, minWidth: 0 }}>
              <div style={{ fontSize: 'var(--font-sm)', color: 'var(--text-main)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{stash}</div>
            </div>
            <div style={{ display: 'flex', gap: 4 }}>
              <button onClick={() => doApply(idx)} style={sqBtn}>Apply</button>
              <button onClick={() => doDrop(idx)} style={{ ...sqBtn, color: 'var(--error)' }}>Drop</button>
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}

/* ─── Remotes View ─── */

function RemotesView({ remotes, currentDir, addNotification, onRefresh, showConfirm }: {
  remotes: GitRemote[]; currentDir: string;
  addNotification: (msg: string, type: 'info' | 'error' | 'success') => void;
  onRefresh: () => void; showConfirm: (state: ConfirmState) => void;
}) {
  const [name, setName] = useState('');
  const [url, setUrl] = useState('');
  const [adding, setAdding] = useState(false);

  const doAdd = async () => {
    if (!name.trim() || !url.trim()) return;
    setAdding(true);
    try { await invoke('git_remote_add', { dir: currentDir, name: name.trim(), url: url.trim() }); addNotification(`Added remote ${name}`, 'success'); setName(''); setUrl(''); onRefresh(); }
    catch (e: unknown) { addNotification(`Add remote failed: ${e}`, 'error'); }
    finally { setAdding(false); }
  };

  const doRemove = async (remoteName: string) => {
    showConfirm({ title: 'Remove Remote', message: `Remove remote "${remoteName}"?`, confirmLabel: 'Remove', danger: true,
      onConfirm: async () => { try { await invoke('git_remote_remove', { dir: currentDir, name: remoteName }); addNotification(`Removed remote ${remoteName}`, 'success'); onRefresh(); } catch (e: unknown) { addNotification(`Remove failed: ${e}`, 'error'); } }
    });
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', height: '100%' }}>
      <div style={{ padding: '12px 14px', borderBottom: '1px solid var(--border-subtle)', flexShrink: 0 }}>
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          <input value={name} onChange={e => setName(e.target.value)} placeholder="Name (e.g. upstream)" style={inp} />
          <input value={url} onChange={e => setUrl(e.target.value)} placeholder="URL (e.g. git@github.com:user/repo.git)" style={inp} />
          <button onClick={doAdd} disabled={adding || !name.trim() || !url.trim()} style={{
            padding: '7px', fontSize: 'var(--font-xs)', fontWeight: 500, fontFamily: FONTS.sans,
            background: (name.trim() && url.trim()) ? 'color-mix(in srgb, var(--info) 10%, transparent)' : 'var(--overlay-hover)',
            border: '1px solid var(--border-subtle)', borderRadius: 6, cursor: 'pointer',
            color: (name.trim() && url.trim()) ? 'var(--info)' : 'var(--text-dim)',
          }}>
            {adding ? <span style={{ animation: 'spinAnim 0.8s linear infinite' }}>◌</span> : '+ Add Remote'}
          </button>
        </div>
      </div>

      <div style={{ flex: 1, overflowY: 'auto' }}>
        {(!remotes || remotes.length === 0) ? (
          <div style={{ padding: '50px', textAlign: 'center', color: 'var(--text-dim)', fontSize: 'var(--font-xs)' }}>
            <PhosphorIcon icon={Globe02Icon} size={28} strokeWidth={1.5} color="currentColor" style={{ display: 'block', margin: '0 auto 10px', opacity: 0.2 }} />
            No remotes configured
          </div>
        ) : remotes.map(remote => (
          <div key={remote.name} style={{ display: 'flex', alignItems: 'center', gap: 10, padding: '10px 14px', borderBottom: '1px solid var(--overlay-hover)' }}
            onMouseEnter={e => (e.currentTarget.style.background = 'var(--overlay-hover)')}
            onMouseLeave={e => (e.currentTarget.style.background = 'transparent')}>
            <PhosphorIcon icon={Globe02Icon} size={14} strokeWidth={1.5} color="var(--info)" style={{ flexShrink: 0 }} />
            <div style={{ flex: 1, minWidth: 0 }}>
              <div style={{ fontSize: 'var(--font-sm)', fontWeight: 500, color: 'var(--text-main)' }}>{remote.name}</div>
              <div style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-dim)', fontFamily: FONTS.mono, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{remote.url}</div>
            </div>
            <button onClick={() => doRemove(remote.name)} title="Remove" style={{ ...sqBtn, color: 'var(--error)' }}><PhosphorIcon icon={Delete01Icon} size={12} strokeWidth={1.5} color="currentColor" /></button>
          </div>
        ))}
      </div>
    </div>
  );
}

/* ─── Tags View ─── */

function TagsView({ tags, currentDir, addNotification, onRefresh }: {
  tags: string[]; currentDir: string;
  addNotification: (msg: string, type: 'info' | 'error' | 'success') => void;
  onRefresh: () => void;
}) {
  const [tagName, setTagName] = useState('');
  const [tagMsg, setTagMsg] = useState('');
  const [creating, setCreating] = useState(false);

  const doCreate = async () => {
    if (!tagName.trim()) return;
    setCreating(true);
    try { await invoke('git_create_tag', { dir: currentDir, tag: tagName.trim(), message: tagMsg.trim() }); addNotification(`Created tag ${tagName}`, 'success'); setTagName(''); setTagMsg(''); onRefresh(); }
    catch (e: unknown) { addNotification(`Tag failed: ${e}`, 'error'); }
    finally { setCreating(false); }
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', height: '100%' }}>
      <div style={{ padding: '12px 14px', borderBottom: '1px solid var(--border-subtle)', flexShrink: 0 }}>
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          <input value={tagName} onChange={e => setTagName(e.target.value)} placeholder="Tag name (e.g. v1.0.0)" style={inp} />
          <input value={tagMsg} onChange={e => setTagMsg(e.target.value)} placeholder="Annotation (optional)" style={inp} />
          <button onClick={doCreate} disabled={creating || !tagName.trim()} style={{
            padding: '7px', fontSize: 'var(--font-xs)', fontWeight: 500, fontFamily: FONTS.sans,
            background: tagName.trim() ? 'color-mix(in srgb, var(--warning) 10%, transparent)' : 'var(--overlay-hover)',
            border: '1px solid var(--border-subtle)', borderRadius: 6, cursor: 'pointer',
            color: tagName.trim() ? 'var(--warning)' : 'var(--text-dim)',
          }}>
            {creating ? <span style={{ animation: 'spinAnim 0.8s linear infinite' }}>◌</span> : '+ Create Tag'}
          </button>
        </div>
      </div>

      <div style={{ flex: 1, overflowY: 'auto' }}>
        {tags.length === 0 ? (
          <div style={{ padding: '50px', textAlign: 'center', color: 'var(--text-dim)', fontSize: 'var(--font-xs)' }}>
            <PhosphorIcon icon={Tag01Icon} size={28} strokeWidth={1.5} color="currentColor" style={{ display: 'block', margin: '0 auto 10px', opacity: 0.2 }} />
            No tags
          </div>
        ) : tags.map(tag => (
          <div key={tag} style={{ display: 'flex', alignItems: 'center', gap: 10, padding: '9px 14px', borderBottom: '1px solid var(--overlay-hover)' }}
            onMouseEnter={e => (e.currentTarget.style.background = 'var(--overlay-hover)')}
            onMouseLeave={e => (e.currentTarget.style.background = 'transparent')}>
            <PhosphorIcon icon={Tag01Icon} size={14} strokeWidth={1.5} color="var(--warning)" style={{ flexShrink: 0 }} />
            <span style={{ flex: 1, fontSize: 'var(--font-sm)', color: 'var(--text-main)', fontFamily: FONTS.mono }}>{tag}</span>
            <button onClick={() => navigator.clipboard.writeText(tag)} title="Copy" style={{ ...sqBtn }}><PhosphorIcon icon={Copy01Icon} size={11} strokeWidth={1.5} color="currentColor" /></button>
          </div>
        ))}
      </div>
    </div>
  );
}

/* ─── Hunk Diff View ─── */

const HunkDiffView = React.memo(function HunkDiffView({ lines, dir, onRefresh, addNotification }: {
  lines: string[]; dir: string;
  onRefresh: () => void; addNotification: (msg: string, type: 'info' | 'error' | 'success') => void;
}) {
  const [expandedHunks, setExpandedHunks] = useState<Set<number>>(new Set());
  const hunks = useMemo(() => parseHunks(lines), [lines]);
  // `parseHunks` numbers a hunk by its position (`idx: hunks.length`), so the
  // ids are exactly `0…hunkCount-1`. Deriving them from the count instead of
  // walking `hunks` keeps this keyed to the number of hunks - which is what the
  // expansion is about - rather than to the identity of the parsed array, whose
  // contents can change while its length does not.
  const hunkCount = hunks.length;
  useEffect(() => {
    setExpandedHunks(new Set(Array.from({ length: hunkCount }, (_, idx) => idx)));
  }, [hunkCount]);

  const applyPatch = async (hunk: Hunk, mode: 'apply' | 'unapply' | 'discard') => {
    const patch = buildPatch(lines, hunk.lines);
    try { await invoke('git_apply_patch', { dir, patch, mode }); onRefresh(); addNotification(mode === 'apply' ? 'Hunk staged' : mode === 'unapply' ? 'Hunk unstaged' : 'Hunk discarded', mode === 'discard' ? 'error' : 'success'); }
    catch (e: unknown) { addNotification(`Failed: ${e}`, 'error'); }
  };

  return (
    <div style={{ height: '100%', display: 'flex', flexDirection: 'column', overflow: 'hidden' }}>
      <div style={{ flex: 1, overflowY: 'auto', fontFamily: FONTS.mono, fontSize: 'var(--font-xs)' }}>
        {hunks.length === 0 ? (
          <div style={{ padding: 40, textAlign: 'center', color: 'var(--text-dim)', fontSize: 'var(--font-xs)' }}>No diff available</div>
        ) : hunks.map(hunk => {
          const expanded = expandedHunks.has(hunk.idx);
          return (
            <div key={hunk.idx} style={{ borderBottom: '1px solid var(--overlay-hover)' }}>
              <div onClick={() => setExpandedHunks(s => { const n = new Set(s); if (n.has(hunk.idx)) n.delete(hunk.idx); else n.add(hunk.idx); return n; })}
                style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '5px 12px', background: 'color-mix(in srgb, var(--accent-2) 6%, transparent)', cursor: 'pointer', position: 'sticky', top: 0, zIndex: 1 }}>
                {expanded ? <PhosphorIcon icon={ChevronDownIcon} size={10} strokeWidth={1.5} color="currentColor" /> : <PhosphorIcon icon={ChevronUpIcon} size={10} strokeWidth={1.5} color="currentColor" />}
                <span style={{ color: 'var(--accent-2)', fontSize: 'var(--font-2xs)', flex: 1 }}>{hunk.header}</span>
                <div style={{ display: 'flex', gap: 4, marginLeft: 'auto' }} onClick={e => e.stopPropagation()}>
                  {(['apply', 'unapply', 'discard'] as const).map(m => (
                    <button key={m} onClick={() => applyPatch(hunk, m)} style={{
                      fontSize: 'var(--font-3xs)', fontWeight: 500, padding: '2px 7px', borderRadius: 4,
                      cursor: 'pointer', fontFamily: FONTS.sans, border: 'none',
                      background: m === 'apply' ? 'var(--diff-added-strong)' : m === 'unapply' ? 'color-mix(in srgb, var(--warning) 15%, transparent)' : 'var(--diff-removed-strong)',
                      color: m === 'apply' ? 'var(--success)' : m === 'unapply' ? 'var(--warning)' : 'var(--error)',
                    }}>
                      {m === 'apply' ? 'Stage' : m === 'unapply' ? 'Unstage' : 'Discard'}
                    </button>
                  ))}
                </div>
              </div>
              {expanded && hunk.lines.slice(1).map((line, li) => {
                const isAdd = line.startsWith('+') && !line.startsWith('+++');
                const isDel = line.startsWith('-') && !line.startsWith('---');
                return (
                  <div key={li} style={{
                    display: 'flex',
                    background: isAdd ? 'var(--diff-added)' : isDel ? 'var(--diff-removed)' : 'transparent',
                    minHeight: 20,
                  }}>
                    <span style={{ width: 40, textAlign: 'right', paddingRight: 12, flexShrink: 0, color: 'var(--text-dim)', fontSize: 'var(--font-3xs)', userSelect: 'none', paddingTop: 2, paddingBottom: 2 }}>
                      {hunk.oldStart + li}
                    </span>
                    <span style={{
                      color: isAdd ? 'var(--success)' : isDel ? 'var(--error)' : 'var(--text-muted)',
                      whiteSpace: 'pre-wrap', wordBreak: 'break-all', paddingTop: 2, paddingBottom: 2,
                    }}>{line}</span>
                  </div>
                );
              })}
            </div>
          );
        })}
      </div>
    </div>
  );
});

/* ─── Shared helpers ─── */

function ErrorCard({ title, detail, actionLabel, busy, onRetry }: {
  title: string; detail: string; actionLabel: string; busy?: boolean; onRetry: () => void;
}) {
  return (
    <div style={{
      height: '100%', display: 'flex', alignItems: 'center', justifyContent: 'center',
      padding: 24, fontFamily: FONTS.sans,
    }}>
      <div style={{
        maxWidth: 380, width: '100%', display: 'flex', flexDirection: 'column', gap: 10,
        padding: 16, borderRadius: 10,
        border: '1px solid color-mix(in srgb, var(--error) 35%, transparent)',
        background: 'color-mix(in srgb, var(--error) 7%, transparent)',
      }}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
          <PhosphorIcon icon={AlertCircleIcon} size={16} strokeWidth={1.5} color="var(--error)" style={{ flexShrink: 0 }} />
          <span style={{ fontSize: 'var(--font-sm)', fontWeight: 500, color: 'var(--text-main)' }}>{title}</span>
        </div>
        <span style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', lineHeight: 1.55, wordBreak: 'break-word' }}>
          {detail}
        </span>
        <button onClick={onRetry} disabled={busy} style={{
          ...pillBtn, justifyContent: 'center',
          borderColor: 'color-mix(in srgb, var(--error) 35%, transparent)',
          background: 'color-mix(in srgb, var(--error) 12%, transparent)',
          color: busy ? 'var(--text-dim)' : 'var(--error)',
          cursor: busy ? 'default' : 'pointer', opacity: busy ? 0.6 : 1,
        }}>
          {busy ? spinner : <PhosphorIcon icon={RefreshIcon} size={12} strokeWidth={1.5} color="currentColor" />}
          {actionLabel}
        </button>
      </div>
    </div>
  );
}

const sqBtn: React.CSSProperties = {
  padding: '3px 8px', background: 'var(--border-subtle)',
  border: '1px solid var(--border-subtle)', borderRadius: 5,
  cursor: 'pointer', color: 'var(--text-dim)', fontSize: 'var(--font-2xs)', fontWeight: 500,
  fontFamily: FONTS.sans,
};

const inp: React.CSSProperties = {
  padding: '7px 10px', background: 'color-mix(in srgb, var(--bg-deep) 60%, transparent)',
  border: '1px solid var(--border-subtle)', borderRadius: 6,
  fontSize: 'var(--font-sm)', color: 'var(--text-main)', outline: 'none',
  fontFamily: FONTS.sans, boxSizing: 'border-box', width: '100%',
};

function SectionHeader({ label, color, action }: { label: string; color: string; action?: React.ReactNode }) {
  return (
    <div style={{
      padding: '4px 16px 3px', fontSize: 'var(--font-2xs)', fontWeight: 600, fontFamily: FONTS.sans,
      color, letterSpacing: '0.03em', display: 'flex', alignItems: 'center', justifyContent: 'space-between',
      textTransform: 'uppercase', opacity: 0.7,
    }}>
      <span>{label}</span>{action}
    </div>
  );
}

function ActionBtn({ title, onClick, danger, children }: {
  title: string; onClick: (e: React.MouseEvent) => void; danger?: boolean; children: React.ReactNode;
}) {
  return (
    <button title={title} onClick={onClick} style={{
      width: 24, height: 24, display: 'flex', alignItems: 'center', justifyContent: 'center',
      border: 'none', background: 'transparent', color: danger ? 'var(--error)' : 'var(--text-dim)',
      cursor: 'pointer', borderRadius: 4, transition: 'all 0.1s', opacity: danger ? 0.6 : 1,
    }}
      onMouseEnter={e => { e.currentTarget.style.background = 'var(--border-subtle)'; e.currentTarget.style.opacity = '1'; }}
      onMouseLeave={e => { e.currentTarget.style.background = 'transparent'; e.currentTarget.style.opacity = danger ? '0.6' : '1'; }}>
      {children}
    </button>
  );
}

function FileRow({ path, code, isActive, onClick, actions }: {
  path: string; code: string; isActive: boolean; onClick: () => void; actions: React.ReactNode;
}) {
  const codeColor = code === 'M' ? 'var(--warning)' : code === 'A' ? 'var(--success)' : code === 'D' ? 'var(--error)' : 'var(--info)';
  return (
    <div
      className="git-file-row"
      role="button"
      tabIndex={0}
      onClick={onClick}
      onKeyDown={(e) => {
        if (e.key === 'Enter' || e.key === ' ') {
          e.preventDefault();
          onClick();
        }
      }}
      style={{
        display: 'flex', alignItems: 'center', gap: 8, padding: '6px 16px',
        cursor: 'pointer', transition: 'background 0.1s',
        background: isActive ? 'color-mix(in srgb, var(--accent) 6%, transparent)' : 'transparent',
      }}
      onMouseEnter={e => { if (!isActive) e.currentTarget.style.background = 'var(--overlay-hover)'; }}
      onMouseLeave={e => { if (!isActive) e.currentTarget.style.background = 'transparent'; }}>
      <span style={{ fontSize: 'var(--font-3xs)', fontWeight: 600, color: codeColor, fontFamily: FONTS.mono, width: 14, flexShrink: 0, textAlign: 'center' }}>{code}</span>
      <span style={{ flex: 1, fontSize: 'var(--font-sm)', color: 'var(--text-main)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', fontFamily: FONTS.mono }}>
        {path.split('/').pop()}
        <span style={{ color: 'var(--text-dim)', fontSize: 'var(--font-3xs)', marginLeft: 5 }}>{path.includes('/') ? path.split('/').slice(0, -1).join('/') + '/' : ''}</span>
      </span>
      <div className="file-actions" style={{ display: 'flex', gap: 2, opacity: 0, transition: 'opacity 0.12s' }}
        onMouseEnter={e => (e.currentTarget.style.opacity = '1')}
        onMouseLeave={e => (e.currentTarget.style.opacity = '0')}>
        {actions}
      </div>
    </div>
  );
}

function skeleton(n: number) {
  return (
    <div style={{ padding: '4px 0' }}>
      {Array.from({ length: n }, (_, i) => (
        <div key={i} style={{ display: 'flex', gap: 12, padding: '12px 14px', alignItems: 'center' }}>
          <div style={{ width: 10, height: 10, borderRadius: '50%', background: 'var(--border-subtle)', flexShrink: 0 }} />
          <div style={{ flex: 1, height: 10, borderRadius: 4, background: i === 0 ? 'var(--overlay-hover)' : 'var(--overlay-active)' }} />
          <div style={{ width: '20%', height: 10, borderRadius: 4, background: 'var(--overlay-hover)' }} />
        </div>
      ))}
    </div>
  );
}

/* ─── Blame View ─── */

function BlameView({ entries, onClose }: { entries: BlameEntry[]; onClose: () => void }) {
  const [search, setSearch] = useState('');
  const filtered = useMemo(() => {
    if (!search.trim()) return entries;
    const q = search.toLowerCase();
    return entries.filter(e => e.sha.toLowerCase().startsWith(q) || (e.author && e.author.toLowerCase().includes(q)) || e.filename.toLowerCase().includes(q));
  }, [entries, search]);

  return (
    <div style={{
      position: 'absolute', inset: 0, zIndex: 1000, display: 'flex', flexDirection: 'column',
      background: 'var(--bg-panel)', backdropFilter: 'blur(8px)',
    }}>
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, padding: '8px 14px', borderBottom: '1px solid var(--border-subtle)' }}>
        <PhosphorIcon icon={CodeIcon} size={14} strokeWidth={1.5} color="var(--accent-2)" style={{ flexShrink: 0 }} />
        <span style={{ fontSize: 'var(--font-sm)', fontWeight: 500, color: 'var(--text-main)', fontFamily: FONTS.sans }}>
          Blame ({entries.length} entries)
        </span>
        <input value={search} onChange={e => setSearch(e.target.value)} placeholder="Search by SHA, author..."
          style={{
            flex: 1, marginLeft: 8, padding: '5px 8px', background: 'color-mix(in srgb, var(--bg-deep) 60%, transparent)',
            border: '1px solid var(--border-subtle)', borderRadius: 5, fontSize: 'var(--font-xs)',
            color: 'var(--text-main)', outline: 'none', fontFamily: FONTS.sans,
          }} />
        <button onClick={onClose} style={{
          ...sqBtn, color: 'var(--text-dim)', display: 'flex', alignItems: 'center', gap: 4,
        }}>
          <PhosphorIcon icon={Cancel01Icon} size={12} strokeWidth={1.5} color="currentColor" /> Close
        </button>
      </div>
      <div style={{ flex: 1, overflowY: 'auto', fontFamily: FONTS.mono, fontSize: 'var(--font-xs)' }}>
        {filtered.length === 0 ? (
          <div style={{ padding: 40, textAlign: 'center', color: 'var(--text-dim)' }}>No blame entries</div>
        ) : filtered.map((entry, i) => (
          <div key={i} style={{
            padding: '6px 14px', borderBottom: '1px solid var(--overlay-hover)',
            display: 'flex', alignItems: 'flex-start', gap: 10,
          }}
            onMouseEnter={e => (e.currentTarget.style.background = 'var(--overlay-hover)')}
            onMouseLeave={e => (e.currentTarget.style.background = 'transparent')}
          >
            <span style={{ color: 'var(--accent-2)', width: 60, flexShrink: 0 }}>{entry.sha.slice(0, 7)}</span>
            <span style={{ color: entry.author ? 'var(--text-main)' : 'var(--text-dim)', width: 130, flexShrink: 0, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
              {entry.author || 'unknown'}
            </span>
            <span style={{ color: 'var(--text-dim)', width: 45, flexShrink: 0, textAlign: 'right' }}>
              L{entry.start_line + 1}{entry.end_line > entry.start_line + 1 && `-${entry.end_line}`}
            </span>
            <span style={{ color: 'var(--text-muted)', flex: 1, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
              {entry.summary || ''}
            </span>
          </div>
        ))}
      </div>
    </div>
  );
}

/* ─── Confirm Modal ─── */

function ConfirmModal({ title, message, confirmLabel = 'Confirm', danger = false, onConfirm, onCancel }: {
  title: string; message: string; confirmLabel?: string; danger?: boolean;
  onConfirm: () => void; onCancel: () => void;
}) {
  return (
    <div style={{
      position: 'absolute', inset: 0, zIndex: 10000,
      display: 'flex', alignItems: 'center', justifyContent: 'center',
      background: 'color-mix(in srgb, var(--bg-deep) 70%, transparent)',
      animation: 'fadeIn 0.15s ease',
    }}>
      <div style={{
        background: 'var(--bg-surface)', border: '1px solid var(--border-subtle)',
        borderRadius: 'var(--radius-card)', padding: 20, width: 320, maxWidth: '90%',
        boxShadow: 'var(--elevation-modal)',
        animation: 'ctxIn 0.2s cubic-bezier(0.16, 1, 0.3, 1)',
      }} onMouseDown={e => e.stopPropagation()}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 10, marginBottom: 10 }}>
          <PhosphorIcon icon={AlertCircleIcon} size={20} strokeWidth={1.5} color="currentColor" style={{ color: danger ? 'var(--error)' : 'var(--warning)', flexShrink: 0 }} />
          <h3 style={{ fontSize: 'var(--font-md)', fontWeight: 500, margin: 0, color: 'var(--text-main)', fontFamily: FONTS.sans }}>{title}</h3>
        </div>
        <p style={{ fontSize: 'var(--font-sm)', color: 'var(--text-muted)', lineHeight: 1.5, marginBottom: 18, fontFamily: FONTS.sans }}>{message}</p>
        <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
          <button onClick={onCancel} style={{
            padding: '7px 14px', fontSize: 'var(--font-xs)', fontWeight: 500, borderRadius: 7,
            border: '1px solid var(--border-subtle)', background: 'transparent',
            cursor: 'pointer', color: 'var(--text-main)', fontFamily: FONTS.sans,
          }}>Cancel</button>
          <button onClick={onConfirm} style={{
            padding: '7px 14px', fontSize: 'var(--font-xs)', fontWeight: 500, borderRadius: 7,
            border: 'none', cursor: 'pointer', fontFamily: FONTS.sans,
            background: danger ? 'var(--error)' : 'color-mix(in srgb, var(--info) 85%, transparent)',
            color: 'var(--accent-fg)', transition: 'opacity 0.15s',
          }}
            onMouseEnter={e => (e.currentTarget.style.opacity = '0.85')}
            onMouseLeave={e => (e.currentTarget.style.opacity = '1')}
          >{confirmLabel}</button>
        </div>
      </div>
    </div>
  );
}
