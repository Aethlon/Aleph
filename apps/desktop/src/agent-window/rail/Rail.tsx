import { lazy, Suspense, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { BotAvatar } from '../../components/BotAvatar';
import {
  CaretUpDownIcon,
  TrayIcon,
  ChatCircleDotsIcon as CommentAdd01Icon,
  ChatCircleIcon,
  CloudIcon,
  DotsThreeIcon,
  GearIcon,
  GitBranchIcon,
  HouseIcon,
  KeyboardIcon,
  MagnifyingGlassIcon as Search01Icon,
  PaintBrushIcon,
  PencilSimpleLineIcon,
  PlugsConnectedIcon,
  PlusIcon as PlusSignIcon,
  SignOutIcon,
  SquareSplitHorizontalIcon,
  TrashIcon,
  UsersThreeIcon,
  XIcon as CloseIcon,
} from '@phosphor-icons/react';
import { ContextMenu, type ContextMenuItem } from '../../packages/ui/primitives/ContextMenu';
import { EASE, Loader } from '../../packages/motion';
import { useAgentWindowStore } from '../agentStore';
import type { ConversationItem, ProjectConversationGroup } from '../conversations/useConversations';
import { refreshConversations } from '../conversations/useConversations';
import { harnessThreadDelete } from '../../lib/api/harness';
import {
  crewNotificationSummary,
  type CrewNotificationSummary,
} from '../../lib/api/crewNotifications';
import { cloudUnreadCount, readCloudSeen } from '../cloud/cloudUnread';
import { inboxUnreadCount } from '../inbox/inboxUnread';
import { botList, type BotProfile } from '../../lib/api/bots';
import { roomList, type CrewRoom } from '../../lib/api/crewRooms';
import { roomStatusTone } from '../../packages/aleph-crew-room/roomModel';
import { invoke, listen } from '../../lib/transport';
import { Modal } from '../../packages/ui/primitives/Modal';
import ProgressDots from '../../components/agentic/ProgressDots';
import { getActiveSurface } from '../../lib/surface';
import { requestSignOut } from '../../auth/authEvents';
import { useAlephUser } from '../../auth/authUser';
import { requestSettingsTab, type SettingsTabId } from '../../packages/settings/settingsNav';
import { extractAttachmentDisplay } from '../canvas/attachmentDisplay';
import { closeRailPage, useNarrowRail } from '../layout';
import { useAgentPrefs } from '../prefs';
import { useHaruStore } from '../../store/haruStore';
import { useStore } from '../../store';
import NewCaptainModal from './NewCaptainModal';
import SessionSearchPanel, { type SearchEntry } from './SessionSearchPanel';
import './rail.css';

/**
 * Rail - the agent window's left sidebar. Search and New session sit on top,
 * then the workspace views, the Crew roster and one History list that mixes
 * project sessions, chat threads and rooms in reverse chronological order.
 * The desktop rail is always shown; on narrow layouts it becomes a full-screen
 * page toggled from Chrome.
 */

const VISIBLE_SESSIONS = 40;
const ROOMS_REFRESH_MS = 15_000;
const ROOMS_CHANGED_EVENT = 'haru:rooms-changed';
const BOTS_CHANGED_EVENT = 'haru:bots-changed';
const CREW_SEEN_KEY = 'haru:crew-seen-v1';

const BotsPanel = lazy(() => import('../../components/agents/AgentPanel').then(({ BotsPanel }) => ({ default: BotsPanel })));

function readCrewSeen(): Record<string, number> {
  try {
    const raw = localStorage.getItem(CREW_SEEN_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    const out: Record<string, number> = {};
    for (const [key, value] of Object.entries(parsed as Record<string, unknown>)) {
      if (typeof value === 'number' && Number.isFinite(value)) out[key] = value;
    }
    return out;
  } catch {
    return {};
  }
}

function saveCrewSeen(seen: Record<string, number>) {
  try {
    localStorage.setItem(CREW_SEEN_KEY, JSON.stringify(seen));
  } catch {
    /* preference storage can be unavailable; badges still clear in-memory */
  }
}

export interface RailProps {
  groups: ProjectConversationGroup[];
  flat: ConversationItem[];
  loading: boolean;
  /**
   * Whether the session list (search + sessions) renders. The workspace passes
   * this explicitly on narrow layouts: there the rail page only lists sessions
   * on the dashboard/home screen, so an open conversation shows just the
   * workspace nav and Crew. Omitted (direct renders, desktop) the rail decides
   * from its own narrow state and the current view — desktop always shows it.
   */
  showSessionList?: boolean;
}

/** One row of the History list: a project session or a message thread. */
type HistoryEntry = {
  kind: 'session';
  key: string;
  at: number;
  pinned: boolean;
  item: ConversationItem;
};

function sameSet(a: Set<string>, b: Set<string>): boolean {
  if (a.size !== b.size) return false;
  for (const value of a) if (!b.has(value)) return false;
  return true;
}

function normalizePath(path: string): string {
  return path.replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
}

function railInitial(name: string): string {
  return (Array.from(name.trim())[0] ?? '?').toUpperCase();
}

/**
 * Project favicons are read once per directory and shared by every row that
 * mentions it. A miss is cached too: the rail re-renders often and must not
 * re-ask the backend for a project that has no icon.
 */
const projectIconCache = new Map<string, string | null>();
const projectIconPending = new Map<string, Promise<string | null>>();

function loadProjectIcon(dir: string): Promise<string | null> {
  if (projectIconCache.has(dir)) return Promise.resolve(projectIconCache.get(dir) ?? null);
  const pending = projectIconPending.get(dir);
  if (pending) return pending;
  const request = invoke<string | null>('project_icon', { dir })
    .then((icon) => {
      projectIconCache.set(dir, icon ?? null);
      return icon ?? null;
    })
    .catch(() => {
      projectIconCache.set(dir, null);
      return null;
    })
    .finally(() => {
      projectIconPending.delete(dir);
    });
  projectIconPending.set(dir, request);
  return request;
}

function useProjectIcon(dir: string): string | null {
  const [icon, setIcon] = useState<string | null>(() => projectIconCache.get(dir) ?? null);
  useEffect(() => {
    let alive = true;
    setIcon(projectIconCache.get(dir) ?? null);
    void loadProjectIcon(dir).then((value) => {
      if (alive) setIcon(value);
    });
    return () => {
      alive = false;
    };
  }, [dir]);
  return icon;
}

/** The project's favicon when it has one, else its folder initial. */
function ProjectGlyph({ dir, name, tone }: { dir: string; name: string; tone: number }) {
  const icon = useProjectIcon(dir);
  return (
    <span
      className={`haw-rail-project-icon${icon ? ' haw-rail-project-icon--image' : ''}`}
      data-tone={tone}
    >
      {icon ? <img src={icon} alt="" draggable={false} /> : railInitial(name)}
    </span>
  );
}

function basename(path: string | null | undefined): string {
  const parts = (path ?? '').split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? '';
}

/** Compact history timestamp: clock for today, day label otherwise. */
function formatHistoryTime(ts: number): string {
  if (!Number.isFinite(ts) || ts <= 0) return '';
  const date = new Date(ts);
  if (Number.isNaN(date.getTime())) return '';
  const now = new Date();
  const sameDay =
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate();
  if (sameDay) {
    return new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit' }).format(date);
  }
  return new Intl.DateTimeFormat(undefined, {
    ...(date.getFullYear() === now.getFullYear() ? {} : { year: 'numeric' as const }),
    month: 'short',
    day: 'numeric',
  }).format(date);
}

function readLocalProfile(): { name: string; email: string } {
  try {
    const raw = localStorage.getItem('haru:profile');
    if (!raw) return { name: '', email: '' };
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      return { name: '', email: '' };
    }
    const record = parsed as Record<string, unknown>;
    const name = [record.name, record.displayName, record.display_name].find(
      (value): value is string => typeof value === 'string' && value.trim().length > 0,
    );
    const email = typeof record.email === 'string' ? record.email.trim() : '';
    return { name: name?.trim() ?? '', email };
  } catch {
    return { name: '', email: '' };
  }
}

function profileInitials(name: string): string {
  const words = name.trim().split(/\s+/).filter(Boolean);
  if (words.length === 0) return 'AU';
  if (words.length === 1) return words[0].slice(0, 2).toUpperCase();
  return `${words[0][0]}${words[words.length - 1][0]}`.toUpperCase();
}

function NavItem({
  ref,
  icon,
  label,
  active,
  badge,
  hint,
  className,
  onSelect,
}: {
  ref?: React.Ref<HTMLButtonElement>;
  icon: React.ReactNode;
  label: string;
  active: boolean;
  badge?: number;
  hint?: string;
  className?: string;
  onSelect: () => void;
}) {
  const accessibleLabel = `${label}${hint ? ` (${hint})` : ''}${
    typeof badge === 'number' && badge > 0 ? `, ${badge} new` : ''
  }`;
  return (
    <button
      ref={ref}
      type="button"
      className={`haw-rail-navitem${active ? ' haw-active' : ''}${className ? ` ${className}` : ''}`}
      onClick={onSelect}
      aria-label={accessibleLabel}
      aria-current={active ? 'page' : undefined}
      title={label}
    >
      <span className="haw-rail-navicon" aria-hidden="true">
        {icon}
      </span>
      <span className="haw-rail-navlabel">{label}</span>
      {typeof badge === 'number' && badge > 0 ? (
        <span className="haw-rail-badge">{badge}</span>
      ) : hint ? (
        <span className="haw-rail-navhint" aria-hidden="true">
          {hint}
        </span>
      ) : null}
    </button>
  );
}

function ConversationRow({
  item,
  variant,
  selected,
  unread,
  projectName,
  projectDir,
  timeLabel,
  tone,
  menuOpen,
  inSplit,
  onSelect,
  onClose,
  onContextMenu,
  onKeyboardMenu,
}: {
  item: ConversationItem;
  variant: 'project' | 'chat';
  selected: boolean;
  unread: boolean;
  projectName: string;
  /** Project folder the row belongs to; used for the favicon glyph. */
  projectDir: string;
  timeLabel?: string;
  tone: number;
  menuOpen: boolean;
  /** This thread is the right pane of the split view. */
  inSplit: boolean;
  onSelect: () => void;
  onClose: () => void;
  onContextMenu: (event: React.MouseEvent<HTMLElement>) => void;
  onKeyboardMenu: (element: HTMLElement) => void;
}) {
  const cleanTitle = extractAttachmentDisplay(item.title).text;
  const title = cleanTitle || (item.title.trim() ? 'Image prompt' : 'Untitled conversation');
  const state = item.pending ? 'pending' : item.running ? 'running' : unread ? 'unread' : 'idle';
  const stateLabel = item.status === 'starting' ? ', starting'
    : item.pending ? ', queued' : item.running ? ', running' : unread ? ', unread' : '';
  const queueLabel = item.queuedCount ? `, ${item.queuedCount} queued` : '';
  return (
    <div
      className={`haw-rail-conv${variant === 'chat' ? ' haw-rail-conv--chat' : ' haw-rail-conv--project'}${
        selected ? ' haw-selected' : ''
      }`}
      data-state={state}
      onContextMenu={onContextMenu}
    >
      <button
        type="button"
        className="haw-rail-conv-main"
        aria-current={selected ? 'true' : undefined}
        aria-label={`${title}${stateLabel}${queueLabel}${item.worktree ? ', isolated worktree' : ''}`}
        aria-haspopup="menu"
        aria-expanded={menuOpen || undefined}
        onClick={onSelect}
        onKeyDown={(event) => {
          const opensMenu =
            (event.shiftKey && event.key === 'F10') || event.key === 'ContextMenu';
          if (!opensMenu) return;
          event.preventDefault();
          event.stopPropagation();
          onKeyboardMenu(event.currentTarget);
        }}
      >
        <span className="haw-rail-conv-lead" aria-hidden="true">
          {variant === 'chat' ? (
            <span className="haw-rail-chat-bubble">
              <PhosphorIcon icon={ChatCircleIcon} size={14} strokeWidth={1.7} color="currentColor" />
            </span>
          ) : (
            <ProjectGlyph dir={projectDir} name={projectName} tone={tone} />
          )}
        </span>
        <span className="haw-rail-conv-copy">
          <span className="haw-rail-conv-title">{title}</span>
        </span>
        <span className="haw-rail-conv-tail">
          {timeLabel && !item.running && !item.pending && (
            <span className="haw-rail-conv-time">{timeLabel}</span>
          )}
          {item.pending ? (
            <span className="haw-run-dot haw-run-pending" />
          ) : item.running ? (
            <Loader variant="lattice" size="xs" status="working" />
          ) : unread ? (
            <span className="haw-run-dot haw-run-unread" />
          ) : null}
          {inSplit && (
            <span className="haw-rail-split" aria-hidden="true" data-tip="In split view">
              <PhosphorIcon icon={SquareSplitHorizontalIcon} size={12} strokeWidth={1.5} color="currentColor" />
            </span>
          )}
          {item.worktree && (
            <span className="haw-rail-worktree" aria-hidden="true" data-tip="Isolated worktree">
              <PhosphorIcon icon={GitBranchIcon} size={12} strokeWidth={1.5} color="currentColor" />
            </span>
          )}
          {item.queuedCount ? <span className="haw-rail-queued">+{item.queuedCount}</span> : null}
        </span>
      </button>
      {/* Sibling, not a button inside a button: nested interactive controls
          break keyboard navigation and screen-reader semantics. Closing hides
          the row; it never deletes or stops the run. */}
      <button
        type="button"
        className="haw-rail-conv-close"
        aria-label={`Close ${title}`}
        title={item.running || item.pending ? 'Close session (run continues)' : 'Close session'}
        data-tip={item.running || item.pending ? 'Close session (run continues)' : 'Close session'}
        onClick={(event) => {
          event.stopPropagation();
          onClose();
        }}
      >
        <PhosphorIcon icon={CloseIcon} size={13} strokeWidth={1.7} color="currentColor" />
      </button>
    </div>
  );
}

/** Resolve the bot ids behind a legacy `direct:<a>:<b>` room name. */
/**
 * Footer drop-up: account details (name, email, verified user id) and the quick
 * options, styled for the current HARU shell. Opens upward from the footer and
 * closes on Escape, outside click or item selection.
 */
function AccountDropUp({
  name,
  email,
  userId,
  workspace,
  items,
}: {
  name: string;
  email: string;
  userId: string;
  workspace: string;
  items: ContextMenuItem[];
}) {
  const menuRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const first = menuRef.current?.querySelector<HTMLElement>('[role="menuitem"]:not([disabled])');
    first?.focus({ preventScroll: true });
  }, []);
  const moveFocus = (direction: 1 | -1) => {
    const nodes = Array.from(
      menuRef.current?.querySelectorAll<HTMLElement>('[role="menuitem"]:not([disabled])') ?? [],
    );
    if (nodes.length === 0) return;
    const index = nodes.indexOf(document.activeElement as HTMLElement);
    const next = direction === 1 ? (index + 1) % nodes.length : (index - 1 + nodes.length) % nodes.length;
    nodes[next]?.focus();
  };
  return (
    <div
      ref={menuRef}
      className="haw-rail-account"
      role="menu"
      aria-label="Account menu"
      onKeyDown={(event) => {
        if (event.key === 'ArrowDown') {
          event.preventDefault();
          moveFocus(1);
        } else if (event.key === 'ArrowUp') {
          event.preventDefault();
          moveFocus(-1);
        }
      }}
    >
      <div className="haw-rail-account-head">
        <span className="haw-rail-profile-avatar" aria-hidden="true">
          {profileInitials(name)}
        </span>
        <span className="haw-rail-account-identity">
          <span className="haw-rail-account-name">{name}</span>
          {email ? <span className="haw-rail-account-email">{email}</span> : null}
          {userId ? (
            <span className="haw-rail-account-id" title={userId}>
              ID {userId}
            </span>
          ) : (
            <span className="haw-rail-account-id">{workspace || 'Local workspace'}</span>
          )}
        </span>
      </div>
      <div className="haw-rail-account-items">
        {items.map((item) => (
          <div key={item.id}>
            {item.separatorBefore ? <div className="haw-rail-account-sep" aria-hidden="true" /> : null}
            <button
              type="button"
              role="menuitem"
              disabled={item.disabled}
              className={`haw-rail-account-item${item.danger ? ' is-danger' : ''}`}
              onClick={() => item.onSelect()}
            >
              {item.icon ? (
                <span className="haw-rail-account-icon" aria-hidden="true">
                  {item.icon}
                </span>
              ) : null}
              <span className="haw-rail-account-label">{item.label}</span>
            </button>
          </div>
        ))}
      </div>
    </div>
  );
}

/** Quiet meta line: the pinned provider/model, or the session default. */
function botMeta(bot: BotProfile): string {
  const parts = [bot.provider, bot.model].filter(
    (part): part is string => typeof part === 'string' && part.trim().length > 0,
  );
  return parts.length > 0 ? parts.join(' · ') : 'session default';
}

type CrewNotification =
  | {
      kind: 'bot';
      key: string;
      at: number;
      bot: BotProfile;
      preview: string;
      unread: number;
      running: boolean;
    }
  | {
      kind: 'room';
      key: string;
      at: number;
      room: CrewRoom;
      preview: string;
      unread: number;
    };

function CrewNotificationAvatar({
  notification,
  selected,
  onSelect,
}: {
  notification: CrewNotification;
  selected: boolean;
  onSelect: () => void;
}) {
  if (notification.kind === 'bot') {
    const { bot, running, unread, preview, at } = notification;
    const meta = botMeta(bot);
    const label = `${bot.name}, ${meta}${running ? ', running' : ''}${unread > 0 ? `, ${unread} unread` : ''}${bot.enabled ? '' : ', off'}`;
    return (
      <button
        type="button"
        className={`haw-crew-avatar-btn${selected ? ' is-selected' : ''}`}
        aria-label={label}
        title={`${bot.name}${preview ? ` — ${preview}` : ''}${at ? ` · ${formatHistoryTime(at)}` : ''}`}
        data-running={running || undefined}
        data-disabled={!bot.enabled || undefined}
        aria-current={selected ? 'true' : undefined}
        onClick={onSelect}
      >
        <BotAvatar id={bot.id} avatar={bot.avatar} running={running} size={44} />
        {unread > 0 && (
          <span className="haw-crew-badge" aria-hidden="true">
            {unread > 9 ? '9+' : unread}
          </span>
        )}
      </button>
    );
  }
  const { room, unread, preview, at } = notification;
  const tone = roomStatusTone(room.status);
  return (
    <button
      type="button"
      className="haw-crew-avatar-btn haw-crew-avatar-btn--room"
      aria-label={`${room.name || 'Room'}${unread > 0 ? `, ${unread} unread` : ''}`}
      title={`${room.name || 'Room'} — ${preview}${at ? ` · ${formatHistoryTime(at)}` : ''}`}
      onClick={onSelect}
    >
      <span className="haw-crew-room-icon" data-tone={tone} aria-hidden="true">
        <PhosphorIcon icon={UsersThreeIcon} size={20} strokeWidth={1.7} color="currentColor" />
      </span>
      {unread > 0 && (
        <span className="haw-crew-badge" aria-hidden="true">
          {unread > 9 ? '9+' : unread}
        </span>
      )}
    </button>
  );
}

function SkeletonRows() {
  return (
    <div className="haw-rail-skeletons">
      {[0, 1, 2, 3].map((i) => (
        <div key={i} className="haw-skeleton-row" style={{ animationDelay: `${i * 0.08}s` }} />
      ))}
    </div>
  );
}

export default function Rail({ groups, flat, loading, showSessionList }: RailProps) {
  const narrow = useNarrowRail();
  const setView = useAgentWindowStore((s) => s.setView);
  const setSettingsOpen = useAgentWindowStore((s) => s.setSettingsOpen);
  const openConversation = useAgentWindowStore((s) => s.openConversation);
  const focusComposer = useAgentWindowStore((s) => s.focusComposer);
  const setComposeOpen = useAgentWindowStore((s) => s.setComposeOpen);
  const view = useAgentWindowStore((s) => s.view);
  const openConversationId = useAgentWindowStore((s) => s.openConversationId);
  const openRoomId = useAgentWindowStore((s) => s.openRoomId);
  const setOpenRoomId = useAgentWindowStore((s) => s.setOpenRoomId);
  const crewBotId = useAgentWindowStore((s) => s.crewBotId);
  const setCrewBotId = useAgentWindowStore((s) => s.setCrewBotId);
  const split = useAgentWindowStore((s) => s.split);
  const openThreadInSplit = useAgentWindowStore((s) => s.openThreadInSplit);
  const closeSplit = useAgentWindowStore((s) => s.closeSplit);
  const closeConversation = useAgentWindowStore((s) => s.closeConversation);
  const closeThread = useAgentWindowStore((s) => s.closeThread);
  const closedThreadIds = useAgentWindowStore((s) => s.closedThreadIds);
  const showSyncNote = useAgentWindowStore((s) => s.showSyncNote);
  const projects = useHaruStore((s) => s.projects);
  const selectedProjectName = useHaruStore((s) => s.selectedProject?.name ?? null);
  const currentProjectName = useHaruStore((s) => s.currentProject?.name ?? null);
  const lastProjectPath = useAgentPrefs((s) => s.lastProjectPath);
  const storeProfile = useStore((s) => s.profile);

  const [showAll, setShowAll] = useState(false);
  const [contextMenu, setContextMenu] = useState<{
    item: ConversationItem;
    x: number;
    y: number;
  } | null>(null);
  const [accountMenuOpen, setAccountMenuOpen] = useState(false);
  const profileBtnRef = useRef<HTMLButtonElement>(null);
  const footerRef = useRef<HTMLDivElement>(null);
  const [deleteTarget, setDeleteTarget] = useState<ConversationItem | null>(null);
  const [deleting, setDeleting] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const [search] = useState('');
  const [searchOpen, setSearchOpen] = useState(false);
  const [bots, setBots] = useState<BotProfile[]>([]);
  const [crewPreviews, setCrewPreviews] = useState<Record<string, CrewNotificationSummary>>({});
  const [crewSeen, setCrewSeen] = useState<Record<string, number>>(readCrewSeen);
  const [botsExpanded, setBotsExpanded] = useState(true);
  const [captainOpen, setCaptainOpen] = useState(false);
  const [botDialog, setBotDialog] = useState<{ create?: boolean; runId?: string } | null>(null);
  useEffect(() => {
    const onOpenCrew = () => setBotDialog({});
    const onNewBot = () => setCaptainOpen(true);
    window.addEventListener('haru:open-crew', onOpenCrew);
    window.addEventListener('haru:new-bot', onNewBot);
    return () => {
      window.removeEventListener('haru:open-crew', onOpenCrew);
      window.removeEventListener('haru:new-bot', onNewBot);
    };
  }, []);
  const [botNotice, setBotNotice] = useState<string | null>(null);
  const [rooms, setRooms] = useState<CrewRoom[]>([]);
  const closeBots = useCallback(() => {
    setBotDialog(null);
    setBotNotice(null);
  }, []);
  const [unreadIds, setUnreadIds] = useState<Set<string>>(() => new Set());
  const [cloudUnread, setCloudUnread] = useState(0);
  const [inboxUnread, setInboxUnread] = useState(0);
  const activeProjectDir = useHaruStore(
    (s) => s.currentProject?.path ?? s.selectedProject?.path ?? null,
  );
  const dialogRef = useRef<HTMLDivElement>(null);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  const searchTrigger = useRef<HTMLButtonElement>(null);
  const restoreFocusRef = useRef<HTMLElement | null>(null);
  const deletingRef = useRef(deleting);
  deletingRef.current = deleting;
  const unreadRef = useRef<Set<string>>(new Set());
  const knownIds = useRef<Set<string>>(new Set());
  const prevRunning = useRef<Map<string, boolean>>(new Map());
  const initialized = useRef(false);

  const authUser = useAlephUser();
  const localProfile = useMemo(() => readLocalProfile(), []);
  const authEmail = authUser?.email?.trim() ?? '';
  const profileName =
    localProfile.name ||
    storeProfile.displayName?.trim() ||
    (authEmail ? authEmail.split('@')[0] : '') ||
    'Aleph User';
  const activeWorkspaceName =
    selectedProjectName || currentProjectName || basename(lastProjectPath) || '';
  const profileEmail = localProfile.email || storeProfile.email?.trim() || authEmail;
  const profileSubtitle = profileEmail || activeWorkspaceName || 'Local workspace';
  const userId = authUser?.userId ?? '';
  const userIdShort = userId
    ? userId.length > 14
      ? `${userId.slice(0, 8)}…${userId.slice(-4)}`
      : userId
    : '';

  // A bot's thread has a live run when any flat session row for it is running —
  // the cheap in-memory answer, no extra backend call.
  const runningThreadIds = useMemo(
    () => new Set(flat.filter((f) => f.running).map((f) => f.threadId)),
    [flat],
  );
  const projectMeta = useMemo(() => {
    const map = new Map<string, { name: string; tone: number }>();
    groups.forEach((group, index) => {
      map.set(group.dir, {
        name: group.project?.name || group.label,
        tone: (index % 8) + 1,
      });
    });
    return map;
  }, [groups]);
  const registeredProjectPaths = useMemo(() => {
    const set = new Set<string>();
    for (const project of projects) set.add(normalizePath(project.path));
    for (const group of groups) {
      if (group.project) set.add(normalizePath(group.dir));
    }
    return set;
  }, [groups, projects]);
  const closedSet = useMemo(() => new Set(closedThreadIds), [closedThreadIds]);
  const needle = search.trim().toLowerCase();

  const isProjectSession = useCallback(
    (item: ConversationItem): boolean => {
      const mode = (item.mode ?? '').trim().toLowerCase();
      if (mode === 'general' || mode === 'chat') return false;
      if (mode.length > 0) return true;
      return registeredProjectPaths.has(normalizePath(item.dir));
    },
    [registeredProjectPaths],
  );

  const sessions = useMemo(() => {
    return [...flat]
      .sort((a, b) => b.startedAtMs - a.startedAtMs)
      .filter((item, index, all) => all.findIndex((other) => other.threadId === item.threadId) === index)
      .filter((item) => !closedSet.has(item.threadId))
      .filter((item) => {
        if (!needle) return true;
        const projectName = projectMeta.get(item.dir)?.name ?? '';
        return (
          item.title.toLowerCase().includes(needle) ||
          item.dir.toLowerCase().includes(needle) ||
          projectName.toLowerCase().includes(needle)
        );
      });
  }, [closedSet, flat, needle, projectMeta]);
  const closedVisibleCount = useMemo(
    () => flat.filter((item) => closedSet.has(item.threadId)).length,
    [closedSet, flat],
  );
  const workingBots = bots.filter((bot) => bot.thread_id && runningThreadIds.has(bot.thread_id)).length;
  const botsById = useMemo(() => new Map(bots.map((bot) => [bot.id, bot])), [bots]);
  const orderedSessions = useMemo(() => narrow ? sessions : [
    ...sessions.filter((item) => item.running || item.pending),
    ...sessions.filter((item) => !item.running && !item.pending),
  ], [narrow, sessions]);
  const visibleSessions = showAll || needle ? orderedSessions : orderedSessions.slice(0, VISIBLE_SESSIONS);
  const visibleBots = useMemo(() => {
    if (!needle) return bots;
    return bots.filter((bot) =>
      [bot.name, bot.provider ?? '', bot.model ?? '', bot.persona ?? ''].some((value) =>
        value.toLowerCase().includes(needle),
      ),
    );
  }, [bots, needle]);
  const filteredRooms = useMemo(() => {
    return rooms.map((room) => {
      if (!room.name?.startsWith('direct:')) return room;
      const names = room.name.split(':').slice(1)
        .filter((id) => id !== 'user')
        .map((id) => bots.find((bot) => bot.id === id)?.name)
        .filter(Boolean);
      return { ...room, is_direct: true, name: names.join(' & ') || 'Direct message' };
    })
      .filter((room) => {
        if (!needle) return true;
        return [room.name, room.objective, room.status, room.kind, room.workspace_dir ?? ''].some(
          (value) => (value ?? '').toLowerCase().includes(needle),
        );
      })
      .sort((a, b) => (b.updated_at_ms ?? 0) - (a.updated_at_ms ?? 0));
  }, [bots, needle, rooms]);

  const crewNotifications = useMemo<CrewNotification[]>(() => {
    const list: CrewNotification[] = [];
    for (const bot of visibleBots) {
      const summary = crewPreviews[bot.id];
      const running = Boolean(bot.thread_id && runningThreadIds.has(bot.thread_id));
      const at = Math.max(summary?.ts ?? 0, bot.last_run_at_ms ?? 0);
      if (!summary && !running && !bot.last_run_at_ms) continue;
      const seenAt = crewSeen[`bot:${bot.id}`] ?? 0;
      const unread = summary?.unread ?? (at > seenAt ? 1 : 0);
      // Seen, finished agents drop out of the Crew strip; a new unread update
      // or an active run brings them back.
      if (!running && unread <= 0) continue;
      list.push({
        kind: 'bot',
        key: `bot:${bot.id}`,
        at,
        bot,
        preview: summary?.text ?? (running ? 'Working on a message…' : bot.persona || ''),
        unread,
        running,
      });
    }
    for (const room of filteredRooms) {
      const update = room.latest_update?.trim();
      if (!update) continue;
      const at = room.updated_at_ms ?? 0;
      const seenAt = crewSeen[`room:${room.id}`] ?? 0;
      const unread = at > seenAt ? 1 : 0;
      if (unread <= 0) continue;
      list.push({
        kind: 'room',
        key: `room:${room.id}`,
        at,
        room,
        preview: update,
        unread,
      });
    }
    return list.sort((a, b) => b.at - a.at);
  }, [crewPreviews, crewSeen, filteredRooms, runningThreadIds, visibleBots]);
  const crewUnread = useMemo(
    () => crewNotifications.reduce((sum, item) => sum + (item.unread ?? 0), 0),
    [crewNotifications],
  );
  // History lists only project sessions and message threads; Crew rooms live in
  // the Crew screen. Live sessions stay pinned above the rest on desktop.
  const historyEntries = useMemo<HistoryEntry[]>(() => {
    const entries: HistoryEntry[] = visibleSessions.map((item) => ({
      kind: 'session' as const,
      key: `session:${item.threadId}`,
      at: item.updatedAtMs ?? item.startedAtMs,
      pinned: Boolean(item.running || item.pending),
      item,
    }));
    entries.sort((a, b) => b.at - a.at);
    if (narrow) return entries;
    return [...entries.filter((entry) => entry.pinned), ...entries.filter((entry) => !entry.pinned)];
  }, [narrow, visibleSessions]);
  // Narrow interpretation: the session list belongs to the dashboard/home
  // screens. With a conversation (or any other view) open, the phone-width
  // rail page shows the workspace nav, Crew and floating actions only.
  const showSessions = searchOpen || (showSessionList ?? (!narrow || view === 'home' || view === 'dashboard'));
  // The rail reflects the focused split pane: the right pane's thread wins
  // while it has focus, otherwise the canonical left thread is selected.
  const focusedConversationId =
    split.active && split.focusedPane === 'secondary' && split.secondaryConversationId
      ? split.secondaryConversationId
      : openConversationId;

  useEffect(() => {
    const currentIds = new Set(flat.map((item) => item.threadId));
    if (!initialized.current) {
      if (flat.length === 0) return;
      initialized.current = true;
      knownIds.current = currentIds;
      prevRunning.current = new Map(flat.map((item) => [item.threadId, item.running]));
      return;
    }

    const nextUnread = new Set<string>();
    for (const id of unreadRef.current) {
      if (currentIds.has(id) && id !== openConversationId) nextUnread.add(id);
    }
    for (const item of flat) {
      if (item.threadId === openConversationId) continue;
      const isNew = !knownIds.current.has(item.threadId);
      const finished = (prevRunning.current.get(item.threadId) ?? false) && !item.running && !item.pending;
      if (isNew || finished) nextUnread.add(item.threadId);
    }

    if (!sameSet(nextUnread, unreadRef.current)) {
      unreadRef.current = nextUnread;
      setUnreadIds(nextUnread);
    }
    knownIds.current = currentIds;
    prevRunning.current = new Map(flat.map((item) => [item.threadId, item.running]));
  }, [flat, openConversationId]);

  // Bots load silently: bot_list is unavailable outside Tauri (tests, web),
  // and the rail must never break or toast over it. A failed refresh keeps
  // the last good list; management remains available for retry.
  const loadBots = useCallback(async () => {
    try {
      const list = await botList();
      setBots(Array.isArray(list) ? list : []);
    } catch {
      /* silent by design */
    }
  }, []);

  // Latest assistant message and unread count per crew thread powers the
  // compact Crew notification avatars.
  useEffect(() => {
    let alive = true;
    const targets = bots.filter((bot) => bot.thread_id && bot.dir).slice(0, 12);
    if (targets.length === 0) {
      setCrewPreviews({});
      return;
    }
    void Promise.all(
      targets.map(async (bot) => {
        const last = await crewNotificationSummary(
          bot.dir,
          bot.thread_id ?? '',
          crewSeen[`bot:${bot.id}`] ?? 0,
        );
        return last ? ([bot.id, last] as const) : null;
      }),
    ).then((rows) => {
      if (!alive) return;
      const next: Record<string, CrewNotificationSummary> = {};
      for (const row of rows) {
        if (row) next[row[0]] = row[1];
      }
      setCrewPreviews(next);
    });
    return () => {
      alive = false;
    };
  }, [bots, crewSeen, flat]);

  // Cloud badge: tasks updated since the Cloud view was last opened.
  useEffect(() => {
    let alive = true;
    const refresh = () => {
      void cloudUnreadCount(readCloudSeen()).then((count) => {
        if (alive) setCloudUnread(count);
      });
    };
    refresh();
    const timer = window.setInterval(refresh, 20_000);
    const onFocus = () => refresh();
    window.addEventListener('haru:cloud-seen', onFocus);
    window.addEventListener('haru:cloud-activity', onFocus);
    window.addEventListener('focus', onFocus);
    document.addEventListener('visibilitychange', onFocus);
    return () => {
      alive = false;
      window.clearInterval(timer);
      window.removeEventListener('haru:cloud-seen', onFocus);
      window.removeEventListener('haru:cloud-activity', onFocus);
      window.removeEventListener('focus', onFocus);
      document.removeEventListener('visibilitychange', onFocus);
    };
  }, []);

  // Inbox badge: mirrors the Inbox view's unread card count.
  useEffect(() => {
    let alive = true;
    const refresh = () => {
      void inboxUnreadCount(flat, activeProjectDir).then((count) => {
        if (alive) setInboxUnread(count);
      });
    };
    refresh();
    const timer = window.setInterval(refresh, 25_000);
    const onFocus = () => refresh();
    window.addEventListener('haru:inbox-seen', onFocus);
    window.addEventListener('focus', onFocus);
    document.addEventListener('visibilitychange', onFocus);
    return () => {
      alive = false;
      window.clearInterval(timer);
      window.removeEventListener('haru:inbox-seen', onFocus);
      window.removeEventListener('focus', onFocus);
      document.removeEventListener('visibilitychange', onFocus);
    };
  }, [flat, activeProjectDir]);

  useEffect(() => {
    void loadBots();
    const onFocus = () => {
      void loadBots();
    };
    const onVisibility = () => {
      if (document.visibilityState === 'visible') void loadBots();
    };
    window.addEventListener('focus', onFocus);
    window.addEventListener(BOTS_CHANGED_EVENT, onFocus);
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      window.removeEventListener('focus', onFocus);
      window.removeEventListener(BOTS_CHANGED_EVENT, onFocus);
      document.removeEventListener('visibilitychange', onVisibility);
    };
  }, [loadBots]);

  // Refresh once local runs settle, so a finished bot run updates its row
  // (thread / last-run state) without polling while anything is running.
  const prevAnyRunning = useRef(false);
  useEffect(() => {
    const anyRunning = flat.some((f) => f.running);
    if (prevAnyRunning.current && !anyRunning) void loadBots();
    prevAnyRunning.current = anyRunning;
  }, [flat, loadBots]);

  const loadRooms = useCallback(async () => {
    try {
      const list = await roomList({});
      setRooms(Array.isArray(list) ? list : []);
    } catch {
      /* rooms are optional; keep the last good list */
    }
  }, []);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    const refresh = () => {
      if (!disposed) void loadRooms();
    };
    void loadRooms();
    const onVisibility = () => {
      if (document.visibilityState === 'visible') refresh();
    };
    window.addEventListener('focus', refresh);
    window.addEventListener(ROOMS_CHANGED_EVENT, refresh);
    document.addEventListener('visibilitychange', onVisibility);
    const timer = window.setInterval(refresh, ROOMS_REFRESH_MS);
    void listen('room.updated', refresh)
      .then((off) => {
        if (disposed) off();
        else unlisten = off;
      })
      .catch(() => {
        /* transport listener unavailable outside Tauri */
      });
    return () => {
      disposed = true;
      unlisten?.();
      window.removeEventListener('focus', refresh);
      window.removeEventListener(ROOMS_CHANGED_EVENT, refresh);
      document.removeEventListener('visibilitychange', onVisibility);
      window.clearInterval(timer);
    };
  }, [loadRooms]);

  // A dialog that opens without taking focus leaves the keyboard on the row
  // behind it, so Return/Escape act on the wrong thing. Capture the trigger,
  // focus the safe action (Cancel), trap Tab, and hand focus back on close.
  useEffect(() => {
    if (!deleteTarget) return;
    const previous = document.activeElement;
    restoreFocusRef.current = previous instanceof HTMLElement ? previous : null;
    const searchFallback = searchRef.current ?? searchTrigger.current;
    const timer = window.setTimeout(() => cancelRef.current?.focus(), 0);

    const onKeyDown = (event: KeyboardEvent) => {
      // The dialog stays mounted if the person switches surfaces; its capture
      // listener must not eat Tab/Escape from the visible IDE.
      if (getActiveSurface() !== 'agent') return;
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        if (!deletingRef.current) setDeleteTarget(null);
        return;
      }
      if (event.key !== 'Tab') return;
      const root = dialogRef.current;
      if (!root) return;
      const focusable = Array.from(
        root.querySelectorAll<HTMLElement>(
          'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
        ),
      ).filter((element) => element.getClientRects().length > 0);
      if (focusable.length === 0) {
        event.preventDefault();
        root.focus();
        return;
      }
      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement;
      if (event.shiftKey && (active === first || !root.contains(active))) {
        event.preventDefault();
        last.focus();
      } else if (!event.shiftKey && (active === last || !root.contains(active))) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener('keydown', onKeyDown, true);
      const target = restoreFocusRef.current;
      if (target && document.contains(target)) target.focus();
      else searchFallback?.focus();
    };
  }, [deleteTarget]);

  const markRead = (threadId: string) => {
    if (!unreadRef.current.has(threadId)) return;
    const next = new Set(unreadRef.current);
    next.delete(threadId);
    unreadRef.current = next;
    setUnreadIds(next);
  };

  // On a narrow layout the rail is a full-screen page; choosing anything in it
  // returns to the content behind it.
  const openThread = (threadId: string, dir?: string) => {
    closeRailPage();
    markRead(threadId);
    openConversation(threadId, dir);
  };

  const openBot = (bot: BotProfile) => {
    closeRailPage();
    setOpenRoomId(null);
    setCrewBotId(bot.id);
    setView('bots');
  };

  const markCrewNotificationSeen = (key: string, at: number) => {
    const stamp = Math.max(Date.now(), at);
    setCrewSeen((previous) => {
      if ((previous[key] ?? 0) >= stamp) return previous;
      const next = { ...previous, [key]: stamp };
      saveCrewSeen(next);
      return next;
    });
  };

  /** Direct rooms are one-to-one chats with a bot: they open the Crew screen. */
  const directBotIdForRoom = useCallback(
    (room: CrewRoom): string | null => {
      const isDirect = Boolean(room.is_direct) || Boolean(room.name?.startsWith('direct:'));
      if (!isDirect) return null;
      const ids = (room.member_bot_ids ?? []).filter(
        (id) => id && id.trim().toLowerCase() !== 'user',
      );
      if (ids.length === 1) return ids[0];
      if (ids.length > 1) return null;
      if (room.name?.startsWith('direct:')) {
        const tokens = room.name
          .split(':')
          .slice(1)
          .map((token) => token.trim())
          .filter((token) => token && token.toLowerCase() !== 'user');
        if (tokens.length === 1) {
          const match = Array.from(botsById.values()).find(
            (bot) =>
              bot.id === tokens[0] || bot.name.trim().toLowerCase() === tokens[0].toLowerCase(),
          );
          return match?.id ?? tokens[0];
        }
      }
      const byName = Array.from(botsById.values()).find(
        (bot) => bot.name.trim().toLowerCase() === (room.name ?? '').trim().toLowerCase(),
      );
      return byName?.id ?? room.lead_bot_id ?? null;
    },
    [botsById],
  );

  const openRoomEntry = (room: CrewRoom) => {
    const botId = directBotIdForRoom(room);
    if (botId) {
      const bot = botsById.get(botId);
      if (bot) {
        openBot(bot);
        return;
      }
      closeRailPage();
      setOpenRoomId(null);
      setCrewBotId(botId);
      setView('bots');
      return;
    }
    // Group rooms open in the Crew screen's room chat (user + member agents).
    closeRailPage();
    setCrewBotId(null);
    setOpenRoomId(room.id);
    setView('bots');
  };

  const openCrewNotification = (notification: CrewNotification) => {
    markCrewNotificationSeen(notification.key, notification.at);
    if (notification.kind === 'bot') openBot(notification.bot);
    else openRoomEntry(notification.room);
  };

  const selectView = (
    next: 'dashboard' | 'scm' | 'prototype' | 'rooms' | 'inbox' | 'bots' | 'cloud',
  ) => {
    closeRailPage();
    if (next === 'dashboard') setComposeOpen(false);
    setView(next);
  };

  const closeSearch = () => {
    setSearchOpen(false);
    window.requestAnimationFrame(() => searchTrigger.current?.focus());
  };

  const closeSession = (item: ConversationItem) => {
    setContextMenu(null);
    closeThread(item.threadId);
    if (item.running || item.pending) {
      showSyncNote('Session closed. Its run continues in the background.');
    }
    // The row may be the element that had focus; hand it to the search field
    // once React removes it.
    window.setTimeout(() => (searchRef.current ?? searchTrigger.current)?.focus(), 0);
  };

  const openRowMenu = (item: ConversationItem, x: number, y: number) => {
    setContextMenu({ item, x, y });
  };

  const openKeyboardMenu = (item: ConversationItem, element: HTMLElement) => {
    const rect = element.getBoundingClientRect();
    openRowMenu(item, rect.left + 24, rect.bottom - 2);
  };

  const contextMenuItems: ContextMenuItem[] = contextMenu
    ? [
        {
          id: 'open-in-split',
          label:
            split.active && split.secondaryConversationId === contextMenu.item.threadId
              ? 'Close split view'
              : 'Open in split',
          icon: (
            <PhosphorIcon
              icon={SquareSplitHorizontalIcon}
              size={14}
              strokeWidth={1.6}
              color="currentColor"
            />
          ),
          onSelect: () => {
            if (split.active && split.secondaryConversationId === contextMenu.item.threadId) {
              closeSplit();
              return;
            }
            markRead(contextMenu.item.threadId);
            openThreadInSplit(contextMenu.item.threadId, contextMenu.item.dir);
          },
        },
        {
          id: 'close-session',
          label: 'Close session',
          icon: <PhosphorIcon icon={CloseIcon} size={14} strokeWidth={1.6} color="currentColor" />,
          onSelect: () => closeSession(contextMenu.item),
        },
        {
          id: 'delete-session',
          label:
            contextMenu.item.running || contextMenu.item.pending
              ? 'Delete session permanently (stop the run first)'
              : 'Delete session permanently',
          icon: <PhosphorIcon icon={TrashIcon} size={14} strokeWidth={1.6} color="currentColor" />,
          danger: true,
          separatorBefore: true,
          disabled: contextMenu.item.running || contextMenu.item.pending,
          onSelect: () => {
            setDeleteError(null);
            setDeleteTarget(contextMenu.item);
          },
        },
      ]
    : [];

  const openSettingsTab = (tab: SettingsTabId) => {
    setAccountMenuOpen(false);
    requestSettingsTab(tab);
    setSettingsOpen(true);
  };

  const accountMenuItems: ContextMenuItem[] = [
    {
      id: 'settings',
      label: 'Settings',
      icon: <PhosphorIcon icon={GearIcon} size={15} strokeWidth={1.7} color="currentColor" />,
      onSelect: () => openSettingsTab('general'),
    },
    {
      id: 'appearance',
      label: 'Appearance',
      icon: <PhosphorIcon icon={PaintBrushIcon} size={15} strokeWidth={1.7} color="currentColor" />,
      onSelect: () => openSettingsTab('appearance'),
    },
    {
      id: 'keyboard',
      label: 'Keyboard shortcuts',
      icon: <PhosphorIcon icon={KeyboardIcon} size={15} strokeWidth={1.7} color="currentColor" />,
      onSelect: () => openSettingsTab('keyboard'),
    },
    {
      id: 'providers',
      label: 'Providers',
      icon: <PhosphorIcon icon={PlugsConnectedIcon} size={15} strokeWidth={1.7} color="currentColor" />,
      onSelect: () => openSettingsTab('providers'),
    },
    {
      id: 'sign-out',
      label: 'Sign out',
      icon: <PhosphorIcon icon={SignOutIcon} size={15} strokeWidth={1.7} color="currentColor" />,
      danger: true,
      separatorBefore: true,
      onSelect: () => {
        setAccountMenuOpen(false);
        requestSignOut();
      },
    },
  ];

  // Close the drop-up on outside click or Escape, like any menu.
  useEffect(() => {
    if (!accountMenuOpen) return;
    const onPointerDown = (event: MouseEvent) => {
      if (footerRef.current && !footerRef.current.contains(event.target as Node)) {
        setAccountMenuOpen(false);
      }
    };
    const onEscape = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        setAccountMenuOpen(false);
        profileBtnRef.current?.focus();
      }
    };
    document.addEventListener('mousedown', onPointerDown);
    document.addEventListener('keydown', onEscape, true);
    return () => {
      document.removeEventListener('mousedown', onPointerDown);
      document.removeEventListener('keydown', onEscape, true);
    };
  }, [accountMenuOpen]);

  const newConversation = () => {
    closeRailPage();
    setComposeOpen(true);
    focusComposer();
    if (view !== 'home') setView('home');
  };

  const projectMetaFor = (item: ConversationItem) =>
    projectMeta.get(item.dir) ?? {
      name: item.dir.split(/[\\/]/).filter(Boolean).pop() || 'Session',
      tone: 1,
    };

  const renderSessionRow = (item: ConversationItem) => {
    const meta = projectMetaFor(item);
    const variant = isProjectSession(item) ? 'project' : 'chat';
    return (
      <ConversationRow
        key={item.threadId}
        item={item}
        variant={variant}
        selected={item.threadId === focusedConversationId}
        unread={unreadIds.has(item.threadId)}
        projectName={meta.name}
        projectDir={item.dir}
        timeLabel={formatHistoryTime(item.updatedAtMs ?? item.startedAtMs)}
        tone={meta.tone}
        menuOpen={contextMenu?.item.threadId === item.threadId}
        inSplit={split.active && split.secondaryConversationId === item.threadId}
        onSelect={() => openThread(item.threadId, item.dir)}
        onClose={() => closeSession(item)}
        onContextMenu={(event) => {
          event.preventDefault();
          event.stopPropagation();
          openRowMenu(item, event.clientX, event.clientY);
        }}
        onKeyboardMenu={(element) => openKeyboardMenu(item, element)}
      />
    );
  };

  const sessionSeeAll = !needle && sessions.length > VISIBLE_SESSIONS ? (
    <button
      type="button"
      className="haw-rail-seeall"
      onClick={() => setShowAll((value) => !value)}
    >
      {showAll ? 'Show less' : `Show all (${sessions.length})`}
    </button>
  ) : null;

  return (
    <aside className="haw-rail" aria-label="Sessions and workspace views">
      <nav className="haw-rail-nav haw-rail-primary-nav" aria-label="Workspace views">
        <NavItem
          icon={<PhosphorIcon icon={HouseIcon} size={17} strokeWidth={1.65} color="currentColor" filled={view === 'dashboard'} />}
          label="Home"
          active={view === 'dashboard'}
          onSelect={() => selectView('dashboard')}
        />
        <NavItem
          icon={<PhosphorIcon icon={PencilSimpleLineIcon} size={17} strokeWidth={1.65} color="currentColor" />}
          label="New session"
          active={false}
          className="haw-rail-navitem--new"
          onSelect={newConversation}
        />
        <NavItem
          icon={<PhosphorIcon icon={Search01Icon} size={17} strokeWidth={1.65} color="currentColor" />}
          label="Search sessions"
          active={searchOpen}
          ref={searchTrigger}
          onSelect={() => setSearchOpen(true)}
        />
        <NavItem
          icon={<PhosphorIcon icon={UsersThreeIcon} size={17} strokeWidth={1.65} color="currentColor" filled={view === 'bots'} />}
          label="Crew"
          active={view === 'bots'}
          badge={view === 'bots' ? 0 : crewUnread}
          onSelect={() => selectView('bots')}
        />
        <NavItem
          icon={<PhosphorIcon icon={TrayIcon} size={17} strokeWidth={1.65} color="currentColor" filled={view === 'inbox' || view === 'tasks'} />}
          label="Inbox"
          active={view === 'inbox' || view === 'tasks'}
          badge={view === 'inbox' || view === 'tasks' ? 0 : inboxUnread}
          onSelect={() => {
            setInboxUnread(0);
            selectView('inbox');
          }}
        />
        <NavItem
          icon={<PhosphorIcon icon={GitBranchIcon} size={17} strokeWidth={1.65} color="currentColor" filled={view === 'scm'} />}
          label="Source Control"
          active={view === 'scm'}
          onSelect={() => selectView('scm')}
        />
        <NavItem
          icon={<PhosphorIcon icon={CloudIcon} size={17} strokeWidth={1.65} color="currentColor" filled={view === 'cloud'} />}
          label="Cloud"
          active={view === 'cloud'}
          badge={view === 'cloud' ? 0 : cloudUnread}
          onSelect={() => {
            setCloudUnread(0);
            selectView('cloud');
          }}
        />
        <NavItem
          icon={<PhosphorIcon icon={PaintBrushIcon} size={17} strokeWidth={1.65} color="currentColor" filled={view === 'prototype'} />}
          label="Artifacts"
          active={view === 'prototype'}
          onSelect={() => selectView('prototype')}
        />
      </nav>

      <div className={showSessions ? 'haw-rail-scroll' : 'haw-rail-bots-only'}>
        {botDialog && createPortal(
          <Modal open title={botDialog.create ? 'New crew member' : 'Crew'} ariaLabel="Crew" onClose={closeBots} style={{ width: 560 }}>
            {botNotice && <p role="status">{botNotice}</p>}
            <Suspense fallback={<ProgressDots />}>
              <BotsPanel
                projectPath={flat.find((item) => item.threadId === focusedConversationId)?.dir ?? ''}
                initialCreate={botDialog.create}
                onFormChange={(create) => setBotDialog({ create })}
                onOpenProviderSettings={closeBots}
                initialRunId={botDialog.runId}
                runningThreadIds={runningThreadIds}
                onNotice={setBotNotice}
                onBotsChange={setBots}
                onOpenThread={(id, dir) => {
                  closeBots();
                  openThread(id, dir);
                }}
              />
            </Suspense>
          </Modal>,
          document.body,
        )}

        <section className="haw-rail-captains" aria-label="Crew">
          <div className="haw-rail-section-head">
            <button
              type="button"
              className="haw-rail-section-label haw-bots-toggle"
              aria-expanded={botsExpanded}
              aria-controls="haw-bot-avatars"
              aria-label={`Crew, ${crewNotifications.length}${workingBots > 0 ? `, ${workingBots} working` : ''}`}
              onClick={() => setBotsExpanded((expanded) => !expanded)}
            >
              <span className="haw-rail-section-title">Crew</span>
              <span className="haw-sr-only">Crew</span>
              {workingBots > 0 && <span className="haw-bots-working">{workingBots} working</span>}
            </button>
            <div className="haw-rail-section-actions">
              <button
                type="button"
                className="haw-icon-btn"
                aria-label="Add crew member"
                data-tip="New crew"
                title="New crew"
                onClick={() => setCaptainOpen(true)}
              >
                <PhosphorIcon icon={PlusSignIcon} size={15} strokeWidth={2} color="currentColor" />
              </button>
              <button
                type="button"
                className="haw-icon-btn"
                aria-label="Manage crew"
                data-tip="Manage crew"
                title="Manage crew"
                onClick={() => setBotDialog({})}
              >
                <PhosphorIcon icon={DotsThreeIcon} size={17} strokeWidth={2} color="currentColor" />
              </button>
            </div>
          </div>
          <div id="haw-bot-avatars" className="haw-crew-strip" hidden={!botsExpanded}>
            {crewNotifications.length === 0 ? (
              <p className="haw-crew-empty">Nothing going on here</p>
            ) : (
              crewNotifications.map((notification) => (
                <CrewNotificationAvatar
                  key={notification.key}
                  notification={notification}
                  selected={
                    notification.kind === 'bot'
                      ? view === 'bots' && crewBotId === notification.bot.id
                      : view === 'rooms' && openRoomId === notification.room.id
                  }
                  onSelect={() => openCrewNotification(notification)}
                />
              ))
            )}
          </div>
        </section>

        {showSessions && (
          <section className="haw-rail-threads" aria-label="Threads">
            <div className="haw-rail-section-head">
              <span className="haw-rail-section-label">
                <span className="haw-rail-section-title">History</span>
              </span>
              <div className="haw-rail-section-actions">
                <button
                  type="button"
                  className="haw-icon-btn"
                  aria-label="New thread"
                  data-tip="New thread"
                  title="New thread"
                  onClick={newConversation}
                >
                  <PhosphorIcon icon={PlusSignIcon} size={15} strokeWidth={2} color="currentColor" />
                </button>
              </div>
            </div>

            {loading && sessions.length === 0 ? (
              <SkeletonRows />
            ) : (
              <>
                <section className="haw-rail-history" aria-label="History">
                  {historyEntries.length === 0 ? (
                    <div className="haw-rail-empty">
                      <span className="haw-rail-empty-icon" aria-hidden="true">
                        <PhosphorIcon icon={CommentAdd01Icon} size={24} strokeWidth={1.5} color="currentColor" />
                      </span>
                      <strong>
                        {search.trim()
                          ? 'No matching history'
                          : closedVisibleCount > 0
                            ? 'No open sessions'
                            : 'No history yet'}
                      </strong>
                      <span className="haw-rail-empty-hint">
                        {search.trim()
                          ? 'Try a different search, or clear the field.'
                          : closedVisibleCount > 0
                            ? 'Press Ctrl K to reopen a closed session.'
                            : narrow
                              ? 'Start one from home.'
                              : 'Start one from the home page.'}
                      </span>
                    </div>
                  ) : (
                    <div className="haw-rail-history-list">
                      {historyEntries.map((entry) => renderSessionRow(entry.item))}
                    </div>
                  )}
                </section>
                {sessionSeeAll}
              </>
            )}
          </section>
        )}
      </div>

      {narrow && (
        <div className="haw-rail-floating-actions">
          <button
            type="button"
            className="haw-rail-float haw-rail-float-settings"
            onClick={() => setSettingsOpen(true)}
            aria-label="Settings"
            title="Settings"
          >
            <PhosphorIcon icon={GearIcon} size={20} strokeWidth={1.6} color="currentColor" />
          </button>
          <button
            type="button"
            className="haw-rail-float haw-rail-float-new"
            onClick={newConversation}
            aria-label="New session (Ctrl N)"
            title="New session"
          >
            <PhosphorIcon icon={PlusSignIcon} size={18} strokeWidth={2} color="currentColor" />
            <span className="haw-rail-float-new-label">New</span>
          </button>
        </div>
      )}

      {!narrow && (
        <div className="haw-rail-footer-wrap" ref={footerRef}>
          {accountMenuOpen ? (
            <AccountDropUp
              name={profileName}
              email={profileEmail}
              userId={userId}
              workspace={activeWorkspaceName}
              items={accountMenuItems}
            />
          ) : null}
          <div className="haw-rail-footer">
            <button
              ref={profileBtnRef}
              type="button"
              className="haw-rail-profile"
              aria-label={`Account menu for ${profileName}`}
              aria-haspopup="menu"
              aria-expanded={accountMenuOpen}
              title={userId ? `Signed in · ${userId}` : 'Account'}
              onMouseDown={(event) => event.stopPropagation()}
              onClick={() => setAccountMenuOpen((open) => !open)}
            >
              <span className="haw-rail-profile-avatar" aria-hidden="true">
                {profileInitials(profileName)}
              </span>
              <span className="haw-rail-profile-text">
                <span className="haw-rail-profile-name">{profileName}</span>
                <span className="haw-rail-profile-sub">{profileSubtitle}</span>
                {userIdShort ? (
                  <span className="haw-rail-profile-id" title={userId}>
                    ID {userIdShort}
                  </span>
                ) : null}
              </span>
              <span className="haw-rail-profile-caret" aria-hidden="true">
                <PhosphorIcon icon={CaretUpDownIcon} size={13} strokeWidth={1.7} color="currentColor" />
              </span>
            </button>
          </div>
        </div>
      )}

      <SessionSearchPanel
        open={searchOpen}
        onClose={closeSearch}
        entries={[
          ...[...flat]
            .sort((a, b) => b.startedAtMs - a.startedAtMs)
            .filter(
              (item, index, all) => all.findIndex((other) => other.threadId === item.threadId) === index,
            )
            .map(
              (item): SearchEntry => ({
                key: `session:${item.threadId}`,
                kind: 'session',
                title: extractAttachmentDisplay(item.title).text || 'Untitled conversation',
                meta: projectMetaFor(item).name,
                onSelect: () => openThread(item.threadId, item.dir),
              }),
            ),
          ...filteredRooms.map(
            (room): SearchEntry => ({
              key: `room:${room.id}`,
              kind: 'room',
              title: room.name || 'Untitled room',
              meta: room.workspace_dir ?? '',
              onSelect: () => openRoomEntry(room),
            }),
          ),
        ]}
      />

      <NewCaptainModal
        open={captainOpen}
        onClose={() => setCaptainOpen(false)}
        onCreated={(bot) => {
          setBots((current) => [bot, ...current]);
        }}
      />

      <AnimatePresence>
        {deleteTarget && (
          <motion.div
            className="haw-rail-dialog-backdrop"
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            transition={{ duration: 0.16 }}
            onClick={() => {
              if (!deleting) setDeleteTarget(null);
            }}
          >
            <motion.div
              ref={dialogRef}
              role="dialog"
              aria-modal="true"
              aria-labelledby="haw-delete-session-title"
              aria-describedby="haw-delete-session-description"
              tabIndex={-1}
              className="haw-rail-dialog"
              initial={{ opacity: 0, y: 10, scale: 0.985 }}
              animate={{ opacity: 1, y: 0, scale: 1 }}
              exit={{ opacity: 0, y: 6, scale: 0.99 }}
              transition={{ duration: 0.2, ease: EASE.standard }}
              onClick={(event) => event.stopPropagation()}
            >
              <h2 id="haw-delete-session-title">Delete this session?</h2>
              <p id="haw-delete-session-description">
                This removes the thread&apos;s transcripts, runs, checkpoints, and attachments
                from the local database. Its isolated worktree and any uncommitted work in it
                are preserved.
              </p>
              <div className="haw-rail-dialog-session">
                {extractAttachmentDisplay(deleteTarget.title).text || 'Untitled session'}
              </div>
              {deleteError && <div className="haw-rail-dialog-error" role="alert">{deleteError}</div>}
              <div className="haw-rail-dialog-actions">
                <button
                  ref={cancelRef}
                  type="button"
                  className="haw-rail-dialog-cancel"
                  disabled={deleting}
                  onClick={() => setDeleteTarget(null)}
                >
                  Cancel
                </button>
                <button
                  type="button"
                  className="haw-rail-dialog-delete"
                  disabled={deleting}
                  onClick={() => {
                    const target = deleteTarget;
                    if (!target) return;
                    setDeleting(true);
                    setDeleteError(null);
                    void harnessThreadDelete(target.threadId, target.dir)
                      .then(() => {
                        const store = useAgentWindowStore.getState();
                        for (const pending of [...store.pending]) {
                          if ((pending.threadId ?? pending.sessionId) === target.threadId) {
                            store.dropPending(pending.sessionId);
                          }
                        }
                        if (openConversationId === target.threadId) closeConversation();
                        // The trigger row is about to disappear; return focus to
                        // the rail search instead of a detached button.
                        restoreFocusRef.current = null;
                        setDeleteTarget(null);
                        return refreshConversations();
                      })
                      .catch((error: unknown) => {
                        setDeleteError(
                          error instanceof Error ? error.message : String(error ?? 'Delete failed'),
                        );
                      })
                      .finally(() => setDeleting(false));
                  }}
                >
                  {deleting ? 'Deleting…' : 'Delete session'}
                </button>
              </div>
            </motion.div>
          </motion.div>
        )}
      </AnimatePresence>

      <ContextMenu
        open={contextMenu !== null}
        point={contextMenu ? { x: contextMenu.x, y: contextMenu.y } : null}
        items={contextMenuItems}
        onClose={() => setContextMenu(null)}
        label="Session actions"
      />
    </aside>
  );
}
