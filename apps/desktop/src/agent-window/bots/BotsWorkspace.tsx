import {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
} from 'react';
import { motion, useReducedMotion } from 'framer-motion';
import {
  ArrowRightIcon,
  CaretDownIcon,
  CaretUpIcon,
  ChatCircleDotsIcon,
  CopyIcon,
  FileTextIcon,
  FloppyDiskIcon,
  MagnifyingGlassIcon,
  PaperPlaneRightIcon,
  PlusIcon,
  RobotIcon,
  SidebarSimpleIcon,
  TrashIcon,
  WarningCircleIcon,
  XIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { BotAvatar } from '../../components/BotAvatar';
import ProgressDots from '../../components/agentic/ProgressDots';
import {
  botCancelTask,
  botCreate,
  botDelete,
  botList,
  botRetryTask,
  botRun,
  botSetThreadModel,
  botTasks,
  botThreadModel,
  botUpdate,
  type BotFallbackModel,
  type BotPermissionLevel,
  type BotProfile,
  type BotTask,
  type BotThreadModel,
} from '../../lib/api/bots';
import { harnessProjectThread, type HarnessTaskSection } from '../../lib/api/harness';
import { artifactList, type ArtifactSummary } from '../../lib/api/artifacts';
import { openCodeUsageLimits, type OpenCodeUsageLimits } from '../../lib/api/opencode';
import { roomList, type CrewRoom } from '../../lib/api/crewRooms';
import { Markdown } from '../../packages/markdown';
import { Queue, QueueItem, QueueList, QueueSection } from '../../components/ai-elements/queue';
import RoomsWorkspace from '../../packages/aleph-crew-room/RoomsWorkspace';
import { refreshConversations } from '../conversations/useConversations';
import { useAgentWindowStore } from '../agentStore';
import { useAgentPrefs } from '../prefs';
import { useHaruStore } from '../../store/haruStore';
import CrewModelPicker, { type CrewModelSelection } from './CrewModelPicker';
import './bots.css';
import './bots-minimal.css';

const ArtifactWorkspace = lazy(
  () => import('../../packages/aleph-artifacts/ArtifactWorkspace'),
);

const EASE: [number, number, number, number] = [0.16, 1, 0.3, 1];
const POLL_MS = 1200;
const PANEL_KEY = 'haru:crew-panel-open';
const ARTIFACT_CLOSE_MS = 180;
const TERMINAL = new Set([
  'completed',
  'done',
  'failed',
  'error',
  'interrupted',
  'aborted',
  'cancelled',
]);

type PanelTab = 'details' | 'advanced' | 'usage';

interface BotMessage {
  key: string;
  role: 'user' | 'assistant' | 'system';
  content: string;
  ts: number;
  /** Harness session that produced this message; links inline artifacts. */
  sessionId?: string;
}

interface CrewDraft {
  name: string;
  kind: string;
  persona: string;
  dir: string;
  provider: string;
  model: string;
  effort: string;
  variant: string;
  fallback_models: BotFallbackModel[];
  permission_level: BotPermissionLevel;
  memory_enabled: boolean;
  memory_notes: string;
  allowed_tools: string;
  denied_tools: string;
}

function draftFromBot(bot: BotProfile): CrewDraft {
  return {
    name: bot.name,
    kind: bot.kind,
    persona: bot.persona,
    dir: bot.dir,
    provider: bot.provider ?? '',
    model: bot.model ?? '',
    effort: bot.effort ?? '',
    variant: bot.variant ?? '',
    fallback_models: bot.fallback_models ?? [],
    permission_level: bot.permission_level,
    memory_enabled: bot.memory_enabled,
    memory_notes: bot.memory_notes,
    allowed_tools: bot.allowed_tools.join('\n'),
    denied_tools: bot.denied_tools.join('\n'),
  };
}

function parseToolList(raw: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const part of raw.split(/[\n,]/)) {
    const value = part.trim();
    if (!value || seen.has(value)) continue;
    seen.add(value);
    out.push(value);
  }
  return out;
}

function flattenMessages(sections: HarnessTaskSection[]): BotMessage[] {
  const out: BotMessage[] = [];
  const sortedSections = [...sections].sort(
    (a, b) => (a?.task_seq ?? 0) - (b?.task_seq ?? 0),
  );
  for (const section of sortedSections) {
    if (!section || !Array.isArray(section.messages)) continue;
    const messages = [...section.messages].sort((a, b) => (a?.seq ?? 0) - (b?.seq ?? 0));
    for (const message of messages) {
      if (!message || (message.role !== 'user' && message.role !== 'assistant' && message.role !== 'system')) {
        continue;
      }
      const content = typeof message.content === 'string' ? message.content.trim() : '';
      if (!content) continue;
      out.push({
        key: `${section.session_id ?? section.task_seq}:${message.seq ?? out.length}`,
        role: message.role,
        content,
        ts:
          typeof message.ts === 'number' && Number.isFinite(message.ts)
            ? message.ts
            : section.started_at_ms ?? 0,
        sessionId: section.session_id ?? undefined,
      });
    }
  }
  return out;
}

function startOfDay(ts: number): number {
  const date = new Date(ts);
  if (Number.isNaN(date.getTime()) || ts <= 0) return 0;
  return new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
}

function dayLabel(ts: number): string {
  const day = startOfDay(ts);
  if (!day) return '';
  const today = startOfDay(Date.now());
  const yesterday = today - 24 * 60 * 60 * 1000;
  if (day === today) return 'Today';
  if (day === yesterday) return 'Yesterday';
  const date = new Date(ts);
  const sameYear = date.getFullYear() === new Date().getFullYear();
  return new Intl.DateTimeFormat(undefined, {
    ...(sameYear ? {} : { year: 'numeric' as const }),
    month: 'short',
    day: 'numeric',
  }).format(date);
}

function clockLabel(ts: number): string {
  if (!Number.isFinite(ts) || ts <= 0) return '';
  const date = new Date(ts);
  if (Number.isNaN(date.getTime())) return '';
  return new Intl.DateTimeFormat(undefined, {
    hour: 'numeric',
    minute: '2-digit',
  }).format(date);
}

function listTimeLabel(ts: number | null | undefined): string {
  if (!ts || !Number.isFinite(ts) || ts <= 0) return '';
  const day = startOfDay(ts);
  if (day === startOfDay(Date.now())) return clockLabel(ts);
  return dayLabel(ts);
}

function resetLabel(ts: number | null): string {
  if (!ts || !Number.isFinite(ts)) return '';
  const diff = ts - Date.now();
  if (diff <= 0) return 'resets soon';
  const hours = Math.round(diff / (60 * 60 * 1000));
  if (hours < 24) return `resets in ${Math.max(1, hours)}h`;
  const days = Math.round(hours / 24);
  return `resets in ${days} day${days === 1 ? '' : 's'}`;
}

function baseName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

function botModelLabel(bot: BotProfile): string {
  const parts = [bot.provider, bot.model].filter(
    (part): part is string => typeof part === 'string' && part.trim().length > 0,
  );
  return parts.length > 0 ? parts.join(' · ') : 'Session default';
}

function taskStatusLabel(status: string): string {
  return (status || 'queued').replace(/_/g, ' ');
}

/** Collect public markdown links from a Crew reply so bare `[1]` markers can
 *  resolve to minimal inline citations without a separate sources payload. */
function citationSourcesFromMarkdown(content: string): Array<{ url: string; title?: string }> {
  const out: Array<{ url: string; title?: string }> = [];
  const seen = new Set<string>();
  const pattern = /\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g;
  let match: RegExpExecArray | null;
  while ((match = pattern.exec(content)) !== null) {
    const url = match[2]?.trim();
    if (!url || seen.has(url)) continue;
    seen.add(url);
    const label = match[1]?.trim();
    out.push({ url, title: label && !/^\d+$/.test(label) ? label : undefined });
    if (out.length >= 12) break;
  }
  return out;
}

function formatElapsed(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return '';
  const total = Math.floor(ms / 1000);
  if (total < 60) return `${total}s`;
  const minutes = Math.floor(total / 60);
  const seconds = total % 60;
  if (minutes < 60) return `${minutes}m ${String(seconds).padStart(2, '0')}s`;
  const hours = Math.floor(minutes / 60);
  return `${hours}h ${String(minutes % 60).padStart(2, '0')}m`;
}

const STAGE_LABELS: Record<string, string> = {
  provider: 'Waiting for the model',
  planning: 'Planning the work',
  plan: 'Planning the work',
  tools: 'Running tools',
  tool: 'Running tools',
  reflect: 'Reviewing results',
  reflection: 'Reviewing results',
  done: 'Finishing up',
  finish: 'Finishing up',
};

const FAILED_TASK = new Set(['failed', 'error', 'interrupted', 'aborted', 'cancelled']);

interface ActivityEvent {
  kind?: string;
  name?: string;
  text?: string;
  status?: string;
  reasoning?: string;
  component?: string;
}

function sectionActivity(section: HarnessTaskSection | null): string {
  if (!section) return 'Starting the run';
  const stage = (section.current_stage ?? '').toLowerCase();
  const messages = Array.isArray(section.messages) ? section.messages : [];
  let latest = '';
  for (let index = messages.length - 1; index >= 0; index -= 1) {
    const message = messages[index];
    const parts = message?.parts as
      | {
          events?: ActivityEvent[];
          reasoning?: string;
        }
      | undefined;
    const events = Array.isArray(parts?.events) ? parts.events : [];
    for (let eventIndex = events.length - 1; eventIndex >= 0; eventIndex -= 1) {
      const event = events[eventIndex];
      if (!event) continue;
      if (event.kind === 'tool' && event.name) {
        const status = (event.status ?? '').toLowerCase();
        const inToolStage = stage === 'tools' || stage === 'tool';
        if (inToolStage || status === 'running' || status === 'pending') {
          return `Running ${event.name}`;
        }
        if (!latest) latest = `Ran ${event.name}`;
        continue;
      }
      if (event.kind === 'component') {
        if (!latest) latest = event.component ? `Rendering ${event.component}` : 'Rendering the interface';
        continue;
      }
      if (event.kind === 'reasoning' || event.reasoning) {
        if (!latest) latest = 'Thinking through the task';
        continue;
      }
      if ((event.kind === 'commentary' || event.kind === 'message' || event.kind === 'text') && event.text?.trim()) {
        if (!latest) latest = 'Writing a response';
      }
    }
    if (latest) break;
    if (parts?.reasoning?.trim()) {
      latest = 'Thinking through the task';
      break;
    }
  }
  if (stage) {
    return STAGE_LABELS[stage] ?? `Working · ${stage}`;
  }
  return latest || 'Working on the task';
}

function readPanelOpen(): boolean {
  try {
    const raw = localStorage.getItem(PANEL_KEY);
    if (raw === null) return true;
    return raw === '1';
  } catch {
    return true;
  }
}

export interface BotsWorkspaceProps {
  initialBotId?: string | null;
  runningThreadIds?: ReadonlySet<string>;
}

export default function BotsWorkspace({
  initialBotId = null,
  runningThreadIds,
}: BotsWorkspaceProps) {
  const reduceMotion = useReducedMotion();
  const setCrewBotId = useAgentWindowStore((s) => s.setCrewBotId);
  const openRoomId = useAgentWindowStore((s) => s.openRoomId);
  const setOpenRoomId = useAgentWindowStore((s) => s.setOpenRoomId);
  const projects = useHaruStore((s) => s.projects);
  const currentProjectPath = useHaruStore((s) => s.currentProject?.path ?? null);
  const lastProjectPath = useAgentPrefs((s) => s.lastProjectPath);

  const [bots, setBots] = useState<BotProfile[]>([]);
  const [rooms, setRooms] = useState<CrewRoom[]>([]);
  const [loading, setLoading] = useState(true);
  const [query, setQuery] = useState('');
  const [selectedId, setSelectedId] = useState<string | null>(initialBotId);
  const [panelOpen, setPanelOpen] = useState<boolean>(readPanelOpen);
  const [panelTab, setPanelTab] = useState<PanelTab>('details');
  const [draft, setDraft] = useState<CrewDraft | null>(null);
  const [threadModel, setThreadModel] = useState<BotThreadModel | null>(null);
  const [usage, setUsage] = useState<OpenCodeUsageLimits | null>(null);
  const [usageLoading, setUsageLoading] = useState(false);
  const [saving, setSaving] = useState(false);
  const [panelNotice, setPanelNotice] = useState<string | null>(null);
  const [panelError, setPanelError] = useState<string | null>(null);

  const [messages, setMessages] = useState<BotMessage[]>([]);
  const [threadSections, setThreadSections] = useState<HarnessTaskSection[]>([]);
  const [artifacts, setArtifacts] = useState<ArtifactSummary[]>([]);
  const [artifactDrawerId, setArtifactDrawerId] = useState<string | null>(null);
  const [artifactClosing, setArtifactClosing] = useState(false);
  const artifactCloseTimer = useRef<number | null>(null);
  const [nowTick, setNowTick] = useState(() => Date.now());
  const [threadLoading, setThreadLoading] = useState(false);
  const [threadError, setThreadError] = useState<string | null>(null);
  const [draftMessage, setDraftMessage] = useState('');
  const [sending, setSending] = useState(false);
  const [awaiting, setAwaiting] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [retrying, setRetrying] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [pendingUser, setPendingUser] = useState<{ text: string; ts: number } | null>(null);
  const [queuedMessages, setQueuedMessages] = useState<Array<{ id: string; text: string }>>([]);
  const [tasks, setTasks] = useState<BotTask[]>([]);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const threadRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLTextAreaElement | null>(null);
  const stickToBottomRef = useRef(true);
  const awaitingSinceRef = useRef(0);
  const draftBotIdRef = useRef<string | null>(null);

  useEffect(() => {
    try {
      localStorage.setItem(PANEL_KEY, panelOpen ? '1' : '0');
    } catch {
      /* preference storage may be unavailable */
    }
  }, [panelOpen]);

  useEffect(() => {
    if (initialBotId) setSelectedId(initialBotId);
  }, [initialBotId]);

  // Opening the Crew tab must not steal focus into the composer.
  useEffect(() => {
    const blurComposer = () => {
      const active = document.activeElement;
      if (
        active instanceof HTMLTextAreaElement &&
        active.classList.contains('haw-bots-composer-input')
      ) {
        active.blur();
      }
    };
    blurComposer();
    const raf = window.requestAnimationFrame(blurComposer);
    return () => window.cancelAnimationFrame(raf);
  }, []);

  const loadBots = useCallback(async () => {
    try {
      const list = await botList();
      setBots(Array.isArray(list) ? list : []);
    } catch {
      /* transport unavailable outside Tauri */
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadBots();
    const refresh = () => void loadBots();
    window.addEventListener('focus', refresh);
    window.addEventListener('haru:bots-changed', refresh);
    return () => {
      window.removeEventListener('focus', refresh);
      window.removeEventListener('haru:bots-changed', refresh);
    };
  }, [loadBots]);

  const loadRooms = useCallback(async () => {
    try {
      const list = await roomList({});
      setRooms(Array.isArray(list) ? list : []);
    } catch {
      /* rooms are optional; keep the last good list */
    }
  }, []);

  useEffect(() => {
    void loadRooms();
    const refresh = () => void loadRooms();
    window.addEventListener('focus', refresh);
    window.addEventListener('haru:rooms-changed', refresh);
    const timer = window.setInterval(refresh, 10_000);
    return () => {
      window.removeEventListener('focus', refresh);
      window.removeEventListener('haru:rooms-changed', refresh);
      window.clearInterval(timer);
    };
  }, [loadRooms]);

  // Group rooms only: direct rooms are the agent rows themselves.
  const visibleRooms = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return rooms
      .filter((room) => !room.is_direct && !room.name?.startsWith('direct:'))
      .filter((room) => {
        if (!needle) return true;
        return [room.name, room.objective, room.status, room.latest_update ?? ''].some((value) =>
          (value ?? '').toLowerCase().includes(needle),
        );
      })
      .sort((a, b) => (b.updated_at_ms ?? 0) - (a.updated_at_ms ?? 0));
  }, [query, rooms]);

  const selectedBot = useMemo(() => {
    if (bots.length === 0) return null;
    return bots.find((bot) => bot.id === selectedId) ?? bots[0];
  }, [bots, selectedId]);

  useEffect(() => {
    if (selectedBot && selectedBot.id !== selectedId) {
      setSelectedId(selectedBot.id);
    }
  }, [selectedBot, selectedId]);

  useEffect(() => {
    if (!selectedBot) {
      draftBotIdRef.current = null;
      setDraft(null);
      return;
    }
    if (draftBotIdRef.current === selectedBot.id) return;
    draftBotIdRef.current = selectedBot.id;
    setDraft(draftFromBot(selectedBot));
    setPanelNotice(null);
    setPanelError(null);
  }, [selectedBot]);

  const filteredBots = useMemo(() => {
    const needle = query.trim().toLowerCase();
    if (!needle) return bots;
    return bots.filter((bot) =>
      [bot.name, bot.persona, bot.kind, bot.provider ?? '', bot.model ?? ''].some((value) =>
        value.toLowerCase().includes(needle),
      ),
    );
  }, [bots, query]);

  const selectedBotId = selectedBot?.id ?? null;
  const selectedBotDir = selectedBot?.dir ?? '';
  const selectedBotThreadId = selectedBot?.thread_id ?? null;

  useEffect(() => {
    if (!selectedBotId || !selectedBotThreadId) {
      setThreadModel(null);
      return;
    }
    let alive = true;
    void botThreadModel(selectedBotId, selectedBotThreadId)
      .then((row) => {
        if (alive) setThreadModel(row);
      })
      .catch(() => {
        if (alive) setThreadModel(null);
      });
    return () => {
      alive = false;
    };
  }, [selectedBotId, selectedBotThreadId, selectedBot?.updated_at_ms]);

  const loadThread = useCallback(async (dir: string, threadId: string | null) => {
    if (!threadId) {
      setMessages([]);
      setThreadSections([]);
      setArtifacts([]);
      setThreadError(null);
      return;
    }
    setThreadLoading(true);
    setThreadError(null);
    try {
      const [sectionsResult, artifactsResult] = await Promise.allSettled([
        harnessProjectThread(dir, threadId),
        artifactList({ dir }),
      ]);
      if (sectionsResult.status === 'fulfilled') {
        const rows = Array.isArray(sectionsResult.value) ? sectionsResult.value : [];
        setThreadSections(rows);
        setMessages(flattenMessages(rows));
      } else {
        const cause = sectionsResult.reason;
        setThreadError(cause instanceof Error ? cause.message : String(cause));
      }
      setArtifacts(
        artifactsResult.status === 'fulfilled' && Array.isArray(artifactsResult.value)
          ? artifactsResult.value
          : [],
      );
    } finally {
      setThreadLoading(false);
    }
  }, []);

  const openArtifact = useCallback((id: string) => {
    if (artifactCloseTimer.current !== null) {
      window.clearTimeout(artifactCloseTimer.current);
      artifactCloseTimer.current = null;
    }
    setArtifactClosing(false);
    setArtifactDrawerId(id);
  }, []);

  const closeArtifact = useCallback(() => {
    if (!artifactDrawerId || artifactClosing) return;
    setArtifactClosing(true);
    artifactCloseTimer.current = window.setTimeout(() => {
      artifactCloseTimer.current = null;
      setArtifactDrawerId(null);
      setArtifactClosing(false);
    }, ARTIFACT_CLOSE_MS);
  }, [artifactClosing, artifactDrawerId]);

  useEffect(() => {
    if (!artifactDrawerId) return;
    const onKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        closeArtifact();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [artifactDrawerId, closeArtifact]);

  useEffect(() => {
    return () => {
      if (artifactCloseTimer.current !== null) {
        window.clearTimeout(artifactCloseTimer.current);
      }
    };
  }, []);

  useEffect(() => {
    setMessages([]);
    setThreadSections([]);
    setArtifacts([]);
    setPendingUser(null);
    setSendError(null);
    setAwaiting(false);
    setQueuedMessages([]);
    setArtifactDrawerId(null);
    setArtifactClosing(false);
  }, [selectedBotId]);

  useEffect(() => {
    if (selectedBotId && selectedBotDir) {
      void loadThread(selectedBotDir, selectedBotThreadId);
    }
  }, [selectedBotId, selectedBotDir, selectedBotThreadId, loadThread]);

  const loadTasks = useCallback(async (botId: string) => {
    try {
      const list = await botTasks(botId);
      setTasks(Array.isArray(list) ? list : []);
    } catch {
      setTasks([]);
    }
  }, []);

  useEffect(() => {
    if (!selectedBotId) {
      setTasks([]);
      return;
    }
    void loadTasks(selectedBotId);
  }, [selectedBotId, loadTasks, awaiting]);

  const loadUsage = useCallback(async () => {
    setUsageLoading(true);
    try {
      setUsage(await openCodeUsageLimits());
    } catch {
      setUsage({
        available: false,
        source: null,
        windows: [],
        error: 'Usage limits are unavailable right now.',
      });
    } finally {
      setUsageLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!panelOpen) return;
    void loadUsage();
  }, [panelOpen, selectedBotId, loadUsage]);

  const activeTask = useMemo(
    () =>
      [...tasks]
        .sort((a, b) => (b.created_at_ms ?? 0) - (a.created_at_ms ?? 0))
        .find((task) => !TERMINAL.has((task.status ?? '').toLowerCase())) ?? null,
    [tasks],
  );
  const latestTask = useMemo(
    () =>
      [...tasks].sort((a, b) => (b.created_at_ms ?? 0) - (a.created_at_ms ?? 0))[0] ?? null,
    [tasks],
  );
  const latestSection = useMemo(() => {
    const sorted = [...threadSections].sort(
      (a, b) => (a.task_seq ?? 0) - (b.task_seq ?? 0),
    );
    return sorted.length > 0 ? sorted[sorted.length - 1] : null;
  }, [threadSections]);

  const pollActive = awaiting || Boolean(activeTask);
  const runActive = sending || pollActive;
  const currentSection = useMemo(() => {
    if (!latestSection) return null;
    if (activeTask?.session_id && latestSection.session_id === activeTask.session_id) {
      return latestSection;
    }
    if (pollActive && !TERMINAL.has((latestSection.status ?? '').toLowerCase())) {
      return latestSection;
    }
    return null;
  }, [activeTask?.session_id, latestSection, pollActive]);
  const runActivity = sectionActivity(currentSection);
  const runStartedMs =
    activeTask?.started_at_ms ??
    activeTask?.created_at_ms ??
    currentSection?.started_at_ms ??
    pendingUser?.ts ??
    0;
  const runElapsed = runStartedMs > 0 ? formatElapsed(nowTick - runStartedMs) : '';
  const runTurns = currentSection?.turns_used ?? 0;
  const runMeta = [
    runTurns > 0 ? `Turn ${runTurns}` : '',
    runElapsed,
  ]
    .filter(Boolean)
    .join(' · ');

  useEffect(() => {
    if (!runActive) return;
    setNowTick(Date.now());
    const timer = window.setInterval(() => setNowTick(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [runActive]);

  // While a crew run is in flight, poll its thread and task row until it
  // settles. This also resumes when the tab is reopened during a live run.
  useEffect(() => {
    if (!pollActive || !selectedBotId) return;
    let disposed = false;
    awaitingSinceRef.current = Date.now();
    const tick = async () => {
      if (disposed) return;
      await loadThread(selectedBotDir, selectedBotThreadId);
      try {
        const list = await botTasks(selectedBotId);
        const rows = Array.isArray(list) ? list : [];
        if (disposed) return;
        setTasks(rows);
        const active = rows.some((task) => !TERMINAL.has((task.status ?? '').toLowerCase()));
        if (!active) {
          setAwaiting(false);
          await loadBots();
          await refreshConversations().catch(() => {});
        }
      } catch {
        if (Date.now() - awaitingSinceRef.current > 120_000) setAwaiting(false);
      }
    };
    const timer = window.setInterval(() => void tick(), POLL_MS);
    void tick();
    return () => {
      disposed = true;
      window.clearInterval(timer);
    };
  }, [
    pollActive,
    loadBots,
    loadThread,
    selectedBotDir,
    selectedBotId,
    selectedBotThreadId,
  ]);

  const displayedMessages = useMemo(() => {
    if (!pendingUser) return messages;
    const seen = messages.some(
      (message) => message.role === 'user' && message.content.trim() === pendingUser.text.trim(),
    );
    if (seen) return messages;
    return [
      ...messages,
      {
        key: `pending-user-${pendingUser.ts}`,
        role: 'user' as const,
        content: pendingUser.text,
        ts: pendingUser.ts,
      },
    ];
  }, [messages, pendingUser]);

  useEffect(() => {
    if (pendingUser && messages.some((m) => m.role === 'user' && m.content.trim() === pendingUser.text.trim())) {
      setPendingUser(null);
    }
  }, [messages, pendingUser]);

  const artifactsBySession = useMemo(() => {
    const map = new Map<string, ArtifactSummary[]>();
    for (const artifact of artifacts) {
      const sessionId = artifact.session_id?.trim();
      if (!sessionId) continue;
      const list = map.get(sessionId);
      if (list) list.push(artifact);
      else map.set(sessionId, [artifact]);
    }
    for (const list of map.values()) {
      list.sort((a, b) => b.updated_at_ms - a.updated_at_ms);
    }
    return map;
  }, [artifacts]);

  const lastAssistantKeyBySession = useMemo(() => {
    const map = new Map<string, string>();
    for (const message of displayedMessages) {
      if (message.role === 'assistant' && message.sessionId) {
        map.set(message.sessionId, message.key);
      }
    }
    return map;
  }, [displayedMessages]);

  useLayoutEffect(() => {
    if (!stickToBottomRef.current) return;
    const thread = threadRef.current;
    if (thread) thread.scrollTop = thread.scrollHeight;
  }, [displayedMessages, runActive, runActivity]);

  useLayoutEffect(() => {
    const input = inputRef.current;
    if (!input) return;
    input.style.height = 'auto';
    if (input.scrollHeight > 0) input.style.height = `${Math.min(input.scrollHeight, 140)}px`;
  }, [draftMessage]);

  const selectBot = (bot: BotProfile) => {
    setOpenRoomId(null);
    setSelectedId(bot.id);
    setCrewBotId(bot.id);
    setPendingUser(null);
    setSendError(null);
    stickToBottomRef.current = true;
  };

  const openRoomChat = (roomId: string) => {
    setCrewBotId(null);
    setOpenRoomId(roomId);
  };

  const startRun = useCallback(
    async (text: string): Promise<boolean> => {
      if (!selectedBot) return false;
      setSending(true);
      setSendError(null);
      const ts = Date.now();
      setPendingUser({ text, ts });
      stickToBottomRef.current = true;
      try {
        const result = await botRun(selectedBot.id, text);
        setBots((previous) =>
          previous.map((bot) =>
            bot.id === selectedBot.id
              ? { ...bot, thread_id: result.thread_id, last_run_at_ms: ts }
              : bot,
          ),
        );
        setAwaiting(true);
        window.dispatchEvent(new Event('haru:bots-changed'));
        return true;
      } catch (cause) {
        setPendingUser(null);
        setSendError(cause instanceof Error ? cause.message : String(cause));
        return false;
      } finally {
        setSending(false);
      }
    },
    [selectedBot],
  );

  const enqueueMessage = useCallback((text: string) => {
    const id = `queued-${Date.now()}-${Math.random().toString(36).slice(2, 7)}`;
    setQueuedMessages((previous) => [...previous, { id, text }]);
    setDraftMessage('');
    setSendError(null);
    stickToBottomRef.current = true;
  }, []);

  const removeQueuedMessage = useCallback((id: string) => {
    setQueuedMessages((previous) => previous.filter((item) => item.id !== id));
  }, []);

  const send = async () => {
    const text = draftMessage.trim();
    if (!text || !selectedBot) return;
    if (runActive) {
      enqueueMessage(text);
      return;
    }
    setDraftMessage('');
    const ok = await startRun(text);
    if (!ok) setDraftMessage(text);
  };

  // Queued follow-ups start automatically once the active run settles, one at
  // a time, so the crew member finishes its current turn before the next.
  useEffect(() => {
    if (runActive || sending || !selectedBot || queuedMessages.length === 0) return;
    const [next, ...rest] = queuedMessages;
    setQueuedMessages(rest);
    void startRun(next.text).then((ok) => {
      if (!ok) {
        setDraftMessage((current) => current || next.text);
      }
    });
  }, [queuedMessages, runActive, selectedBot, sending, startRun]);

  const cancelRun = async () => {
    if (!activeTask || cancelling) return;
    setCancelling(true);
    setSendError(null);
    try {
      await botCancelTask(activeTask.id);
      setAwaiting(false);
      if (selectedBotId) {
        const list = await botTasks(selectedBotId).catch(() => []);
        setTasks(Array.isArray(list) ? list : []);
      }
      await loadThread(selectedBotDir, selectedBotThreadId);
      await loadBots();
      await refreshConversations().catch(() => {});
    } catch (cause) {
      setSendError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setCancelling(false);
    }
  };

  const retryRun = async (task: BotTask) => {
    if (!selectedBot || retrying || runActive) return;
    setRetrying(true);
    setSendError(null);
    const ts = Date.now();
    setPendingUser({ text: task.prompt, ts });
    stickToBottomRef.current = true;
    try {
      const result = await botRetryTask(task.id);
      setBots((previous) =>
        previous.map((bot) =>
          bot.id === selectedBot.id
            ? { ...bot, thread_id: result.thread_id, last_run_at_ms: ts }
            : bot,
        ),
      );
      setAwaiting(true);
      window.dispatchEvent(new Event('haru:bots-changed'));
    } catch (cause) {
      setPendingUser(null);
      setSendError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setRetrying(false);
    }
  };

  const onComposerKeyDown = (event: ReactKeyboardEvent<HTMLTextAreaElement>) => {
    if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      void send();
    }
  };

  const newBot = () => window.dispatchEvent(new Event('haru:new-bot'));

  const applyUpdatedBot = (updated: BotProfile, notice: string) => {
    setBots((previous) => previous.map((bot) => (bot.id === updated.id ? updated : bot)));
    setDraft(draftFromBot(updated));
    draftBotIdRef.current = updated.id;
    setPanelNotice(notice);
    window.dispatchEvent(new Event('haru:bots-changed'));
  };

  const saveDraft = async () => {
    if (!selectedBot || !draft || saving) return;
    setSaving(true);
    setPanelError(null);
    setPanelNotice(null);
    try {
      const updated = await botUpdate(selectedBot.id, {
        name: draft.name.trim() || selectedBot.name,
        kind: draft.kind.trim() || 'general',
        persona: draft.persona.trim(),
        dir: draft.dir.trim() || selectedBot.dir,
        provider: draft.provider || null,
        model: draft.model || null,
        effort: draft.provider ? draft.effort.trim() || null : null,
        variant: draft.provider ? draft.variant.trim() || null : null,
        fallback_models: draft.fallback_models,
        permission_level: draft.permission_level,
        memory_enabled: draft.memory_enabled,
        memory_notes: draft.memory_notes,
        allowed_tools: parseToolList(draft.allowed_tools),
        denied_tools: parseToolList(draft.denied_tools),
      });
      applyUpdatedBot(updated, 'Crew member saved.');
    } catch (cause) {
      setPanelError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const saveModel = async (selection: CrewModelSelection) => {
    if (!selectedBot || saving) return;
    const { provider, model } = selection;
    const effort = provider ? selection.effort : null;
    const variant = provider ? selection.variant : null;
    const previous = {
      provider: selectedBot.provider ?? '',
      model: selectedBot.model ?? '',
      effort: selectedBot.effort ?? '',
      variant: selectedBot.variant ?? '',
    };
    setDraft((prev) =>
      prev
        ? {
            ...prev,
            provider: provider ?? '',
            model: model ?? '',
            effort: effort ?? '',
            variant: variant ?? '',
          }
        : prev,
    );
    setSaving(true);
    setPanelError(null);
    setPanelNotice(null);
    try {
      const updated = await botUpdate(selectedBot.id, {
        provider,
        model,
        effort,
        variant,
      });
      setBots((previousBots) =>
        previousBots.map((bot) => (bot.id === updated.id ? updated : bot)),
      );
      setPanelNotice(provider ? 'Model updated.' : 'Model set to default.');
      window.dispatchEvent(new Event('haru:bots-changed'));
    } catch (cause) {
      setDraft((prev) => (prev ? { ...prev, ...previous } : prev));
      setPanelError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const updateBotAvatar = async (botId: string, choice: string) => {
    if (saving) return;
    const previous = bots.find((bot) => bot.id === botId)?.avatar;
    setBots((previousBots) =>
      previousBots.map((bot) => (bot.id === botId ? { ...bot, avatar: choice } : bot)),
    );
    setSaving(true);
    setPanelError(null);
    setPanelNotice(null);
    try {
      const updated = await botUpdate(botId, { avatar: choice });
      setBots((previousBots) =>
        previousBots.map((bot) => (bot.id === updated.id ? updated : bot)),
      );
      setPanelNotice('Avatar updated.');
      window.dispatchEvent(new Event('haru:bots-changed'));
    } catch (cause) {
      if (previous) {
        setBots((previousBots) =>
          previousBots.map((bot) => (bot.id === botId ? { ...bot, avatar: previous } : bot)),
        );
      }
      setPanelError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const saveThreadModel = async (selection: CrewModelSelection) => {
    if (!selectedBot || !selectedBot.thread_id || saving) return;
    setSaving(true);
    setPanelError(null);
    setPanelNotice(null);
    try {
      const input = selection.provider
        ? {
            provider: selection.provider,
            model: selection.model,
            effort: selection.effort,
            variant: selection.variant,
          }
        : null;
      const row = await botSetThreadModel(selectedBot.id, selectedBot.thread_id, input);
      setThreadModel(row);
      setPanelNotice(input ? 'Thread model updated.' : 'Thread now follows the crew model.');
    } catch (cause) {
      setPanelError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const saveFallbackModels = async (next: BotFallbackModel[]) => {
    if (!selectedBot || saving) return;
    const previous = selectedBot.fallback_models ?? [];
    setDraft((prev) => (prev ? { ...prev, fallback_models: next } : prev));
    setSaving(true);
    setPanelError(null);
    setPanelNotice(null);
    try {
      const updated = await botUpdate(selectedBot.id, { fallback_models: next });
      setBots((previousBots) =>
        previousBots.map((bot) => (bot.id === updated.id ? updated : bot)),
      );
      setPanelNotice('Backup models updated.');
      window.dispatchEvent(new Event('haru:bots-changed'));
    } catch (cause) {
      setDraft((prev) => (prev ? { ...prev, fallback_models: previous } : prev));
      setPanelError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const duplicateBot = async () => {
    if (!selectedBot || !draft || saving) return;
    setSaving(true);
    setPanelError(null);
    setPanelNotice(null);
    try {
      const base = `${draft.name.trim() || selectedBot.name} copy`;
      let name = base;
      let index = 2;
      while (bots.some((bot) => bot.name.toLowerCase() === name.toLowerCase())) {
        name = `${base} ${index}`;
        index += 1;
      }
      const created = await botCreate({
        name,
        persona: draft.persona.trim(),
        kind: draft.kind.trim() || 'general',
        provider: draft.provider || null,
        model: draft.model || null,
        effort: draft.provider ? draft.effort.trim() || null : null,
        variant: draft.provider ? draft.variant.trim() || null : null,
        fallback_models: draft.fallback_models,
        dir: draft.dir.trim() || selectedBot.dir,
        max_turns: selectedBot.max_turns,
        avatar: selectedBot.avatar,
        memory_enabled: draft.memory_enabled,
        memory_notes: draft.memory_notes,
        permission_level: draft.permission_level,
        allowed_tools: parseToolList(draft.allowed_tools),
        denied_tools: parseToolList(draft.denied_tools),
      });
      setBots((previous) => [created, ...previous]);
      setSelectedId(created.id);
      setCrewBotId(created.id);
      draftBotIdRef.current = created.id;
      setDraft(draftFromBot(created));
      setPanelNotice(`Duplicated as ${created.name}.`);
      window.dispatchEvent(new Event('haru:bots-changed'));
    } catch (cause) {
      setPanelError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const deleteBot = async () => {
    if (!selectedBot || saving) return;
    if (!window.confirm(`Delete crew member '${selectedBot.name}'? This cannot be undone.`)) {
      return;
    }
    setSaving(true);
    setPanelError(null);
    setPanelNotice(null);
    try {
      await botDelete(selectedBot.id);
      const remaining = bots.filter((bot) => bot.id !== selectedBot.id);
      setBots(remaining);
      if (remaining[0]) {
        setSelectedId(remaining[0].id);
        setCrewBotId(remaining[0].id);
      } else {
        setSelectedId(null);
      }
      draftBotIdRef.current = null;
      setPanelNotice('Crew member deleted.');
      window.dispatchEvent(new Event('haru:bots-changed'));
    } catch (cause) {
      setPanelError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSaving(false);
    }
  };

  const renderedMessages = useMemo(() => {
    const rows: Array<
      | { kind: 'day'; key: string; label: string }
      | { kind: 'message'; key: string; message: BotMessage }
    > = [];
    let previousDay = 0;
    for (const message of displayedMessages) {
      const day = startOfDay(message.ts);
      if (day && day !== previousDay) {
        previousDay = day;
        rows.push({ kind: 'day', key: `day-${day}`, label: dayLabel(message.ts) });
      }
      rows.push({ kind: 'message', key: message.key, message });
    }
    return rows;
  }, [displayedMessages]);

  const running = Boolean(
    selectedBot?.thread_id && runningThreadIds?.has(selectedBot.thread_id),
  );

  const localUsage = useMemo(() => {
    let tokens = 0;
    let cost = 0;
    for (const task of tasks) {
      tokens += (task.prompt_tokens ?? 0) + (task.completion_tokens ?? 0);
      cost += task.cost_usd ?? 0;
    }
    return { tokens, cost };
  }, [tasks]);

  if (!loading && bots.length === 0 && visibleRooms.length === 0) {
    return (
      <div className="haw-bots-root" ref={rootRef}>
        <div className="haw-bots-empty-state">
          <span className="haw-bots-empty-icon" aria-hidden="true">
            <PhosphorIcon icon={RobotIcon} size={28} strokeWidth={1.5} color="currentColor" />
          </span>
          <h2>No crew members yet</h2>
          <p>Create a crew member and start texting it here.</p>
          <button type="button" className="haw-bots-btn primary" onClick={newBot}>
            <PhosphorIcon icon={PlusIcon} size={14} strokeWidth={2} color="currentColor" />
            New crew member
          </button>
        </div>
      </div>
    );
  }

  return (
    <div className="haw-bots-root" ref={rootRef} data-panel-open={panelOpen || undefined}>
      <aside className="haw-bots-list-pane" aria-label="Crew">
        <header className="haw-bots-list-head">
          <div className="haw-bots-list-title-row">
            <div>
              <span className="haw-bots-eyebrow">Workspace</span>
              <h2 className="haw-bots-list-title">Crew</h2>
            </div>
            <div className="haw-bots-list-actions">
              <button
                type="button"
                className="haw-bots-icon-btn"
                aria-label="New crew member"
                title="New crew member"
                onClick={newBot}
              >
                <PhosphorIcon icon={PlusIcon} size={16} strokeWidth={2} color="currentColor" />
              </button>
            </div>
          </div>
          <label className="haw-bots-search">
            <PhosphorIcon icon={MagnifyingGlassIcon} size={14} strokeWidth={1.8} color="currentColor" />
            <input
              type="search"
              aria-label="Search crew"
              placeholder="Search crew"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
            />
          </label>
        </header>
        <div className="haw-bots-list-scroll">
          {visibleRooms.length > 0 ? (
            <section className="haw-bots-rooms" aria-label="Rooms">
              <div className="haw-bots-rooms-head">
                <span>Rooms</span>
                <small>{visibleRooms.length}</small>
              </div>
              <ul className="haw-bots-rooms-list" role="list">
                {visibleRooms.map((room) => {
                  const active = openRoomId === room.id;
                  const memberIds = (room.member_bot_ids ?? []).filter(
                    (id) => id && id.trim().toLowerCase() !== 'user',
                  );
                  const memberProfiles = memberIds.map((id) => bots.find((bot) => bot.id === id));
                  return (
                    <li key={room.id}>
                      <button
                        type="button"
                        className={`haw-bots-room${active ? ' is-selected' : ''}`}
                        aria-current={active ? 'true' : undefined}
                        aria-label={`${room.name || 'Untitled room'}${
                          memberIds.length ? `, ${memberIds.length} agents` : ''
                        }`}
                        onClick={() => openRoomChat(room.id)}
                      >
                        <span className="haw-bots-room-avatars" aria-hidden="true">
                          {memberIds.slice(0, 3).map((id, index) => (
                            <span key={id} className="haw-bots-room-avatar">
                              <BotAvatar id={id} avatar={memberProfiles[index]?.avatar} size={18} />
                            </span>
                          ))}
                          {memberIds.length > 3 ? (
                            <span className="haw-bots-room-avatar-more">+{memberIds.length - 3}</span>
                          ) : null}
                          {memberIds.length === 0 ? (
                            <span className="haw-bots-room-avatar-empty" aria-hidden="true">#</span>
                          ) : null}
                        </span>
                        <span className="haw-bots-room-copy">
                          <span className="haw-bots-room-name">{room.name || 'Untitled room'}</span>
                          <span className="haw-bots-room-sub">
                            {room.latest_update?.trim() || room.objective?.trim() || 'Room chat'}
                          </span>
                        </span>
                      </button>
                    </li>
                  );
                })}
              </ul>
            </section>
          ) : null}
          {bots.length > 0 ? (
            <div className="haw-bots-rooms-head haw-bots-rooms-head--agents">
              <span>Agents</span>
              <small>{filteredBots.length}</small>
            </div>
          ) : null}
          {loading && bots.length === 0 ? (
            <div className="haw-bots-list-skeletons" role="status" aria-label="Loading crew">
              <span />
              <span />
              <span />
            </div>
          ) : filteredBots.length === 0 ? (
            <p className="haw-bots-list-empty">No crew matches “{query.trim()}”.</p>
          ) : (
            <ul className="haw-bots-list" role="list">
              {filteredBots.map((bot) => {
                const active = selectedBot?.id === bot.id;
                const botRunning =
                  Boolean(bot.thread_id && runningThreadIds?.has(bot.thread_id)) ||
                  (active && runActive);
                const preview = active && runActive
                  ? runActivity
                  : bot.persona?.trim() ||
                    (bot.enabled ? botModelLabel(bot) : 'Disabled');
                return (
                  <li key={bot.id}>
                    <div className={`haw-bots-row${active ? ' is-selected' : ''}`}>
                      <span className="haw-bots-row-avatar">
                        <BotAvatar
                          id={bot.id}
                          avatar={bot.avatar}
                          running={botRunning}
                          size={46}
                          editName={bot.name}
                          onChange={(choice) => {
                            void updateBotAvatar(bot.id, choice);
                          }}
                        />
                        {botRunning && <span className="haw-bots-online-dot" aria-hidden="true" />}
                      </span>
                      <button
                        type="button"
                        className="haw-bots-row-main"
                        aria-current={active ? 'true' : undefined}
                        aria-label={`${bot.name}${botRunning ? ', running' : ''}`}
                        onClick={() => selectBot(bot)}
                      >
                        <span className="haw-bots-row-copy">
                          <span className="haw-bots-row-top">
                            <span className="haw-bots-row-name">{bot.name}</span>
                            <span className="haw-bots-row-time">
                              {botRunning ? 'now' : listTimeLabel(bot.last_run_at_ms)}
                            </span>
                          </span>
                          <span className="haw-bots-row-sub">{preview}</span>
                        </span>
                      </button>
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      </aside>

      <main className={`haw-bots-chat${openRoomId ? ' haw-bots-chat--room' : ''}`}>
        {openRoomId ? (
          <RoomsWorkspace
            projectDir={currentProjectPath ?? lastProjectPath ?? null}
            initialRoomId={openRoomId}
            projects={projects}
            lastProjectPath={lastProjectPath}
            onRoomSelected={(roomId) => {
              setOpenRoomId(roomId);
              if (!roomId) setCrewBotId(null);
            }}
            onOpenArtifacts={() => useAgentWindowStore.getState().setView('prototype')}
          />
        ) : !selectedBot ? (
          <div className="haw-bots-empty-state" role="status">
            <p>Select a crew member to start texting.</p>
          </div>
        ) : (
          <>
            <header className="haw-bots-chat-head">
              <div className="haw-bots-chat-identity">
                <BotAvatar
                  id={selectedBot.id}
                  avatar={selectedBot.avatar}
                  running={running || runActive}
                  size={44}
                />
                <div className="haw-bots-chat-name">
                  <h1>{selectedBot.name}</h1>
                  <span>{selectedBot.persona?.trim() || botModelLabel(selectedBot)}</span>
                </div>
              </div>
              <div className="haw-bots-chat-actions">
                <button
                  type="button"
                  className="haw-bots-icon-btn"
                  aria-label={panelOpen ? 'Close crew panel' : 'Open crew panel'}
                  aria-pressed={panelOpen}
                  title={panelOpen ? 'Close crew panel' : 'Open crew panel'}
                  onClick={() => setPanelOpen((open) => !open)}
                >
                  <PhosphorIcon icon={SidebarSimpleIcon} size={18} strokeWidth={1.8} color="currentColor" />
                </button>
              </div>
            </header>

            <div
              className="haw-bots-thread"
              ref={threadRef}
              onScroll={() => {
                const thread = threadRef.current;
                if (!thread) return;
                stickToBottomRef.current =
                  thread.scrollHeight - thread.scrollTop - thread.clientHeight <= 80;
              }}
            >
              {threadLoading && displayedMessages.length === 0 && !runActive ? (
                <div className="haw-bots-thread-status" role="status">
                  <ProgressDots size={4} gap={3} />
                  <span>Loading messages…</span>
                </div>
              ) : renderedMessages.length === 0 && !runActive ? (
                <div className="haw-bots-chat-empty">
                  <span className="haw-bots-chat-empty-icon" aria-hidden="true">
                    <PhosphorIcon icon={ChatCircleDotsIcon} size={26} strokeWidth={1.5} color="currentColor" />
                  </span>
                  <strong>Start a conversation with {selectedBot.name}</strong>
                  <span>Send a message and it will reply right here.</span>
                </div>
              ) : (
                <ol className="haw-bots-messages" aria-label={`Messages with ${selectedBot.name}`}>
                  {renderedMessages.map((entry) => {
                    if (entry.kind === 'day') {
                      return (
                        <li key={entry.key} className="haw-bots-day" aria-label={entry.label}>
                          <span>{entry.label}</span>
                        </li>
                      );
                    }
                    const { message } = entry;
                    const own = message.role === 'user';
                    const system = message.role === 'system';
                    if (system) {
                      return (
                        <li key={entry.key} className="haw-bots-system">
                          {message.content}
                        </li>
                      );
                    }
                    return (
                      <motion.li
                        key={entry.key}
                        className={`haw-bots-message${own ? ' is-own' : ''}`}
                        initial={reduceMotion ? false : { opacity: 0, y: 6 }}
                        animate={{ opacity: 1, y: 0 }}
                        transition={{ duration: 0.18, ease: EASE }}
                      >
                        {!own && (
                          <span className="haw-bots-message-avatar" aria-hidden="true">
                            <BotAvatar id={selectedBot.id} avatar={selectedBot.avatar} size={34} />
                          </span>
                        )}
                        <div className="haw-bots-message-stack">
                          <div className="haw-bots-message-meta">
                            <span className="haw-bots-message-author">
                              {own ? 'You' : selectedBot.name}
                            </span>
                            {clockLabel(message.ts) && (
                              <time dateTime={new Date(message.ts).toISOString()}>
                                {clockLabel(message.ts)}
                              </time>
                            )}
                          </div>
                          <div
                            className={`haw-bots-bubble${own ? '' : ' haw-bots-bubble-markdown'}`}
                          >
                            {own ? (
                              message.content
                            ) : (
                              <Markdown
                                variant="chat"
                                baseDir={selectedBot.dir}
                                sources={citationSourcesFromMarkdown(message.content)}
                              >
                                {message.content}
                              </Markdown>
                            )}
                          </div>
                          {!own &&
                            message.sessionId &&
                            lastAssistantKeyBySession.get(message.sessionId) === message.key &&
                            (artifactsBySession.get(message.sessionId) ?? []).length > 0 && (
                              <div className="haw-bots-message-artifacts">
                                {(artifactsBySession.get(message.sessionId) ?? []).map((artifact) => (
                                  <button
                                    key={artifact.id}
                                    type="button"
                                    className="haw-bots-artifact-opener"
                                    aria-label={`Open artifact ${artifact.title}`}
                                    onClick={() => openArtifact(artifact.id)}
                                  >
                                    <span className="haw-bots-artifact-opener-icon" aria-hidden="true">
                                      <PhosphorIcon
                                        icon={FileTextIcon}
                                        size={14}
                                        strokeWidth={1.7}
                                        color="currentColor"
                                      />
                                    </span>
                                    <span className="haw-bots-artifact-opener-copy">
                                      <span className="haw-bots-artifact-opener-label">
                                        Artifact · {artifact.type}
                                      </span>
                                      <span className="haw-bots-artifact-opener-title">
                                        {artifact.title}
                                      </span>
                                    </span>
                                    <span className="haw-bots-artifact-opener-action">
                                      Open
                                      <PhosphorIcon
                                        icon={ArrowRightIcon}
                                        size={12}
                                        strokeWidth={1.8}
                                        color="currentColor"
                                      />
                                    </span>
                                  </button>
                                ))}
                              </div>
                            )}
                        </div>
                      </motion.li>
                    );
                  })}
                  {runActive && (
                    <li
                      className="haw-bots-message haw-bots-typing"
                      role="status"
                      aria-live="polite"
                      aria-label={`${selectedBot.name}: ${runActivity}`}
                    >
                      <span className="haw-bots-message-avatar" aria-hidden="true">
                        <BotAvatar id={selectedBot.id} avatar={selectedBot.avatar} running size={34} />
                      </span>
                      <div className="haw-bots-message-stack">
                        <div className="haw-bots-message-meta">
                          <span className="haw-bots-message-author">{selectedBot.name}</span>
                          {runMeta && <span>{runMeta}</span>}
                        </div>
                        <div className="haw-bots-bubble haw-bots-bubble-typing">
                          <ProgressDots size={3} gap={2} />
                          <span className="haw-bots-typing-activity">{runActivity}</span>
                          {activeTask && (
                            <button
                              type="button"
                              className="haw-bots-stop-btn"
                              onClick={() => void cancelRun()}
                              disabled={cancelling}
                            >
                              {cancelling ? 'Stopping…' : 'Stop'}
                            </button>
                          )}
                        </div>
                      </div>
                    </li>
                  )}
                </ol>
              )}
              {!runActive && latestTask && FAILED_TASK.has((latestTask.status ?? '').toLowerCase()) && (
                <div className="haw-bots-run-error" role="alert">
                  <PhosphorIcon icon={WarningCircleIcon} size={15} strokeWidth={1.8} color="currentColor" />
                  <div className="haw-bots-run-error-copy">
                    <strong>Run {taskStatusLabel(latestTask.status)}</strong>
                    {latestTask.error && <span>{latestTask.error}</span>}
                  </div>
                  <button
                    type="button"
                    className="haw-bots-retry-btn"
                    onClick={() => void retryRun(latestTask)}
                    disabled={retrying}
                  >
                    {retrying ? 'Retrying…' : 'Retry'}
                  </button>
                </div>
              )}
              {threadError && (
                <p className="haw-bots-inline-error" role="alert">
                  <PhosphorIcon icon={WarningCircleIcon} size={14} strokeWidth={1.8} color="currentColor" />
                  {threadError}
                </p>
              )}
            </div>

            <footer className="haw-bots-composer-wrap">
              {sendError && (
                <p className="haw-bots-inline-error" role="alert">
                  <PhosphorIcon icon={WarningCircleIcon} size={14} strokeWidth={1.8} color="currentColor" />
                  {sendError}
                </p>
              )}
              {queuedMessages.length > 0 && (
                <div
                  className="haw-bots-queue"
                  aria-label="Queued messages"
                  title="Sends automatically when the current run finishes"
                >
                  <Queue>
                    <QueueSection
                      label="queued"
                      count={queuedMessages.length}
                      defaultOpen={queuedMessages.length <= 3}
                    >
                      <QueueList>
                        {queuedMessages.map((item) => (
                          <QueueItem
                            key={item.id}
                            title={item.text}
                            actions={
                              <button
                                type="button"
                                className="haru-queue-cancel"
                                title="Remove queued follow-up"
                                aria-label={`Remove queued message ${item.text}`}
                                onClick={() => removeQueuedMessage(item.id)}
                              >
                                <PhosphorIcon
                                  icon={XIcon}
                                  size={12}
                                  strokeWidth={2}
                                  color="currentColor"
                                />
                              </button>
                            }
                          >
                            {item.text}
                          </QueueItem>
                        ))}
                      </QueueList>
                    </QueueSection>
                  </Queue>
                </div>
              )}
              <div className={`haw-bots-composer${runActive ? ' is-working' : ''}`}>
                <div className="haw-bots-composer-row">
                  <textarea
                    ref={inputRef}
                    className="haw-bots-composer-input"
                    aria-label={`Message ${selectedBot.name}`}
                    placeholder={
                      runActive
                        ? 'Add follow-up, / for commands, @ for context…'
                        : `Message ${selectedBot.name}…`
                    }
                    rows={1}
                    value={draftMessage}
                    onChange={(event) => setDraftMessage(event.target.value)}
                    onKeyDown={onComposerKeyDown}
                  />
                  <button
                    type="button"
                    className="haw-bots-send"
                    aria-label={runActive ? 'Queue message' : 'Send message'}
                    title={runActive ? 'Queue message' : 'Send message'}
                    disabled={!draftMessage.trim()}
                    onClick={() => void send()}
                  >
                    <PhosphorIcon icon={PaperPlaneRightIcon} size={15} strokeWidth={1.9} color="currentColor" />
                  </button>
                </div>
              </div>
              <div className="haw-bots-composer-meta">
                <span>{botModelLabel(selectedBot)}</span>
                <span>{baseName(selectedBot.dir)}</span>
              </div>
            </footer>
          </>
        )}
        {!openRoomId && artifactDrawerId && (
          <>
            <div
              className={`haw-bots-artifact-backdrop${artifactClosing ? ' is-closing' : ''}`}
              aria-hidden="true"
              onClick={closeArtifact}
            />
            <aside
              className={`haw-bots-artifact-drawer${artifactClosing ? ' is-closing' : ''}`}
              aria-label="Artifact preview"
            >
              <Suspense
                fallback={
                  <div className="haw-bots-artifact-loading" role="status">
                    <ProgressDots size={4} gap={3} />
                    <span>Loading artifact…</span>
                  </div>
                }
              >
                <ArtifactWorkspace
                  projectDir={selectedBotDir || null}
                  initialArtifactId={artifactDrawerId}
                  focusMode
                  onCloseDetail={closeArtifact}
                />
              </Suspense>
            </aside>
          </>
        )}
      </main>

      {!openRoomId && panelOpen && selectedBot && draft && (
        <aside className="haw-bots-detail-pane" aria-label={`${selectedBot.name} details`}>
          <div className="haw-bots-panel-head">
            <BotAvatar
              id={selectedBot.id}
              avatar={selectedBot.avatar}
              running={running || runActive}
              size={54}
              editName={selectedBot.name}
              onChange={(choice) => {
                void updateBotAvatar(selectedBot.id, choice);
              }}
            />
            <h3>{selectedBot.name}</h3>
            <span className="haw-bots-detail-role">
              {selectedBot.kind || 'general'}
              {selectedBot.enabled ? '' : ' · off'}
            </span>
          </div>

          <div className="haw-bots-panel-tabs" role="tablist" aria-label="Crew member settings">
            {([
              ['details', 'Details'],
              ['advanced', 'Advanced'],
              ['usage', 'Usage'],
            ] as const).map(([id, label]) => (
              <button
                key={id}
                type="button"
                role="tab"
                aria-selected={panelTab === id}
                className="haw-bots-panel-tab"
                data-active={panelTab === id || undefined}
                onClick={() => setPanelTab(id)}
              >
                {label}
              </button>
            ))}
          </div>

          {panelNotice && (
            <p className="haw-bots-panel-notice" role="status">
              {panelNotice}
            </p>
          )}
          {panelError && (
            <p className="haw-bots-panel-error" role="alert">
              <PhosphorIcon icon={WarningCircleIcon} size={13} strokeWidth={1.8} color="currentColor" />
              {panelError}
            </p>
          )}

          {panelTab === 'details' && (
            <div className="haw-bots-panel-body">
              <section className="haw-bots-panel-card" aria-label="Model">
                <CrewModelPicker
                  provider={selectedBot.provider}
                  model={selectedBot.model}
                  effort={selectedBot.effort ?? null}
                  variant={selectedBot.variant ?? null}
                  disabled={saving}
                  onSelect={(selection) => {
                    void saveModel(selection);
                  }}
                />
                <p className="haw-bots-panel-hint">
                  {selectedBot.provider
                    ? `${selectedBot.name} runs on this model by default.`
                    : 'Uses your default model from Settings → Providers.'}
                </p>

                <label className="haw-bots-field">
                  <span>Variant (optional)</span>
                  <input
                    className="haw-bots-input"
                    aria-label="Crew model variant"
                    placeholder="Provider default"
                    value={draft.variant}
                    onChange={(event) =>
                      setDraft((prev) =>
                        prev ? { ...prev, variant: event.target.value } : prev,
                      )
                    }
                  />
                </label>

                {selectedBot.thread_id ? (
                  <div className="haw-bots-model-subcard" aria-label="This thread">
                    <div className="haw-bots-model-subhead">
                      <span>This thread</span>
                      <small>
                        {threadModel ? 'Pinned to this thread only' : 'Follows the crew model'}
                      </small>
                    </div>
                    <CrewModelPicker
                      provider={threadModel?.provider ?? null}
                      model={threadModel?.model ?? null}
                      effort={threadModel?.effort ?? null}
                      variant={threadModel?.variant ?? null}
                      disabled={saving}
                      label="Thread model"
                      defaultLabel="Use crew model"
                      defaultHint={`Follows ${selectedBot.name}'s model`}
                      onSelect={(selection) => {
                        void saveThreadModel(selection);
                      }}
                    />
                  </div>
                ) : (
                  <p className="haw-bots-panel-hint">
                    Send a message to create this crew member&apos;s thread, then you can pin a
                    model for that thread only.
                  </p>
                )}

                <div className="haw-bots-model-subcard" aria-label="Backup models">
                  <div className="haw-bots-model-subhead">
                    <span>Backup models</span>
                    <small>{draft.fallback_models.length}/5</small>
                  </div>
                  {draft.fallback_models.length === 0 ? (
                    <p className="haw-bots-panel-hint">
                      Used in order if the primary model fails.
                    </p>
                  ) : (
                    <ol className="haw-bots-backup-list">
                      {draft.fallback_models.map((backup, index) => (
                        <li key={`${backup.provider}:${backup.model}`} className="haw-bots-backup-row">
                          <span className="haw-bots-backup-index">{index + 1}</span>
                          <span className="haw-bots-backup-copy" title={`${backup.provider} · ${backup.model}`}>
                            <strong>{backup.model}</strong>
                            <small>{backup.provider}</small>
                          </span>
                          <button
                            type="button"
                            className="haw-bots-backup-btn"
                            aria-label={`Move ${backup.model} up`}
                            disabled={saving || index === 0}
                            onClick={() => {
                              const next = [...draft.fallback_models];
                              [next[index - 1], next[index]] = [next[index], next[index - 1]];
                              void saveFallbackModels(next);
                            }}
                          >
                            <PhosphorIcon icon={CaretUpIcon} size={11} strokeWidth={2} color="currentColor" />
                          </button>
                          <button
                            type="button"
                            className="haw-bots-backup-btn"
                            aria-label={`Move ${backup.model} down`}
                            disabled={saving || index === draft.fallback_models.length - 1}
                            onClick={() => {
                              const next = [...draft.fallback_models];
                              [next[index], next[index + 1]] = [next[index + 1], next[index]];
                              void saveFallbackModels(next);
                            }}
                          >
                            <PhosphorIcon icon={CaretDownIcon} size={11} strokeWidth={2} color="currentColor" />
                          </button>
                          <button
                            type="button"
                            className="haw-bots-backup-btn danger"
                            aria-label={`Remove ${backup.model}`}
                            disabled={saving}
                            onClick={() =>
                              void saveFallbackModels(
                                draft.fallback_models.filter((_, itemIndex) => itemIndex !== index),
                              )
                            }
                          >
                            <PhosphorIcon icon={XIcon} size={11} strokeWidth={2} color="currentColor" />
                          </button>
                        </li>
                      ))}
                    </ol>
                  )}
                  {draft.fallback_models.length < 5 && (
                    <CrewModelPicker
                      provider={null}
                      model={null}
                      disabled={saving}
                      allowDefault={false}
                      label="Add backup"
                      defaultLabel="Choose backup"
                      onSelect={(selection) => {
                        if (!selection.provider || !selection.model) return;
                        const exists = draft.fallback_models.some(
                          (item) =>
                            item.provider === selection.provider &&
                            item.model === selection.model,
                        );
                        if (exists) return;
                        void saveFallbackModels([
                          ...draft.fallback_models,
                          { provider: selection.provider, model: selection.model },
                        ]);
                      }}
                    />
                  )}
                </div>
              </section>

              <section className="haw-bots-panel-card" aria-label="Profile">
                <h4>Profile</h4>
                <label className="haw-bots-field">
                  <span>Name</span>
                  <input
                    className="haw-bots-input"
                    aria-label="Crew name"
                    value={draft.name}
                    onChange={(event) =>
                      setDraft((prev) => (prev ? { ...prev, name: event.target.value } : prev))
                    }
                  />
                </label>
                <label className="haw-bots-field">
                  <span>Role</span>
                  <input
                    className="haw-bots-input"
                    aria-label="Crew role"
                    value={draft.kind}
                    onChange={(event) =>
                      setDraft((prev) => (prev ? { ...prev, kind: event.target.value } : prev))
                    }
                  />
                </label>
                <label className="haw-bots-field">
                  <span>Instructions</span>
                  <textarea
                    className="haw-bots-textarea"
                    aria-label="Crew instructions"
                    rows={4}
                    value={draft.persona}
                    onChange={(event) =>
                      setDraft((prev) => (prev ? { ...prev, persona: event.target.value } : prev))
                    }
                  />
                </label>
                <label className="haw-bots-field">
                  <span>Working folder</span>
                  <input
                    className="haw-bots-input"
                    aria-label="Crew working folder"
                    value={draft.dir}
                    onChange={(event) =>
                      setDraft((prev) => (prev ? { ...prev, dir: event.target.value } : prev))
                    }
                  />
                </label>
              </section>

              <button
                type="button"
                className="haw-bots-btn primary haw-bots-save"
                disabled={saving}
                onClick={() => void saveDraft()}
              >
                <PhosphorIcon icon={FloppyDiskIcon} size={14} strokeWidth={1.8} color="currentColor" />
                {saving ? 'Saving…' : 'Save changes'}
              </button>
            </div>
          )}

          {panelTab === 'advanced' && (
            <div className="haw-bots-panel-body">
              <section className="haw-bots-panel-card" aria-label="Access">
                <h4>Access</h4>
                <label className="haw-bots-field">
                  <span>Permissions</span>
                  <select
                    className="haw-bots-select"
                    aria-label="Crew permission level"
                    value={draft.permission_level}
                    onChange={(event) =>
                      setDraft((prev) =>
                        prev
                          ? { ...prev, permission_level: event.target.value as BotPermissionLevel }
                          : prev,
                      )
                    }
                  >
                    {(['ask', 'edits', 'auto', 'full', 'custom'] as const).map((level) => (
                      <option key={level} value={level}>
                        {level}
                      </option>
                    ))}
                  </select>
                </label>
                <label className="haw-bots-field">
                  <span>Allowed tools</span>
                  <textarea
                    className="haw-bots-textarea"
                    aria-label="Crew allowed tools"
                    rows={2}
                    placeholder="One per line or comma separated"
                    value={draft.allowed_tools}
                    onChange={(event) =>
                      setDraft((prev) =>
                        prev ? { ...prev, allowed_tools: event.target.value } : prev,
                      )
                    }
                  />
                </label>
                <label className="haw-bots-field">
                  <span>Denied tools</span>
                  <textarea
                    className="haw-bots-textarea"
                    aria-label="Crew denied tools"
                    rows={2}
                    placeholder="Deny wins over allow"
                    value={draft.denied_tools}
                    onChange={(event) =>
                      setDraft((prev) =>
                        prev ? { ...prev, denied_tools: event.target.value } : prev,
                      )
                    }
                  />
                </label>
                <label className="haw-bots-check">
                  <input
                    type="checkbox"
                    aria-label="Crew memory enabled"
                    checked={draft.memory_enabled}
                    onChange={(event) =>
                      setDraft((prev) =>
                        prev ? { ...prev, memory_enabled: event.target.checked } : prev,
                      )
                    }
                  />
                  <span>Remember notes between runs</span>
                </label>
                <label className="haw-bots-field">
                  <span>Memory notes</span>
                  <textarea
                    className="haw-bots-textarea"
                    aria-label="Crew memory notes"
                    rows={3}
                    value={draft.memory_notes}
                    onChange={(event) =>
                      setDraft((prev) =>
                        prev ? { ...prev, memory_notes: event.target.value } : prev,
                      )
                    }
                  />
                </label>
                <button
                  type="button"
                  className="haw-bots-btn primary haw-bots-save"
                  disabled={saving}
                  onClick={() => void saveDraft()}
                >
                  <PhosphorIcon icon={FloppyDiskIcon} size={14} strokeWidth={1.8} color="currentColor" />
                  {saving ? 'Saving…' : 'Save changes'}
                </button>
              </section>

              <section className="haw-bots-panel-card" aria-label="Actions">
                <h4>Actions</h4>
                <div className="haw-bots-panel-actions">
                  <button type="button" className="haw-bots-panel-action" onClick={() => void duplicateBot()} disabled={saving}>
                    <PhosphorIcon icon={CopyIcon} size={14} strokeWidth={1.8} color="currentColor" />
                    Duplicate crew member
                  </button>
                  <button
                    type="button"
                    className="haw-bots-panel-action danger"
                    onClick={() => void deleteBot()}
                    disabled={saving}
                  >
                    <PhosphorIcon icon={TrashIcon} size={14} strokeWidth={1.8} color="currentColor" />
                    Delete crew member
                  </button>
                </div>
              </section>

              <section className="haw-bots-runs" aria-label="Recent runs">
                <div className="haw-bots-runs-head">
                  <h4>Recent runs</h4>
                  <span>{tasks.length}</span>
                </div>
                {tasks.length === 0 ? (
                  <p className="haw-bots-runs-empty">No runs yet. Send a message to start.</p>
                ) : (
                  <ol className="haw-bots-run-list">
                    {[...tasks]
                      .sort((a, b) => (b.created_at_ms ?? 0) - (a.created_at_ms ?? 0))
                      .slice(0, 8)
                      .map((task) => {
                        const status = (task.status || 'queued').toLowerCase();
                        const active = !TERMINAL.has(status);
                        return (
                          <li key={task.id} className="haw-bots-run-row" data-active={active || undefined}>
                            <span className="haw-bots-run-dot" aria-hidden="true" />
                            <span className="haw-bots-run-copy">
                              <strong>{task.prompt.trim() || 'Run'}</strong>
                              <small>
                                {taskStatusLabel(status)}
                                {task.created_at_ms ? ` · ${listTimeLabel(task.created_at_ms)}` : ''}
                              </small>
                            </span>
                          </li>
                        );
                      })}
                  </ol>
                )}
              </section>
            </div>
          )}

          {panelTab === 'usage' && (
            <div className="haw-bots-panel-body">
              <section className="haw-bots-panel-card" aria-label="Account usage">
                <div className="haw-bots-panel-card-head">
                  <h4>Account usage</h4>
                  <button
                    type="button"
                    className="haw-bots-link-btn"
                    onClick={() => void loadUsage()}
                    disabled={usageLoading}
                  >
                    {usageLoading ? 'Checking…' : 'Refresh'}
                  </button>
                </div>
                {usage?.available && usage.windows.length > 0 ? (
                  <div className="haw-bots-usage-list">
                    {usage.windows.map((window) => (
                      <div key={window.id} className="haw-bots-usage-row">
                        <div className="haw-bots-usage-head">
                          <span>{window.label}</span>
                          <strong>{Math.round(window.percent)}% used</strong>
                        </div>
                        <div className="haw-bots-usage-bar" aria-hidden="true">
                          <span style={{ width: `${Math.max(2, Math.min(100, window.percent))}%` }} />
                        </div>
                        <div className="haw-bots-usage-meta">
                          <span>{window.limited ? 'Limit reached' : resetLabel(window.resets_at_ms)}</span>
                          {window.resets_at_ms ? <span>{resetLabel(window.resets_at_ms)}</span> : null}
                        </div>
                      </div>
                    ))}
                  </div>
                ) : (
                  <p className="haw-bots-panel-hint">
                    {usage?.error || 'Sign in to an OpenCode account in Settings → Providers to see Go usage limits.'}
                  </p>
                )}
              </section>

              <section className="haw-bots-panel-card" aria-label="This crew member usage">
                <h4>This crew member</h4>
                <dl className="haw-bots-detail-facts">
                  <div>
                    <dt>Runs</dt>
                    <dd>{tasks.length}</dd>
                  </div>
                  <div>
                    <dt>Tokens</dt>
                    <dd>{localUsage.tokens.toLocaleString()}</dd>
                  </div>
                  <div>
                    <dt>Cost</dt>
                    <dd>${localUsage.cost.toFixed(4)}</dd>
                  </div>
                  <div>
                    <dt>Model</dt>
                    <dd>{botModelLabel(selectedBot)}</dd>
                  </div>
                </dl>
              </section>
            </div>
          )}
        </aside>
      )}
    </div>
  );
}
