// Branch switcher - the surface `gitCheckoutBranch` / `gitCreateBranch` never
// had. Those wrappers are live (`terminalStore.checkoutBranch`,
// `terminalStore.createNewBranch`) but nothing a person could click; this is
// that UI.
//
// It belongs with git, not the terminal: the state it needs - the branch list,
// the current-branch marker, the worktree's cleanliness - is the same state the
// git panel already shows, and a `git switch` typed into a terminal is not a
// discoverable way to change branches.
//
// All the decision logic lives in `branchMachine.ts`. This file is effects,
// layout, and the copy. Every failure renders through `ErrorBlock`; there is no
// path where a rejected command leaves the list looking unchanged.
import { useCallback, useEffect, useMemo, useReducer, useState, type CSSProperties } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  PlusIcon as Add01Icon,
  WarningCircleIcon as Alert02Icon,
  CheckCircleIcon as CheckmarkCircle01Icon,
  TrashIcon as Delete02Icon,
  GitBranchIcon,
  DotsThreeIcon as MoreHorizontalIcon,
  PencilSimpleIcon as PencilEdit01Icon,
  ArrowClockwiseIcon as Refresh01Icon,
  MagnifyingGlassIcon as Search01Icon,
  CheckIcon as Tick02Icon,
} from '@phosphor-icons/react';
import {
  classifyCheckoutError,
  gitBranchList,
  gitDeleteBranch,
  gitRemoteBranches,
  gitRenameBranch,
  gitSwitchBranch,
  gitCreateAndSwitchBranch,
  gitWorktree,
  type GitBranchInfo,
} from '../../lib/api/git';
import { useStore } from '../../store';
import { FONTS } from '../agentic/constants';
import {
  Divider,
  EASE,
  ErrorBlock,
  GhostButton,
  PanelBody,
  PanelHeader,
  SectionLabel,
  StateBlock,
  type Tone,
} from '../cost/PanelChrome';
import {
  branchReducer,
  describeDirtyWorktree,
  filterBranches,
  INITIAL_BRANCH_STATE,
} from './branchMachine';

const REFUSAL_TONE: Record<string, Tone> = {
  dirty: 'warning',
  locked: 'warning',
  'in-progress': 'warning',
  pro: 'default',
};

export interface BranchSwitcherProps {
  /** Falls back to the store's `currentDir` when omitted. */
  dir?: string | null;
  /** Called after a successful switch/create so the host can refresh its git state. */
  onSwitched?: (branch: string) => void;
  /** Force the branch list open. Mostly for hosts that own a popover. */
  defaultOpen?: boolean;
}

export default function BranchSwitcher({ dir, onSwitched }: BranchSwitcherProps) {
  const storeDir = useStore((s) => s.currentDir);
  const forceRefreshGit = useStore((s) => s.forceRefreshGit);
  const loadDirectoryTree = useStore((s) => s.loadDirectoryTree);
  const addNotification = useStore((s) => s.addNotification);

  const target = dir ?? storeDir;
  const [state, dispatch] = useReducer(branchReducer, INITIAL_BRANCH_STATE);
  const [query, setQuery] = useState('');
  const [epoch, setEpoch] = useState(0);
  const [creating, setCreating] = useState(false);
  /** Set while the create form is actually renaming an existing branch. */
  const [renameTarget, setRenameTarget] = useState<string | null>(null);
  const [branchMenu, setBranchMenu] = useState<{ x: number; y: number; branch: GitBranchInfo } | null>(null);
  const [confirmDelete, setConfirmDelete] = useState<string | null>(null);
  const [remoteBranches, setRemoteBranches] = useState<string[]>([]);

  useEffect(() => {
    setBranchMenu(null);
    setConfirmDelete(null);
    setCreating(false);
    setRenameTarget(null);
  }, [target]);

  // Load: branch list + worktree snapshot. `git_branches` is the only branch
  // source the backend has, and it can answer with a "could not list" sentinel.
  useEffect(() => {
    let live = true;
    if (!target) {
      dispatch({ type: 'failed', message: 'No project is open.' });
      return;
    }
    dispatch({ type: 'load' });
    void (async () => {
      const [list, worktree] = await Promise.allSettled([gitBranchList(target), gitWorktree(target)]);
      const remote = await gitRemoteBranches(target).catch(() => []);
      if (!live) return;
      setRemoteBranches(Array.isArray(remote) ? remote : []);
      if (worktree.status === 'fulfilled') dispatch({ type: 'worktree', worktree: worktree.value });
      if (list.status === 'rejected') {
        dispatch({ type: 'failed', message: errorText(list.reason) });
        return;
      }
      dispatch({
        type: 'loaded',
        branches: list.value.branches,
        unavailable: list.value.unavailable,
      });
    })();
    return () => {
      live = false;
    };
  }, [target, epoch]);

  // The one place a git command is fired. Keyed off `pending`, which the
  // reducer only sets once the guards in `branchMachine` have passed - a dirty
  // worktree never reaches here.
  useEffect(() => {
    if (!state.pending || !target) return;
    const branch = state.selected;
    const mode = state.pending;
    let live = true;
    void (async () => {
      try {
        if (mode === 'switch') {
          if (!branch) {
            dispatch({ type: 'refused', failure: { refusal: 'no-selection', message: 'Pick a branch first.' } });
            return;
          }
          await gitSwitchBranch(target, branch);
        } else {
          const name = state.draft.trim();
          await gitCreateAndSwitchBranch(target, name);
          if (live) {
            dispatch({ type: 'created', branch: name });
            finish(name, `Created and switched to ${name}.`);
            return;
          }
        }
        if (!live || !branch) return;
        dispatch({ type: 'switched', branch });
        finish(branch, `Switched to ${branch}.`);
      } catch (error) {
        if (!live) return;
        dispatch({ type: 'refused', failure: classifyCheckoutError(error) });
      }
    })();
    return () => {
      live = false;
    };
    // `state.draft` is only read for the create path, which cannot be pending
    // while the draft changes (the reducer refuses a new action mid-flight).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [state.pending]);

  const { branches, current } = state;

  const finish = useCallback(
    (branch: string, message: string, switched = true) => {
      if (switched) onSwitched?.(branch);
      // The backend's own caches (status, file list) have to hear about it.
      forceRefreshGit();
      void loadDirectoryTree();
      addNotification(message, 'success');
    },
    [onSwitched, forceRefreshGit, loadDirectoryTree, addNotification],
  );

  // Rename reuses the create form; `renameTarget` decides which command runs.
  const [managing, setManaging] = useState<string | null>(null);
  const submitRename = useCallback(async () => {
    if (!target || !renameTarget) return;
    const next = state.draft.trim();
    if (!next || next === renameTarget) {
      setCreating(false);
      setRenameTarget(null);
      return;
    }
    setManaging('rename');
    try {
      await gitRenameBranch(target, renameTarget, next);
      setCreating(false);
      setRenameTarget(null);
      setEpoch((n) => n + 1);
      finish(next, `Renamed ${renameTarget} to ${next}.`, false);
    } catch (e) {
      addNotification(`Rename failed: ${e instanceof Error ? e.message : String(e)}`, 'error');
    } finally {
      setManaging(null);
    }
  }, [target, renameTarget, state.draft, finish, addNotification]);

  const deleteBranch = useCallback(async () => {
    const name = confirmDelete;
    setConfirmDelete(null);
    if (!target || !name || name === current) return;
    setManaging(`delete:${name}`);
    try {
      // Non-force delete: git refuses to drop a branch with unmerged commits.
      await gitDeleteBranch(target, name, false);
      setEpoch((n) => n + 1);
      forceRefreshGit();
      addNotification(`Deleted branch ${name}.`, 'success');
    } catch (e) {
      addNotification(`Delete failed: ${e instanceof Error ? e.message : String(e)}`, 'error');
    } finally {
      setManaging(null);
    }
  }, [confirmDelete, target, current, forceRefreshGit, addNotification]);

  useEffect(() => {
    if (!branchMenu) return;
    const close = () => setBranchMenu(null);
    const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape') close(); };
    document.addEventListener('mousedown', close);
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('mousedown', close);
      document.removeEventListener('keydown', onKey);
    };
  }, [branchMenu]);

  // Destructured so the memo depends on the three fields it actually reads
  // rather than on the whole reducer state, which changes identity on every
  // action (`worktree`, `pending`, …) and would defeat the memo entirely.
  const visible = useMemo(() => filterBranches(branches, query, current), [branches, query, current]);

  const dirtySentence = describeDirtyWorktree(state.worktree);

  return (
    <div
      style={{
        display: 'flex',
        flexDirection: 'column',
        minHeight: 0,
        height: '100%',
        background: 'var(--bg-surface)',
        color: 'var(--text-main)',
        fontFamily: FONTS.sans,
      }}
    >
      <PanelHeader
        title="Branches"
        subtitle={state.current ? `On ${state.current}` : 'Pick a branch to work on.'}
        icon={GitBranchIcon}
        actions={
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}>
            <GhostButton
              title="Refresh the branch list"
              onClick={() => setEpoch((n) => n + 1)}
              busy={state.status === 'loading'}
            >
              <PhosphorIcon icon={Refresh01Icon} size={12} strokeWidth={1.7} color="currentColor" />
              Refresh
            </GhostButton>
            <GhostButton
              title="Create a branch"
              tone="accent"
              active={creating}
              onClick={() => { setRenameTarget(null); setCreating((v) => !v); }}
            >
              <PhosphorIcon icon={Add01Icon} size={12} strokeWidth={1.7} color="currentColor" />
              New
            </GhostButton>
          </span>
        }
      />
      <Divider />

      <PanelBody>
        {/* The standing condition. When a switch has just been refused for the
            same reason, the ErrorBlock below carries the identical sentence, so
            showing both would say it twice. */}
        {dirtySentence && state.failure?.refusal !== 'dirty' ? (
          <div
            style={{
              display: 'flex',
              alignItems: 'flex-start',
              gap: 6,
              padding: '8px 10px',
              borderRadius: 8,
              background: 'var(--overlay-hover)',
              boxShadow: 'inset 0 0 0 1px color-mix(in oklch, var(--warning) 30%, transparent)',
            }}
          >
            <span style={{ color: 'var(--warning)', display: 'flex', paddingTop: 1, flex: '0 0 auto' }}>
              <PhosphorIcon icon={Alert02Icon} size={13} strokeWidth={1.7} color="currentColor" />
            </span>
            <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-2xs)', color: 'var(--text-main)', lineHeight: 1.45 }}>
              {dirtySentence}
            </span>
          </div>
        ) : null}

        {state.failure ? (
          <ErrorBlock
            sentence={state.failure.message}
            detail={state.failure.detail}
            tone={REFUSAL_TONE[state.failure.refusal] ?? 'error'}
            onRetry={() => setEpoch((n) => n + 1)}
          />
        ) : null}

        <AnimatePresence initial={false}>
          {creating ? (
            <motion.div
              key="create"
              initial={{ opacity: 0, height: 0 }}
              animate={{ opacity: 1, height: 'auto' }}
              exit={{ opacity: 0, height: 0 }}
              transition={{ duration: 0.2, ease: EASE }}
              style={{ overflow: 'hidden' }}
            >
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  if (renameTarget) void submitRename();
                  else dispatch({ type: 'create' });
                }}
                style={{ display: 'flex', alignItems: 'center', gap: 6, paddingTop: 2 }}
              >
                <input
                  value={state.draft}
                  onChange={(e) => dispatch({ type: 'draft', value: e.target.value })}
                  placeholder={renameTarget ? 'New branch name' : 'feature/short-description'}
                  aria-label={renameTarget ? 'Rename branch' : 'New branch name'}
                  spellCheck={false}
                  style={{
                    flex: 1,
                    minWidth: 0,
                    padding: '5px 8px',
                    borderRadius: 7,
                    border: 'none',
                    boxShadow: 'inset 0 0 0 1px var(--border-subtle)',
                    background: 'var(--bg-base)',
                    color: 'var(--text-main)',
                    fontFamily: FONTS.mono,
                    fontSize: 'var(--font-xs)',
                  }}
                />
                <GhostButton
                  title={renameTarget ? 'Rename the branch' : 'Create the branch and switch to it'}
                  tone="accent"
                  busy={renameTarget ? managing === 'rename' : state.pending === 'create'}
                  onClick={() => { if (renameTarget) void submitRename(); else dispatch({ type: 'create' }); }}
                >
                  {renameTarget ? 'Rename' : 'Create'}
                </GhostButton>
              </form>
            </motion.div>
          ) : null}
        </AnimatePresence>

        {state.branches.length > 6 ? (
          <label style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
            <span style={{ color: 'var(--text-dim)', display: 'flex' }}>
              <PhosphorIcon icon={Search01Icon} size={12} strokeWidth={1.7} color="currentColor" />
            </span>
            <input
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Filter branches"
              aria-label="Filter branches"
              spellCheck={false}
              style={{
                flex: 1,
                minWidth: 0,
                padding: '4px 8px',
                borderRadius: 7,
                border: 'none',
                boxShadow: 'inset 0 0 0 1px var(--border-subtle)',
                background: 'var(--bg-base)',
                color: 'var(--text-main)',
                fontFamily: FONTS.mono,
                fontSize: 'var(--font-xs)',
              }}
            />
          </label>
        ) : null}

        {state.unavailable ? (
          <ErrorBlock
            sentence="Git could not open this repository, so the branch list is unavailable."
            detail="(could not list branches) - the backend substituted a placeholder for a failed read."
            tone="error"
            onRetry={() => setEpoch((n) => n + 1)}
          />
        ) : null}

        {state.status === 'ready' && !state.unavailable && state.branches.length === 0 ? (
          <StateBlock
            icon={<PhosphorIcon icon={GitBranchIcon} size={22} strokeWidth={1.4} color="currentColor" />}
            sentence="This repository has no local branches yet."
            action={
              <GhostButton title="Create the first branch" tone="accent" onClick={() => setCreating(true)}>
                Create a branch
              </GhostButton>
            }
          />
        ) : null}

        {visible.length > 0 ? (
          <>
            <SectionLabel>Local branches · {state.branches.length}</SectionLabel>
            <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
              {visible.map((branch) => (
                <BranchRow
                  key={branch.name}
                  branch={branch}
                  isCurrent={branch.name === state.current}
                  isSelected={branch.name === state.selected}
                  busy={state.pending === 'switch' && branch.name === state.selected}
                  disabled={state.pending !== null}
                  onSelect={() => dispatch({ type: 'select', name: branch.name })}
                  onSwitch={() => {
                    dispatch({ type: 'select', name: branch.name });
                    dispatch({ type: 'switch' });
                  }}
                  onMenu={(x, y) => setBranchMenu({ x, y, branch })}
                />
              ))}
            </div>
            {visible.length < state.branches.length ? (
              <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-3xs)', color: 'var(--text-faint)' }}>
                {state.branches.length - visible.length} hidden by the filter.
              </span>
            ) : null}
          </>
        ) : null}

        {remoteBranches.length > 0 ? (
          <>
            <SectionLabel>Remote branches · {remoteBranches.length}</SectionLabel>
            <div style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
              {remoteBranches.slice(0, 30).map((name) => (
                <div
                  key={name}
                  title={name}
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    gap: 6,
                    padding: '4px 7px',
                    borderRadius: 7,
                    background: 'var(--bg-base)',
                    fontFamily: FONTS.mono,
                    fontSize: 'var(--font-3xs)',
                    color: 'var(--text-muted)',
                  }}
                >
                  <PhosphorIcon icon={GitBranchIcon} size={11} strokeWidth={1.6} color="var(--text-faint)" />
                  <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>{name}</span>
                </div>
              ))}
            </div>
          </>
        ) : null}

        {state.status === 'ready' && state.branches.length > 0 && visible.length === 0 ? (
          <StateBlock
            icon={<PhosphorIcon icon={Search01Icon} size={20} strokeWidth={1.4} color="currentColor" />}
            sentence={`No branch matches "${query}".`}
          />
        ) : null}

        {state.selected && state.selected !== state.current ? (
          <div style={{ display: 'flex', alignItems: 'center', gap: 6, paddingTop: 2 }}>
            <GhostButton
              title={`Switch to ${state.selected}`}
              tone="accent"
              busy={state.pending === 'switch'}
              onClick={() => dispatch({ type: 'switch' })}
            >
              Switch to {state.selected}
            </GhostButton>
            <GhostButton title="Clear the selection" onClick={() => dispatch({ type: 'select', name: '' })}>
              Clear
            </GhostButton>
          </div>
        ) : null}

        {state.worktree ? (
          <span style={{ fontFamily: FONTS.sans, fontSize: 'var(--font-3xs)', color: 'var(--text-faint)', lineHeight: 1.45 }}>
            {state.worktree.detached
              ? 'Detached HEAD - there is no branch to come back to. Pick one to reattach.'
              : state.worktree.clean
                ? 'Working tree is clean, so a switch cannot lose anything.'
                : 'Working tree has uncommitted changes.'}
          </span>
        ) : null}
      </PanelBody>

      {branchMenu && (
        <div
          role="menu"
          onMouseDown={(e) => e.stopPropagation()}
          style={{
            position: 'fixed',
            left: Math.max(8, Math.min(branchMenu.x, window.innerWidth - 200)),
            top: Math.max(8, Math.min(branchMenu.y, window.innerHeight - 110)),
            zIndex: 9999,
            minWidth: 180,
            padding: 5,
            borderRadius: 9,
            background: 'var(--bg-panel)',
            boxShadow: 'var(--elevation-modal)',
            color: 'var(--text-main)',
            fontFamily: FONTS.sans,
          }}
        >
          <button
            role="menuitem"
            onClick={() => {
              setBranchMenu(null);
              setRenameTarget(branchMenu.branch.name);
              dispatch({ type: 'draft', value: branchMenu.branch.name });
              setCreating(true);
            }}
            style={menuItemStyle}
            onMouseEnter={(e) => { e.currentTarget.style.background = 'var(--overlay-hover)'; }}
            onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; }}
          >
            <PhosphorIcon icon={PencilEdit01Icon} size={13} strokeWidth={1.6} />
            Rename branch…
          </button>
          <button
            role="menuitem"
            disabled={branchMenu.branch.name === state.current || managing === `delete:${branchMenu.branch.name}`}
            onClick={() => {
              setConfirmDelete(branchMenu.branch.name);
              setBranchMenu(null);
            }}
            style={{
              ...menuItemStyle,
              color: branchMenu.branch.name === state.current ? 'var(--text-faint)' : 'var(--error)',
              cursor: branchMenu.branch.name === state.current ? 'default' : 'pointer',
            }}
            onMouseEnter={(e) => {
              if (branchMenu.branch.name !== state.current) e.currentTarget.style.background = 'color-mix(in srgb, var(--error) 9%, transparent)';
            }}
            onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; }}
          >
            <PhosphorIcon icon={Delete02Icon} size={13} strokeWidth={1.6} />
            Delete branch
          </button>
        </div>
      )}
      {confirmDelete && (
        <div
          role="alertdialog"
          aria-modal="true"
          aria-label={`Delete branch ${confirmDelete}`}
          style={{
            position: 'fixed', inset: 0, zIndex: 9999,
            display: 'flex', alignItems: 'center', justifyContent: 'center',
            background: 'color-mix(in srgb, var(--bg-deep) 62%, transparent)',
            padding: 24,
          }}
        >
          <div
            style={{
              width: '100%', maxWidth: 360, padding: 16, borderRadius: 11,
              background: 'var(--bg-panel)', boxShadow: 'var(--elevation-modal)',
              color: 'var(--text-main)', fontFamily: FONTS.sans,
            }}
          >
            <div style={{ fontSize: 'var(--font-sm)', fontWeight: 600, marginBottom: 6 }}>
              Delete branch “{confirmDelete}”?
            </div>
            <div style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-muted)', lineHeight: 1.5, marginBottom: 14 }}>
              Git will refuse if the branch has unmerged commits. This cannot be undone.
            </div>
            <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 7 }}>
              <GhostButton title="Cancel" onClick={() => setConfirmDelete(null)}>Cancel</GhostButton>
              <button
                onClick={() => void deleteBranch()}
                style={{
                  height: 28, padding: '0 12px', border: 'none', borderRadius: 7,
                  background: 'color-mix(in srgb, var(--error) 14%, transparent)',
                  color: 'var(--error)', fontFamily: FONTS.sans, fontSize: 'var(--font-2xs)',
                  fontWeight: 600, cursor: 'pointer',
                }}
              >
                Delete branch
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

const menuItemStyle: CSSProperties = {
  display: 'flex',
  alignItems: 'center',
  gap: 8,
  width: '100%',
  padding: '7px 9px',
  border: 'none',
  borderRadius: 6,
  background: 'transparent',
  color: 'var(--text-main)',
  fontSize: 'var(--font-xs)',
  fontFamily: 'var(--font-sans)',
  textAlign: 'left',
  cursor: 'pointer',
};

function BranchRow({
  branch,
  isCurrent,
  isSelected,
  busy,
  disabled,
  onSelect,
  onSwitch,
  onMenu,
}: {
  branch: GitBranchInfo;
  isCurrent: boolean;
  isSelected: boolean;
  busy: boolean;
  disabled: boolean;
  onSelect: () => void;
  onSwitch: () => void;
  onMenu: (x: number, y: number) => void;
}) {
  return (
    <div
      style={{
        display: 'flex',
        alignItems: 'center',
        gap: 7,
        padding: '5px 7px',
        borderRadius: 7,
        background: isSelected ? 'var(--overlay-active)' : 'var(--bg-base)',
        opacity: disabled && !busy ? 0.55 : 1,
      }}
      onMouseEnter={(e) => {
        if (!isSelected) e.currentTarget.style.background = 'var(--overlay-hover)';
      }}
      onMouseLeave={(e) => {
        e.currentTarget.style.background = isSelected ? 'var(--overlay-active)' : 'var(--bg-base)';
      }}
    >
      <button
        type="button"
        onClick={onSelect}
        aria-current={isCurrent || undefined}
        title={isCurrent ? `On ${branch.name}` : `Select ${branch.name}`}
        style={{
          display: 'flex',
          alignItems: 'center',
          gap: 6,
          flex: 1,
          minWidth: 0,
          background: 'transparent',
          border: 'none',
          padding: 0,
          cursor: 'pointer',
          textAlign: 'left',
        }}
      >
        <span
          style={{
            color: isCurrent ? 'var(--accent)' : 'var(--text-faint)',
            display: 'flex',
            flex: '0 0 auto',
          }}
        >
          <PhosphorIcon
            icon={isCurrent ? CheckmarkCircle01Icon : GitBranchIcon}
            size={12}
            strokeWidth={1.7}
            color="currentColor"
          />
        </span>
        <span
          style={{
            fontFamily: FONTS.mono,
            fontSize: 'var(--font-xs)',
            color: isCurrent ? 'var(--text-main)' : 'var(--text-muted)',
            overflow: 'hidden',
            textOverflow: 'ellipsis',
            whiteSpace: 'nowrap',
          }}
        >
          {branch.name}
        </span>
        {branch.upstream ? (
          <span
            style={{
              fontFamily: FONTS.mono,
              fontSize: 'var(--font-3xs)',
              color: 'var(--text-faint)',
              overflow: 'hidden',
              textOverflow: 'ellipsis',
              whiteSpace: 'nowrap',
              flex: '0 1 auto',
            }}
            title={`Tracks ${branch.upstream}`}
          >
            {branch.upstream}
          </span>
        ) : null}
      </button>
      {!isCurrent ? (
        // The row's own Switch disappears once it is selected: the single CTA
        // at the bottom of the panel takes over, so there is never two controls
        // with the same accessible name doing the same thing.
        isSelected ? null : (
          <GhostButton
            title={`Switch to ${branch.name}`}
            tone="accent"
            busy={busy}
            onClick={onSwitch}
          >
            {busy ? 'Switching' : 'Switch'}
          </GhostButton>
        )
      ) : (
        <span
          style={{
            display: 'inline-flex',
            alignItems: 'center',
            gap: 4,
            fontFamily: FONTS.sans,
            fontSize: 'var(--font-3xs)',
            color: 'var(--accent)',
            flex: '0 0 auto',
          }}
        >
          <PhosphorIcon icon={Tick02Icon} size={10} strokeWidth={2} color="currentColor" />
          current
        </span>
      )}
      <button
        type="button"
        title={`Manage ${branch.name}`}
        aria-label={`Manage ${branch.name}`}
        onClick={(e) => {
          const rect = e.currentTarget.getBoundingClientRect();
          onMenu(rect.left - 140, rect.bottom + 4);
        }}
        style={{
          display: 'inline-flex',
          alignItems: 'center',
          justifyContent: 'center',
          width: 22,
          height: 22,
          border: 'none',
          borderRadius: 5,
          background: 'transparent',
          color: 'var(--text-dim)',
          cursor: 'pointer',
          flex: '0 0 auto',
        }}
        onMouseEnter={(e) => { e.currentTarget.style.background = 'var(--overlay-hover)'; e.currentTarget.style.color = 'var(--text-main)'; }}
        onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; e.currentTarget.style.color = 'var(--text-dim)'; }}
      >
        <PhosphorIcon icon={MoreHorizontalIcon} size={13} strokeWidth={1.7} color="currentColor" />
      </button>
    </div>
  );
}

function errorText(error: unknown): string {
  if (error instanceof Error) return error.message;
  if (typeof error === 'string') return error;
  const message = (error as { message?: string })?.message;
  return typeof message === 'string' ? message : 'Could not read the branch list.';
}
