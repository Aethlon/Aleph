import { useCallback, useEffect, useRef, useState } from 'react';
import type { CSSProperties, KeyboardEvent as ReactKeyboardEvent } from 'react';
import { open as openDialog } from '@tauri-apps/plugin-dialog';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from '../../packages/ui/primitives/popover';
import {
  CaretDownIcon,
  CheckCircleIcon,
  DesktopIcon as ComputerIcon,
  FolderIcon,
  GearIcon,
  GitBranchIcon,
  PlugsIcon,
  PlusIcon,
  TerminalWindowIcon,
  WarningCircleIcon,
  XIcon,
} from '@phosphor-icons/react';
import { useNarrowRail } from '../layout';
import { useHaruStore } from '../../store/haruStore';
import { useAgentWindowStore } from '../agentStore';
import { requestSettingsTab } from '../../components/settings/settingsNav';
import { scmCheckout, type ScmBranchItem } from '../../lib/api/scm';
import {
  remoteServersList,
  remoteServerTest,
  remoteSshConfigDiscover,
  remoteSshConfigImport,
  type RemoteServer,
  type SshConfigDiscovery,
  type SshConfigHost,
} from '../../lib/api/remoteServers';
import {
  checkoutBlock,
  currentBranch,
  dirtyLabel,
  isDetachedHead,
  localBranches,
  occupiedBranches,
  otherWorktrees,
} from './sessionTarget';
import { invalidateRepoFacts, useRepoFacts } from './repoFacts';
import ProjectPickerDialog from './ProjectPickerDialog';

type MenuId = 'location' | 'branch' | null;

const popoverStyle = (width: string, sheet = false): CSSProperties => ({
  width,
  maxHeight: 'min(420px, 58vh)',
  overflowY: 'auto',
  zIndex: 500,
  // Compact dropdown by default; narrow keeps its own padded sheet frame.
  padding: sheet ? '6px 8px calc(10px + env(safe-area-inset-bottom, 0px))' : 4,
  borderRadius: 12,
  background: 'var(--bg-panel)',
  border: '1px solid var(--border-subtle)',
  boxShadow: 'var(--elevation-modal)',
});

/**
 * Narrow bottom-sheet chrome shared by every scope-bar picker: a grabber, the
 * sheet's title and one plain close button. The sheet presentation itself
 * (full-width, anchored above the bar, slide-up) lives in
 * `styles/responsive.css` under `.haw-scope-sheet`, and one backdrop for
 * whichever menu is open is rendered by the bar below — one host, not a
 * one-off per picker. Escape and focus restore stay with the Radix popover;
 * desktop never renders this.
 */
function ScopeSheetChrome({
  title,
  onClose,
}: {
  title: string;
  onClose: () => void;
}) {
  return (
    <div className="haw-scope-sheet-chrome">
      <span className="haw-scope-sheet-grabber" aria-hidden="true" />
      <div className="haw-scope-sheet-head">
        <span className="haw-scope-sheet-title">{title}</span>
        <button
          type="button"
          className="haw-scope-sheet-close"
          aria-label="Close"
          onClick={onClose}
        >
          <PhosphorIcon icon={XIcon} size={18} strokeWidth={1.8} color="currentColor" />
        </button>
      </div>
    </div>
  );
}

function baseName(path: string | null): string {
  if (!path) return 'No project';
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

function describeError(cause: unknown): string {
  const text = cause instanceof Error ? cause.message : String(cause ?? '');
  return text.replace(/\s+/g, ' ').trim() || 'Git did not return a reason.';
}

/** The Tauri bridge is only present in the desktop/webview host. */
function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

function serverStatusLabel(server: RemoteServer, tested?: { ok: boolean; text: string }): string {
  if (tested) return tested.text;
  switch (server.status) {
    case 'online':
      return 'Connected';
    case 'connecting':
      return 'Connecting';
    case 'error':
      return 'Connection failed';
    case 'needs_credential':
      return 'Needs credentials';
    case 'host_key_unverified':
      return 'Verify host key';
    default:
      return server.has_credential ? 'Not tested' : 'Needs credentials';
  }
}

export default function ProjectScopeBar({
  projectPath,
  onProjectChange,
  generalChat = false,
  worktreeEnabled,
  onToggleWorktree,
  baseBranch,
  onBaseBranchChange,
  sshServerId,
  onSshServerChange,
  busy = false,
}: {
  projectPath: string | null;
  onProjectChange: (path: string | null) => void;
  /** General chat is project-scoped conversation; it never creates a worktree. */
  generalChat?: boolean;
  worktreeEnabled: boolean;
  onToggleWorktree: () => void;
  /** Explicit base for a new worktree; null means the checkout's HEAD. */
  baseBranch: string | null;
  onBaseBranchChange: (branch: string | null) => void;
  /** Saved SSH profile selected as the location, or null for this computer. */
  sshServerId: string | null;
  onSshServerChange: (serverId: string | null) => void;
  /** A submit is in flight; the target must not move underneath it. */
  busy?: boolean;
}) {
  const projects = useHaruStore((s) => s.projects);
  const addProject = useHaruStore((s) => s.addProject);
  const setSettingsOpen = useAgentWindowStore((s) => s.setSettingsOpen);
  const narrow = useNarrowRail();
  const worktreeActive = !generalChat && worktreeEnabled;

  const [openMenu, setOpenMenu] = useState<MenuId>(null);
  const [projectOpen, setProjectOpen] = useState(false);
  const locationMenuRef = useRef<HTMLDivElement>(null);
  const branchMenuRef = useRef<HTMLDivElement>(null);

  const { facts: git, refreshing: gitRefreshing, refresh: refreshGit } = useRepoFacts(projectPath);
  const [switchingBranch, setSwitchingBranch] = useState<string | null>(null);
  const [pendingSwitch, setPendingSwitch] = useState<string | null>(null);
  const [branchActionError, setBranchActionError] = useState<string | null>(null);
  const [switchExpanded, setSwitchExpanded] = useState(false);
  const [baseExpanded, setBaseExpanded] = useState(false);
  const [worktreesExpanded, setWorktreesExpanded] = useState(false);

  const [servers, setServers] = useState<RemoteServer[]>([]);
  const [serversState, setServersState] = useState<'idle' | 'loading' | 'ready' | 'error'>('idle');
  const [serversError, setServersError] = useState<string | null>(null);
  const [testingServer, setTestingServer] = useState<string | null>(null);
  const [serverTests, setServerTests] = useState<Record<string, { ok: boolean; text: string }>>({});
  const [discovery, setDiscovery] = useState<SshConfigDiscovery | null>(null);
  const [discoveryState, setDiscoveryState] = useState<'idle' | 'loading' | 'ready' | 'error'>('idle');
  const [importingAlias, setImportingAlias] = useState<string | null>(null);
  const [discoveryActionError, setDiscoveryActionError] = useState<string | null>(null);

  const selectedProject = projects.find((project) => project.path === projectPath) ?? null;
  const projectLabel =
    selectedProject?.name ?? (projectPath ? baseName(projectPath) : generalChat ? 'default' : 'No project');

  const loadServers = useCallback(async () => {
    setServersState((state) => (state === 'ready' ? state : 'loading'));
    setServersError(null);
    try {
      const list = await remoteServersList(projectPath ?? null);
      setServers(list);
      setServersState('ready');
    } catch (cause) {
      setServers([]);
      setServersState('error');
      setServersError(describeError(cause));
    }
  }, [projectPath]);

  const loadDiscovery = useCallback(async () => {
    setDiscoveryState((state) => (state === 'ready' ? state : 'loading'));
    setDiscoveryActionError(null);
    try {
      setDiscovery(await remoteSshConfigDiscover(projectPath ?? null));
      setDiscoveryState('ready');
    } catch {
      setDiscovery(null);
      setDiscoveryState('error');
    }
  }, [projectPath]);

  useEffect(() => {
    void loadServers();
    void loadDiscovery();
  }, [loadServers, loadDiscovery]);



  // Invalidate the target cache on background SCM changes (checkout, worktree
  // add/remove, stage/commit from any surface). The active hook refetches.
  useEffect(() => {
    let dispose: (() => void) | undefined;
    let disposed = false;
    void import('@tauri-apps/api/event')
      .then(({ listen }) =>
        listen<{ repoPath?: string }>('scm:repo-updated', (event) => {
          if (!disposed) invalidateRepoFacts(event.payload?.repoPath ?? null);
        }),
      )
      .then((unlisten) => {
        if (disposed) unlisten();
        else dispose = unlisten;
      })
      .catch(() => {
        /* not all hosts (tests/browser previews) expose the native event bus */
      });
    return () => {
      disposed = true;
      dispose?.();
    };
  }, []);

  // A submit freezes the target; close every surface so a stale click cannot
  // change where the in-flight run is about to write.
  useEffect(() => {
    if (!busy) return;
    setOpenMenu(null);
    setProjectOpen(false);
  }, [busy]);

  useEffect(() => {
    setBranchActionError(null);
    setPendingSwitch(null);
    setSwitchExpanded(false);
    setBaseExpanded(false);
    setWorktreesExpanded(false);
    setOpenMenu(null);
    setDiscoveryActionError(null);
  }, [projectPath]);

  // If the chosen base branch disappears, fall back to the checkout's HEAD
  // instead of sending a ref the backend can no longer resolve.
  useEffect(() => {
    if (!baseBranch || git.status !== 'ready') return;
    const exists = git.branches.some((branch) => !branch.isRemote && branch.name === baseBranch);
    if (!exists) onBaseBranchChange(null);
  }, [baseBranch, git.branches, git.status, onBaseBranchChange]);

  const current = currentBranch(git.branches);
  const detached = isDetachedHead(git);
  const local = localBranches(git.branches);
  const occupied = occupiedBranches(git.worktrees, projectPath);
  const others = otherWorktrees(git.worktrees, projectPath);
  const dirty = dirtyLabel(git.dirtyCount);
  const selectedServer = servers.find((server) => server.id === sshServerId) ?? null;

  // Host discovery talks to the desktop backend. In a plain browser tab (or
  // any host without the Tauri bridge) there is nothing to connect to, so the
  // sheet reports one quiet "unavailable" state instead of a raw transport
  // error from each of the two loaders. Technical detail is only offered as a
  // disclosure in the desktop host, never as visible error copy.
  const sshUnavailable = serversState === 'error' || discoveryState === 'error';
  const sshUnavailableDetail = [
    serversError,
    discoveryState === 'error' ? 'Could not read ~/.ssh/config.' : null,
  ]
    .filter(Boolean)
    .join('\n');
  const showSshDetail = isTauriRuntime() && sshUnavailableDetail.length > 0;
  const retrySshHosts = () => {
    void loadServers();
    void loadDiscovery();
  };

  const branchLabel = (() => {
    if (!projectPath) return 'No project';
    if (worktreeActive && baseBranch) return baseBranch;
    if (git.status === 'loading' || git.status === 'idle') return 'Checking Git';
    if (git.status === 'error') return 'No Git repository';
    if (current) return current.name;
    if (detached) return 'Detached HEAD';
    return local.length > 0 ? 'No current branch' : 'No commits yet';
  })();

  const chooseMode = (worktree: boolean) => {
    setBranchActionError(null);
    if (generalChat && worktree) return;
    if (worktree !== worktreeActive) onToggleWorktree();
    if (!worktree) {
      setBaseExpanded(false);
      setSwitchExpanded(false);
    } else {
      setSwitchExpanded(false);
      setBaseExpanded(false);
    }
    setPendingSwitch(null);
  };

  const switchCheckout = async (branch: ScmBranchItem) => {
    if (!projectPath) return;
    setSwitchingBranch(branch.name);
    setBranchActionError(null);
    try {
      // The cached facts may be seconds old. Re-read immediately before the
      // real checkout; git is still the final authority if it changed again.
      const fresh = await refreshGit(true);
      const freshOccupied = occupiedBranches(fresh.worktrees, projectPath);
      const target = fresh.branches.find(
        (candidate) => !candidate.isRemote && candidate.name === branch.name,
      );
      if (!target) {
        setBranchActionError('That branch no longer exists. The list has been refreshed.');
        return;
      }
      const block = checkoutBlock(target, fresh, freshOccupied);
      if (block.code && block.code !== 'current') {
        setBranchActionError(block.reason ?? 'This checkout cannot switch to that branch.');
        return;
      }
      if (block.code === 'current') {
        setPendingSwitch(null);
        return;
      }
      await scmCheckout(projectPath, branch.name);
      setPendingSwitch(null);
      invalidateRepoFacts(projectPath);
      await refreshGit(true);
    } catch (cause) {
      setBranchActionError(describeError(cause));
      invalidateRepoFacts(projectPath);
      await refreshGit(true).catch(() => undefined);
    } finally {
      setSwitchingBranch(null);
    }
  };

  const chooseBase = (branch: string | null) => {
    onBaseBranchChange(branch);
    setBaseExpanded(false);
  };

  const testServer = async (server: RemoteServer) => {
    setTestingServer(server.id);
    try {
      const result = await remoteServerTest(server.id);
      setServerTests((currentTests) => ({
        ...currentTests,
        [server.id]: {
          ok: result.ok,
          text: result.ok
            ? `Connected${result.latency_ms != null ? ` - ${result.latency_ms}ms` : ''}`
            : result.detail || 'Connection failed',
        },
      }));
    } catch (cause) {
      setServerTests((currentTests) => ({
        ...currentTests,
        [server.id]: { ok: false, text: describeError(cause) },
      }));
    } finally {
      setTestingServer(null);
    }
  };

  const importDiscovered = async (host: SshConfigHost) => {
    if (importingAlias) return;
    if (host.has_proxy_jump || host.has_proxy_command) {
      setDiscoveryActionError(
        'This alias uses ProxyJump or ProxyCommand. Aleph does not import jump routes; add it in Settings and choose a saved jump host.',
      );
      return;
    }
    setImportingAlias(host.alias);
    setDiscoveryActionError(null);
    try {
      const saved = await remoteSshConfigImport(host.alias, projectPath ?? null);
      setServers((currentServers) => [
        ...currentServers.filter((server) => server.id !== saved.id),
        saved,
      ]);
      setDiscovery((currentDiscovery) =>
        currentDiscovery
          ? {
              ...currentDiscovery,
              hosts: currentDiscovery.hosts.map((entry) =>
                entry.alias === host.alias
                  ? { ...entry, already_saved: true, saved_server_id: saved.id }
                  : entry,
              ),
            }
          : currentDiscovery,
      );
      onSshServerChange(saved.id);
      setOpenMenu(null);
    } catch (cause) {
      setDiscoveryActionError(describeError(cause));
    } finally {
      setImportingAlias(null);
    }
  };

  const openServerSettings = () => {
    requestSettingsTab('secrets');
    setSettingsOpen(true);
    setOpenMenu(null);
  };

  const browseFolder = async () => {
    try {
      const picked = await openDialog({
        directory: true,
        multiple: false,
        title: 'Add a project directory',
      });
      if (!picked) return;
      const existing = projects.find((project) => project.path === picked);
      if (existing) {
        onProjectChange(existing.path);
      } else {
        const project = await addProject(picked as string);
        onProjectChange(project.path);
      }
      setProjectOpen(false);
    } catch (error) {
      console.warn('[haru-agent] project browse failed', error);
    }
  };

  const filteredServers = servers;

  const isDiscoveredSaved = (host: SshConfigHost) =>
    host.already_saved ||
    servers.some(
      (server) =>
        server.host.toLowerCase() === host.host_name.toLowerCase() &&
        server.port === host.port &&
        server.username === host.username,
    );

  const unsavedDiscoveredCount = (discovery?.hosts ?? []).filter(
    (host) => !isDiscoveredSaved(host),
  ).length;

  const discoveredHosts = (discovery?.hosts ?? []).filter(
    (host) => !isDiscoveredSaved(host),
  );

  const sshConfigNote = (() => {
    if (discoveryState === 'idle' || discoveryState === 'loading') {
      return 'Checking ~/.ssh/config…';
    }
    // A failed read is shown once, by the consolidated unavailable state above
    // the list, not again here with a second Retry.
    if (discoveryState === 'error') return null;
    if (discovery?.primary_error) return discovery.primary_error;
    if (!discovery?.ssh_dir_present) return 'No ~/.ssh folder was found on this computer.';
    if (!discovery.config_path) return 'No ~/.ssh/config file was found on this computer.';
    if (discovery.hosts.length === 0) {
      return discovery.skipped_patterns > 0
        ? 'No named Host aliases; wildcard patterns are skipped.'
        : 'No named Host aliases in ~/.ssh/config.';
    }
    if (unsavedDiscoveredCount === 0) return 'All ~/.ssh/config aliases are already saved.';
    if (discoveredHosts.length === 0) return 'No SSH alias matches that search.';
    return null;
  })();

  const handleMenuOpenChange = (menu: Exclude<MenuId, null>, open: boolean) => {
    if (busy) {
      if (!open) setOpenMenu(null);
      return;
    }
    setOpenMenu(open ? menu : null);
    if (!open) {
      if (menu === 'branch') {
        setPendingSwitch(null);
        setSwitchExpanded(false);
        setBaseExpanded(false);
        setWorktreesExpanded(false);
      }
      return;
    }
    setPendingSwitch(null);
    if (menu === 'branch') {
      setBranchActionError(null);
      setIsBranchExpanded(false);
      // Cached facts show immediately; this refreshes them in the background.
      void refreshGit(true);
    }
    if (menu === 'location') {
      setDiscoveryActionError(null);
      // Keep the cached lists on screen while refreshing saved profiles and
      // ~/.ssh/config, so a host added in Settings is there when the menu opens.
      void loadServers();
      void loadDiscovery();
    }
  };

  const closeOpenMenu = () => {
    if (openMenu) handleMenuOpenChange(openMenu, false);
  };

  const setIsBranchExpanded = (value: boolean) => {
    if (worktreeActive) setBaseExpanded(value);
    else setSwitchExpanded(value);
  };

  /** Arrow navigation for the popover menus; Tab and Escape keep native behavior. */
  const onMenuKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    const items = Array.from(
      event.currentTarget.querySelectorAll<HTMLElement>(
        '[role="menuitemradio"], [role="menuitem"], [role="option"]',
      ),
    ).filter((item) => !item.hasAttribute('disabled') && item.getAttribute('aria-disabled') !== 'true');
    if (items.length === 0) return;
    event.preventDefault();
    const active = document.activeElement as HTMLElement | null;
    const index = active ? items.indexOf(active) : -1;
    let next = 0;
    if (event.key === 'End') next = items.length - 1;
    else if (event.key === 'ArrowUp') next = index <= 0 ? items.length - 1 : index - 1;
    else if (event.key === 'ArrowDown') next = index < 0 || index === items.length - 1 ? 0 : index + 1;
    items[next].focus();
  };

  const worktreeDisabled = !projectPath || git.status === 'error';
  const branchExpandOpen = worktreeActive ? baseExpanded : switchExpanded;
  const baseLabel = baseBranch ?? current?.name ?? (detached ? 'Detached HEAD' : 'HEAD');

  return (
    <>
      {/* One shared sheet backdrop for whichever picker is open (narrow). */}
      {narrow && openMenu && (
        <div
          className="haw-scope-sheet-backdrop"
          aria-hidden="true"
          onClick={closeOpenMenu}
        />
      )}
      <div className="haw-scope-bar" aria-label="Session target">
        {/* Location: this computer or any saved/discovered SSH host. */}
        <div className="haw-scope-control">
          <Popover
            open={openMenu === 'location'}
            onOpenChange={(open) => handleMenuOpenChange('location', open)}
          >
            <PopoverTrigger asChild>
              <button
                type="button"
                className="haw-scope-trigger haw-scope-location"
                aria-haspopup="menu"
                aria-label={`Location: ${
                  sshServerId
                    ? `remote tools on ${selectedServer?.name ?? 'SSH host'}; agent runs on This Computer`
                    : 'This computer'
                }`}
                disabled={busy}
                title={
                  sshServerId
                    ? `Use remote tools on ${selectedServer?.name ?? 'this host'} · agent runs on This Computer`
                    : 'Runs the agent on this machine'
                }
              >
                <PhosphorIcon
                  icon={sshServerId ? TerminalWindowIcon : ComputerIcon}
                  size={19}
                  strokeWidth={1.6}
                  color="currentColor"
                />
                <span className="haw-scope-name">
                  {sshServerId ? `Remote: ${selectedServer?.name ?? 'SSH host'}` : 'This computer'}
                </span>
                <PhosphorIcon
                  icon={CaretDownIcon}
                  size={13}
                  strokeWidth={1.8}
                  color="currentColor"
                  style={{
                    opacity: 0.5,
                    transform: openMenu === 'location' ? 'rotate(180deg)' : 'none',
                    transition: 'transform 0.16s ease',
                  }}
                />
              </button>
            </PopoverTrigger>

            <PopoverContent
              ref={locationMenuRef}
              className={`haw-scope-popover haw-scope-popover--location${narrow ? ' haw-scope-sheet' : ''}`}
              side="top"
              align={narrow ? 'center' : 'start'}
              sideOffset={narrow ? 0 : 6}
              collisionPadding={12}
              role="menu"
              aria-label="Where this session runs"
              onKeyDown={onMenuKeyDown}
              onOpenAutoFocus={(event) => {
                event.preventDefault();
                locationMenuRef.current
                  ?.querySelector<HTMLElement>('[role="menuitemradio"]')
                  ?.focus();
              }}
              style={popoverStyle('min(320px, calc(100vw - 24px))', narrow)}
            >
              {narrow && (
                <ScopeSheetChrome
                  title="Where this session runs"
                  onClose={() => handleMenuOpenChange('location', false)}
                />
              )}

              <button
                type="button"
                role="menuitemradio"
                aria-checked={!sshServerId}
                className="haw-scope-option"
                data-active={!sshServerId}
                onClick={() => {
                  onSshServerChange(null);
                  setOpenMenu(null);
                }}
              >
                <span className="haw-scope-option-icon">
                  <PhosphorIcon icon={ComputerIcon} size={17} strokeWidth={1.6} color="currentColor" />
                </span>
                <span className="haw-scope-item-copy">
                  <span className="haw-scope-item-name">This computer</span>
                  <span className="haw-scope-item-path">Crew runs locally in the selected project</span>
                </span>
                {!sshServerId && (
                  <PhosphorIcon icon={CheckCircleIcon} size={15} strokeWidth={1.8} color="currentColor" />
                )}
              </button>

              {sshUnavailable && (
                <div className="haw-scope-ssh-state" role="status">
                  <span className="haw-scope-ssh-state-line">
                    <PhosphorIcon
                      icon={WarningCircleIcon}
                      size={14}
                      strokeWidth={1.8}
                      color="currentColor"
                    />
                    SSH hosts aren't available here
                  </span>
                  <button type="button" className="haw-scope-inline-action" onClick={retrySshHosts}>
                    Retry
                  </button>
                  {showSshDetail && (
                    <details className="haw-scope-technical">
                      <summary>Technical details</summary>
                      <code>{sshUnavailableDetail}</code>
                    </details>
                  )}
                </div>
              )}

              {serversState === 'ready' && filteredServers.length > 0 && (
                <div className="haw-scope-menu-head haw-scope-menu-head--sub">
                  <span>Saved SSH hosts</span>
                  <span className="haw-scope-menu-count">{servers.length}</span>
                </div>
              )}

              <div className="haw-scope-list haw-scope-host-list">
                {(serversState === 'idle' || serversState === 'loading') && (
                  <div className="haw-scope-empty">Checking saved SSH hosts…</div>
                )}
                {serversState === 'ready' && filteredServers.length === 0 && (
                  <div className="haw-scope-empty">
                    {servers.length === 0
                      ? 'No saved SSH hosts yet. Import one below or add it in Settings.'
                      : 'No saved host matches that search.'}
                  </div>
                )}
                {serversState === 'ready' &&
                  filteredServers.map((server) => {
                    const tested = serverTests[server.id];
                    const active = server.id === sshServerId;
                    const status = serverStatusLabel(server, tested);
                    const healthy = tested?.ok ?? server.status === 'online';
                    return (
                      <div className="haw-scope-host" key={server.id} data-active={active}>
                        <button
                          type="button"
                          role="menuitemradio"
                          aria-checked={active}
                          className="haw-scope-host-main"
                          onClick={() => {
                            onSshServerChange(server.id);
                            setOpenMenu(null);
                          }}
                        >
                          <span className="haw-scope-item-copy">
                            <span className="haw-scope-item-name">{server.name}</span>
                            <span className="haw-scope-item-path">
                              {server.username}@{server.host}:{server.port}
                            </span>
                            <span
                              className="haw-scope-host-status"
                              data-healthy={healthy ? 'true' : 'false'}
                              title={status}
                            >
                              <span className="haw-scope-host-dot" aria-hidden />
                              {status}
                            </span>
                          </span>
                          {active && (
                            <PhosphorIcon icon={CheckCircleIcon} size={15} strokeWidth={1.8} color="currentColor" />
                          )}
                        </button>
                        <button
                          type="button"
                          className="haw-scope-host-action"
                          aria-label={`Test connection to ${server.name}`}
                          title="Test connection"
                          disabled={testingServer === server.id}
                          onClick={() => void testServer(server)}
                        >
                          <PhosphorIcon icon={PlugsIcon} size={15} strokeWidth={1.7} color="currentColor" />
                        </button>
                        <button
                          type="button"
                          className="haw-scope-host-action"
                          aria-label={`Manage ${server.name}`}
                          title="Manage this SSH host"
                          onClick={openServerSettings}
                        >
                          <PhosphorIcon icon={GearIcon} size={15} strokeWidth={1.7} color="currentColor" />
                        </button>
                      </div>
                    );
                  })}
              </div>

              {discoveredHosts.length > 0 && (
                <>
                  <div className="haw-scope-menu-head haw-scope-menu-head--sub">
                    <span>Found in ~/.ssh/config</span>
                    <span className="haw-scope-menu-count">{discoveredHosts.length}</span>
                  </div>
                  <div className="haw-scope-list haw-scope-host-list">
                    {discoveredHosts.map((host) => {
                      const unsupported = host.has_proxy_jump || host.has_proxy_command;
                      const importing = importingAlias === host.alias;
                      return (
                        <div className="haw-scope-host haw-scope-host--discovered" key={host.alias}>
                          <button
                            type="button"
                            role="menuitem"
                            className="haw-scope-host-main"
                            disabled={importing}
                            title={
                              unsupported
                                ? 'ProxyJump and ProxyCommand routes are not imported'
                                : `Import ${host.alias} from ${host.source}`
                            }
                            onClick={() => void importDiscovered(host)}
                          >
                            <span className="haw-scope-item-copy">
                              <span className="haw-scope-item-name">{host.alias}</span>
                              <span className="haw-scope-item-path">
                                {host.username}@{host.host_name}
                                {host.port === 22 ? '' : `:${host.port}`}
                              </span>
                              <span className="haw-scope-host-status" data-healthy="false">
                                <span className="haw-scope-host-dot" aria-hidden />
                                {unsupported ? 'Proxy route: add manually' : `${host.source} · not saved`}
                              </span>
                            </span>
                            <span className="haw-scope-discovered-action">
                              {importing ? 'Importing…' : unsupported ? 'Manual only' : 'Import'}
                            </span>
                          </button>
                        </div>
                      );
                    })}
                  </div>
                </>
              )}

              {sshConfigNote && !sshUnavailable && (
                <div className="haw-scope-config-state" role="status">
                  <span>{sshConfigNote}</span>
                </div>
              )}

              {discoveryActionError && (
                <div className="haw-scope-notice is-error" role="alert">
                  {discoveryActionError}
                </div>
              )}

              <div className="haw-scope-sep" />
              <button type="button" className="haw-scope-item haw-scope-add" onClick={openServerSettings}>
                <span className="haw-scope-add-icon">
                  <PhosphorIcon icon={PlusIcon} size={15} strokeWidth={2} color="currentColor" />
                </span>
                <span className="haw-scope-item-copy">
                  <span className="haw-scope-item-name">Add or manage SSH hosts</span>
                  <span className="haw-scope-item-path">Saved hosts and credentials live in Settings</span>
                </span>
              </button>
            </PopoverContent>
          </Popover>
        </div>

        <span className="haw-scope-divider" aria-hidden />

        {/* Project: a large, searchable picker rather than a tiny dropdown. */}
        <div className="haw-scope-control">
          <button
            type="button"
            className="haw-scope-trigger haw-scope-project"
            aria-haspopup="dialog"
            aria-label={`Project: ${projectLabel}. Choose where this session runs.`}
            disabled={busy}
            title={projectPath ?? 'Choose a project'}
            onClick={() => setProjectOpen(true)}
          >
            <PhosphorIcon icon={FolderIcon} size={19} strokeWidth={1.6} color="currentColor" />
            <span className="haw-scope-name">{projectLabel}</span>
            <PhosphorIcon
              icon={CaretDownIcon}
              size={13}
              strokeWidth={1.8}
              color="currentColor"
              style={{
                opacity: 0.5,
                transform: projectOpen ? 'rotate(180deg)' : 'none',
                transition: 'transform 0.16s ease',
              }}
            />
          </button>
          <ProjectPickerDialog
            open={projectOpen}
            projects={projects}
            currentPath={projectPath}
            onClose={() => setProjectOpen(false)}
            onSelect={onProjectChange}
            onNewProject={browseFolder}
          />
        </div>

        {(!narrow || projectPath) && <span className="haw-scope-divider" aria-hidden />}

        {/* Branch: current checkout or a new worktree, with the branch list
            folded away until asked for. On the narrow row a missing project
            would otherwise render a second "No project" chip, so it is
            dropped there; the desktop row keeps its full set. */}
        {(!narrow || projectPath) && (
        <div className="haw-scope-control">
          <Popover
            open={openMenu === 'branch'}
            onOpenChange={(open) => handleMenuOpenChange('branch', open)}
          >
            <PopoverTrigger asChild>
              <button
                type="button"
                className="haw-scope-trigger haw-scope-branch"
                data-active={worktreeActive}
                aria-haspopup="menu"
                aria-label={`Branch: ${branchLabel}${dirty ? `, ${dirty}` : ''}. ${
                  worktreeActive
                    ? baseBranch
                      ? 'Base branch for a new worktree; your checkout stays untouched.'
                      : 'A new worktree starts from HEAD.'
                    : 'This session runs in the current checkout.'
                }`}
                disabled={busy}
                title={
                  worktreeActive
                    ? worktreeDisabled
                      ? 'Git status is unavailable; creating a worktree will be checked when you send'
                      : 'A new worktree is created when you send'
                    : 'Runs directly in this checkout'
                }
              >
                <PhosphorIcon icon={GitBranchIcon} size={19} strokeWidth={1.7} color="currentColor" />
                <span className="haw-scope-branch-label">{branchLabel}</span>
                {dirty && <span className="haw-scope-dirty-dot" aria-hidden />}
                {worktreeActive && <span className="haw-scope-mode-tag">new worktree</span>}
                <PhosphorIcon
                  icon={CaretDownIcon}
                  size={13}
                  strokeWidth={1.8}
                  color="currentColor"
                  style={{
                    opacity: 0.5,
                    transform: openMenu === 'branch' ? 'rotate(180deg)' : 'none',
                    transition: 'transform 0.16s ease',
                  }}
                />
              </button>
            </PopoverTrigger>

            <PopoverContent
              ref={branchMenuRef}
              className={`haw-scope-popover haw-scope-popover--branch${narrow ? ' haw-scope-sheet' : ''}`}
              side="top"
              align={narrow ? 'center' : 'start'}
              sideOffset={narrow ? 0 : 8}
              collisionPadding={12}
              role="menu"
              aria-label="Where this session runs"
              onKeyDown={onMenuKeyDown}
              onOpenAutoFocus={(event) => {
                event.preventDefault();
                branchMenuRef.current
                  ?.querySelector<HTMLElement>('[role="menuitemradio"]')
                  ?.focus();
              }}
              style={popoverStyle('min(330px, calc(100vw - 24px))', narrow)}
            >
              {narrow && (
                <ScopeSheetChrome
                  title="Where this session runs"
                  onClose={() => handleMenuOpenChange('branch', false)}
                />
              )}
              {(gitRefreshing || dirty) && (
                <div className="haw-scope-menu-head">
                  {gitRefreshing && <span className="haw-scope-menu-count">refreshing</span>}
                  {dirty && <span className="haw-scope-dirty-label">{dirty}</span>}
                </div>
              )}

              <button
                type="button"
                role="menuitemradio"
                aria-checked={!worktreeActive}
                className="haw-scope-option"
                data-active={!worktreeActive}
                onClick={() => chooseMode(false)}
              >
                <span className="haw-scope-option-icon">
                  <PhosphorIcon icon={FolderIcon} size={15} strokeWidth={1.6} color="currentColor" />
                </span>
                <span className="haw-scope-item-copy">
                  <span className="haw-scope-item-name">This checkout</span>
                  <span className="haw-scope-item-path">
                    {current ? `Current branch · ${current.name}` : 'Runs directly in this project folder'}
                  </span>
                </span>
                {!worktreeActive && (
                  <PhosphorIcon icon={CheckCircleIcon} size={15} strokeWidth={1.8} color="currentColor" />
                )}
              </button>

              {!generalChat && (
              <button
                type="button"
                role="menuitemradio"
                aria-checked={worktreeActive}
                className="haw-scope-option"
                data-active={worktreeActive}
                disabled={worktreeDisabled}
                title={
                  worktreeDisabled
                    ? 'Git status is unavailable; the backend will check when you send'
                    : undefined
                }
                onClick={() => chooseMode(true)}
              >
                <span className="haw-scope-option-icon is-accent">
                  <PhosphorIcon icon={GitBranchIcon} size={15} strokeWidth={1.8} color="currentColor" />
                </span>
                <span className="haw-scope-item-copy">
                  <span className="haw-scope-item-name">Work in a new worktree</span>
                  <span className="haw-scope-item-path">An isolated checkout is created when you send</span>
                </span>
                {worktreeActive && (
                  <PhosphorIcon icon={CheckCircleIcon} size={15} strokeWidth={1.8} color="currentColor" />
                )}
              </button>
              )}

              <div className="haw-scope-sep" />

              {git.status === 'loading' || git.status === 'idle' ? (
                <div className="haw-scope-empty">
                  Reading branches…
                  <button type="button" className="haw-scope-inline-action" onClick={() => void refreshGit(true)}>
                    Refresh
                  </button>
                </div>
              ) : git.status === 'error' ? (
                <div className="haw-scope-empty">
                  <span className="haw-scope-menu-error">
                    <PhosphorIcon icon={WarningCircleIcon} size={15} strokeWidth={1.8} color="currentColor" />
                    Branch details are unavailable. {git.error}
                  </span>
                  <button type="button" className="haw-scope-inline-action" onClick={() => void refreshGit(true)}>
                    Retry
                  </button>
                </div>
              ) : (
                <>
                  <button
                    type="button"
                    className="haw-scope-branch-summary"
                    aria-expanded={branchExpandOpen}
                    onClick={() => setIsBranchExpanded(!branchExpandOpen)}
                  >
                    <span className="haw-scope-summary-label">
                      {worktreeActive ? 'Base branch' : 'Current branch'}
                    </span>
                    <span className="haw-scope-summary-value">
                      {worktreeActive ? baseLabel : current?.name ?? (detached ? 'Detached HEAD' : 'No commits yet')}
                    </span>
                    <PhosphorIcon
                      icon={CaretDownIcon}
                      size={13}
                      strokeWidth={1.8}
                      color="currentColor"
                      style={{
                        opacity: 0.6,
                        transform: branchExpandOpen ? 'rotate(180deg)' : 'none',
                        transition: 'transform 0.15s ease',
                      }}
                    />
                  </button>

                  {!worktreeActive && dirty && (
                    <div className="haw-scope-inline-note">
                      {dirty}. Switching here is blocked so work is not moved under you; a new worktree is safe.
                    </div>
                  )}
                  {!worktreeActive && detached && (
                    <div className="haw-scope-inline-note">
                      HEAD is detached. Choose a branch to attach this checkout.
                    </div>
                  )}

                  {branchExpandOpen && (
                    <div className="haw-scope-branch-list" role="group" aria-label={worktreeActive ? 'Base branch' : 'Checkout branch'}>
                      {worktreeActive && (
                        <button
                          type="button"
                          role="menuitemradio"
                          aria-checked={baseBranch === null}
                          className="haw-scope-item haw-scope-branch-option"
                          data-active={baseBranch === null}
                          onClick={() => chooseBase(null)}
                        >
                          <span className="haw-scope-branch-icon">
                            <PhosphorIcon icon={GitBranchIcon} size={15} strokeWidth={1.7} color="currentColor" />
                          </span>
                          <span className="haw-scope-item-copy">
                            <span className="haw-scope-item-name">
                              {current ? `HEAD (${current.name})` : detached ? 'Detached HEAD' : 'HEAD'}
                            </span>
                            <span className="haw-scope-item-path">Start from the checkout's current commit</span>
                          </span>
                          {baseBranch === null && (
                            <PhosphorIcon icon={CheckCircleIcon} size={15} strokeWidth={1.8} color="currentColor" />
                          )}
                        </button>
                      )}

                      {local.map((branch) => {
                        const block = checkoutBlock(branch, git, occupied);
                        const elsewhere = occupied.get(branch.name);
                        const active = worktreeActive ? baseBranch === branch.name : branch.isCurrent;
                        const disabled = !worktreeActive && block.code !== null && block.code !== 'current';
                        const detail = worktreeActive
                          ? elsewhere
                            ? `Also checked out in ${elsewhere}; base only`
                            : branch.lastCommitSummary || 'Use as the new worktree base'
                          : branch.isCurrent
                            ? 'Current checkout'
                            : elsewhere
                              ? `Checked out in ${elsewhere}`
                              : block.code === 'dirty'
                                ? 'Blocked: commit or stash first'
                                : branch.lastCommitSummary || 'Switch this checkout';
                        return (
                          <button
                            key={branch.fullName}
                            type="button"
                            role="menuitemradio"
                            aria-checked={active}
                            className="haw-scope-item haw-scope-branch-option"
                            data-active={active}
                            disabled={disabled || switchingBranch !== null}
                            title={!worktreeActive ? block.reason ?? undefined : undefined}
                            onClick={() => {
                              if (worktreeActive) chooseBase(branch.name);
                              else if (branch.isCurrent) setPendingSwitch(null);
                              else setPendingSwitch(branch.name);
                            }}
                          >
                            <span className="haw-scope-branch-icon">
                              <PhosphorIcon icon={GitBranchIcon} size={15} strokeWidth={1.7} color="currentColor" />
                            </span>
                            <span className="haw-scope-item-copy">
                              <span className="haw-scope-item-name">{branch.name}</span>
                              <span className="haw-scope-item-path">{detail}</span>
                            </span>
                            {switchingBranch === branch.name ? (
                              <span className="haw-scope-menu-count">Switching…</span>
                            ) : active ? (
                              <PhosphorIcon icon={CheckCircleIcon} size={15} strokeWidth={1.8} color="currentColor" />
                            ) : elsewhere && !worktreeActive ? (
                              <span className="haw-scope-occupied">in use</span>
                            ) : null}
                          </button>
                        );
                      })}

                      {local.length === 0 && (
                        <div className="haw-scope-empty">
                          {detached
                            ? 'No local branches yet.'
                            : 'This repository has no commits yet.'}
                        </div>
                      )}
                    </div>
                  )}

                  {!worktreeActive && pendingSwitch && (
                    <div className="haw-scope-confirm" role="group" aria-label="Confirm branch switch">
                      <span className="haw-scope-confirm-copy">
                        Switch this checkout to <strong>{pendingSwitch}</strong>? Files update immediately.
                      </span>
                      <span className="haw-scope-confirm-actions">
                        <button
                          type="button"
                          className="haw-mini-btn"
                          onClick={() => setPendingSwitch(null)}
                        >
                          Cancel
                        </button>
                        <button
                          type="button"
                          className="haw-mini-btn haw-primary"
                          disabled={switchingBranch !== null}
                          onClick={() => {
                            const target = local.find((entry) => entry.name === pendingSwitch);
                            if (target) void switchCheckout(target);
                          }}
                        >
                          {switchingBranch ? 'Switching…' : 'Switch checkout'}
                        </button>
                      </span>
                    </div>
                  )}

                  {others.length > 0 && (
                    <>
                      <button
                        type="button"
                        className="haw-scope-worktrees-toggle"
                        aria-expanded={worktreesExpanded}
                        onClick={() => setWorktreesExpanded((value) => !value)}
                      >
                        <span>Existing worktrees</span>
                        <span className="haw-scope-menu-count">{others.length}</span>
                        <PhosphorIcon
                          icon={CaretDownIcon}
                          size={13}
                          strokeWidth={1.8}
                          color="currentColor"
                          style={{
                            opacity: 0.6,
                            transform: worktreesExpanded ? 'rotate(180deg)' : 'none',
                            transition: 'transform 0.15s ease',
                          }}
                        />
                      </button>
                      {worktreesExpanded && (
                        <div className="haw-scope-worktrees">
                          {others.map((worktree) => (
                            <span
                              className="haw-scope-worktree-row"
                              key={worktree.path}
                              title={worktree.path}
                            >
                              <span>{worktree.branch ?? 'detached'}</span>
                              <span>{worktree.path}</span>
                            </span>
                          ))}
                        </div>
                      )}
                    </>
                  )}

                  {branchActionError && (
                    <div className="haw-scope-notice is-error" role="alert">
                      {branchActionError}
                    </div>
                  )}
                  <div className="haw-scope-hint">
                    {worktreeActive
                      ? 'Created from the chosen base when you send; your checkout stays untouched.'
                      : dirty
                        ? 'Commit or stash to switch here, or work in a new worktree to leave this checkout alone.'
                        : 'Switching changes the files in this checkout immediately.'}
                  </div>
                </>
              )}
            </PopoverContent>
          </Popover>
        </div>
        )}

      </div>

      {sshServerId && (
        <div className="haw-scope-remote-note" role="status">
          <PhosphorIcon icon={TerminalWindowIcon} size={15} strokeWidth={1.7} color="currentColor" />
          <span className="haw-scope-remote-copy">
            <strong>Tools run on {selectedServer?.name ?? 'SSH host'}</strong> · agent stays on
            this computer
          </span>
          <span className="haw-scope-remote-actions">
            <button type="button" className="haw-mini-btn" onClick={openServerSettings}>
              Manage hosts
            </button>
            <button type="button" className="haw-mini-btn" onClick={() => onSshServerChange(null)}>
              Run locally
            </button>
          </span>
        </div>
      )}
    </>
  );
}

