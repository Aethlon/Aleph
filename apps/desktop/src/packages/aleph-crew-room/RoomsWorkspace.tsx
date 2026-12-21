import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { DoorOpenIcon, WarningCircleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import ProgressDots from '../../components/agentic/ProgressDots';
import { StateBlock } from '../ui/patterns/StateBlock';
import {
  roomCancel,
  roomComplete,
  roomCreate,
  roomDelegate,
  roomGet,
  roomList,
  type CrewRoom,
  type CrewRoomChange,
  type CrewRoomCreateInput,
  type CrewRoomDetail,
  type CrewRoomMember,
  type CrewRoomTask,
} from '../../lib/api/crewRooms';
import { crewRoomCreate } from '../../lib/api/crewCollab';
import { botList, type BotProfile } from '../../lib/api/bots';
import { listen } from '../../lib/transport';
import CreateRoomDialog from './CreateRoomDialog';
import RoomDetail from './RoomDetail';
import RoomSidebar from './RoomSidebar';
import {
  directRoomNameFor,
  errorMessage,
  filterRooms,
  hasPendingReply,
  shouldPollRoom,
  type RoomStatusFilter,
  type RoomTabId,
} from './roomModel';
import './rooms.css';

export interface RoomsWorkspaceProps {
  /** Nullable: rooms work without an open project. */
  projectDir?: string | null;
  /** Room selected from the rail before this workspace mounts. */
  initialRoomId?: string | null;
  /** Notify the host when the selected room changes. */
  onRoomSelected?: (roomId: string | null) => void;
  /** Open the Artifacts workspace from a room artifact link. */
  onOpenArtifacts?: () => void;
  /** Projects shown in the create-room dialog's project picker. */
  projects?: Array<{ name: string; path: string }>;
  /** Last opened project path, used as a default in the create-room dialog. */
  lastProjectPath?: string | null;
}

const POLL_INTERVAL_MS = 3000;

export default function RoomsWorkspace({
  projectDir = null,
  initialRoomId = null,
  onRoomSelected,
  onOpenArtifacts,
  projects = [],
  lastProjectPath = null,
}: RoomsWorkspaceProps) {
  const setOpenRoomId = useCallback(
    (roomId: string | null) => {
      onRoomSelected?.(roomId);
    },
    [onRoomSelected],
  );

  const [rooms, setRooms] = useState<CrewRoom[]>([]);
  const [listStatus, setListStatus] = useState<'loading' | 'ready' | 'error'>('loading');
  const [listError, setListError] = useState<string | null>(null);
  const [query, setQuery] = useState('');
  const [statusFilter, setStatusFilter] = useState<RoomStatusFilter>('All');

  const [selectedRoomId, setSelectedRoomId] = useState<string | null>(() => initialRoomId ?? null);
  const [detail, setDetail] = useState<CrewRoomDetail | null>(null);
  const [detailStatus, setDetailStatus] = useState<'idle' | 'loading' | 'ready' | 'error'>('idle');
  const [detailError, setDetailError] = useState<string | null>(null);
  const [activeTab, setActiveTab] = useState<RoomTabId>(initialRoomId ? 'conversation' : 'overview');

  const [createOpen, setCreateOpen] = useState(false);
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [actionNotice, setActionNotice] = useState<string | null>(null);
  const [botsById, setBotsById] = useState<Map<string, BotProfile>>(() => new Map());

  // Resolve member ids to their Crew profiles (avatar/name) for the room rows
  // and the room header. Best-effort: rooms still work when bot_list is absent.
  useEffect(() => {
    let alive = true;
    const loadBots = () => {
      Promise.resolve()
        .then(() => botList())
        .then((list) => {
          if (!alive) return;
          const rows = Array.isArray(list) ? list : [];
          setBotsById(new Map(rows.map((bot) => [bot.id, bot])));
        })
        .catch(() => {
          /* keep the last good map */
        });
    };
    loadBots();
    window.addEventListener('haru:bots-changed', loadBots);
    return () => {
      alive = false;
      window.removeEventListener('haru:bots-changed', loadBots);
    };
  }, []);

  const listSeq = useRef(0);
  const detailSeq = useRef(0);
  const skipDetailLoadRef = useRef<string | null>(null);
  const selectedRef = useRef<string | null>(null);
  const refreshQueuedRef = useRef(false);
  selectedRef.current = selectedRoomId;

  useEffect(() => {
    if (!initialRoomId) return;
    if (initialRoomId === selectedRef.current) return;
    setSelectedRoomId(initialRoomId);
  }, [initialRoomId]);

  const applyDetail = useCallback((next: CrewRoomDetail) => {
    setDetail(next);
    setDetailStatus('ready');
    setDetailError(null);
    setRooms((previous) => {
      const exists = previous.some((room) => room.id === next.room.id);
      return exists ? previous.map((room) => (room.id === next.room.id ? next.room : room)) : [next.room, ...previous];
    });
  }, []);

  const loadRooms = useCallback(async (silent = false) => {
    const seq = ++listSeq.current;
    if (!silent) setListStatus('loading');
    setListError(null);
    try {
      const list = await roomList({});
      if (seq !== listSeq.current) return;
      setRooms(Array.isArray(list) ? list : []);
      setListStatus('ready');
      try {
        window.dispatchEvent(new Event('haru:rooms-changed'));
      } catch {
        /* non-browser preview */
      }
    } catch (cause) {
      if (seq !== listSeq.current) return;
      setListError(errorMessage(cause, 'Could not load rooms.'));
      setListStatus('error');
    }
  }, []);

  const loadDetail = useCallback(
    async (roomId: string, silent = false) => {
      const seq = ++detailSeq.current;
      if (!silent) {
        setDetailStatus('loading');
        setDetailError(null);
      }
      try {
        const next = await roomGet(roomId);
        if (seq !== detailSeq.current) return;
        if (selectedRef.current !== roomId) return;
        applyDetail(next);
      } catch (cause) {
        if (seq !== detailSeq.current) return;
        if (silent) return;
        setDetail(null);
        setDetailStatus('error');
        setDetailError(errorMessage(cause, 'Could not load this room.'));
      }
    },
    [applyDetail],
  );

  useEffect(() => {
    void loadRooms(false);
    return () => {
      listSeq.current += 1;
      detailSeq.current += 1;
    };
  }, [loadRooms]);

  useEffect(() => {
    if (!selectedRoomId) {
      detailSeq.current += 1;
      setDetail(null);
      setDetailStatus('idle');
      setDetailError(null);
      return;
    }
    if (skipDetailLoadRef.current === selectedRoomId) {
      skipDetailLoadRef.current = null;
      return;
    }
    setActiveTab(initialRoomId ? 'conversation' : 'overview');
    setActionError(null);
    setActionNotice(null);
    setDetail(null);
    void loadDetail(selectedRoomId, false);
  }, [selectedRoomId, loadDetail, initialRoomId]);

  // Updates arrive from the backend (`room.updated` / `room.task.updated`);
  // reload on them instead of polling on a timer. Bursts coalesce into one
  // refresh per microtask.
  const scheduleRefresh = useCallback(() => {
    if (refreshQueuedRef.current) return;
    refreshQueuedRef.current = true;
    queueMicrotask(() => {
      refreshQueuedRef.current = false;
      const target = selectedRef.current;
      if (target) void loadDetail(target, true);
      void loadRooms(true);
    });
  }, [loadDetail, loadRooms]);

  useEffect(() => {
    let disposed = false;
    const unlisteners: Array<() => void> = [];
    const subscribe = (name: string) => {
      void listen(name, () => {
        if (!disposed) scheduleRefresh();
      })
        .then((off) => {
          if (disposed) off();
          else unlisteners.push(off);
        })
        .catch(() => {
          /* transport listener unavailable outside Tauri */
        });
    };
    subscribe('room.updated');
    subscribe('room.task.updated');
    const onFocus = () => {
      if (document.visibilityState === 'hidden') return;
      scheduleRefresh();
    };
    window.addEventListener('focus', onFocus);
    document.addEventListener('visibilitychange', onFocus);
    return () => {
      disposed = true;
      unlisteners.forEach((off) => off());
      window.removeEventListener('focus', onFocus);
      document.removeEventListener('visibilitychange', onFocus);
    };
  }, [scheduleRefresh]);

  // Poll only while work is actually in flight: the room moving, a task
  // running, or a member's reply pending. An idle conversation never polls.
  const pollActive = shouldPollRoom(detail);
  const pendingReply = hasPendingReply(detail);
  useEffect(() => {
    if (!selectedRoomId || (!pollActive && !pendingReply)) return;
    const timer = window.setInterval(() => {
      void loadDetail(selectedRoomId, true);
    }, POLL_INTERVAL_MS);
    return () => window.clearInterval(timer);
  }, [selectedRoomId, pollActive, pendingReply, loadDetail]);

  const filteredRooms = useMemo(() => filterRooms(rooms, query, statusFilter), [rooms, query, statusFilter]);

  const applyDetailFromPanel = useCallback(
    (next: CrewRoomDetail) => {
      if (selectedRef.current !== next.room.id) return;
      detailSeq.current += 1;
      applyDetail(next);
    },
    [applyDetail],
  );

  const updateTaskFromPanel = useCallback((task: CrewRoomTask) => {
    detailSeq.current += 1;
    setDetail((previous) => {
      if (!previous || previous.room.id !== task.room_id) return previous;
      const exists = previous.tasks.some((entry) => entry.id === task.id);
      return {
        ...previous,
        tasks: exists
          ? previous.tasks.map((entry) => (entry.id === task.id ? task : entry))
          : [...previous.tasks, task],
      };
    });
  }, []);

  const updateChangesFromPanel = useCallback((roomId: string, changes: CrewRoomChange[]) => {
    detailSeq.current += 1;
    setDetail((previous) => (previous && previous.room.id === roomId ? { ...previous, changes } : previous));
  }, []);

  const handleSelectRoom = useCallback(
    (roomId: string) => {
      setSelectedRoomId(roomId);
      setOpenRoomId(roomId);
    },
    [setOpenRoomId],
  );

  const handleCreate = useCallback(
    async (input: CrewRoomCreateInput) => {
      const created = await roomCreate(input);
      await loadRooms(true);
      skipDetailLoadRef.current = created.room.id;
      applyDetail(created);
      setSelectedRoomId(created.room.id);
      setOpenRoomId(created.room.id);
      setActiveTab('overview');
      setActionError(null);
      setActionNotice('Room created.');
    },
    [applyDetail, loadRooms, setOpenRoomId],
  );

  /**
   * A deactivated room cannot take replies. A DM reopens as a fresh direct
   * chat with the same member through the existing direct-room creator; a
   * group room hands off to the create-room dialog.
   */
  const handleStartNewChat = useCallback(
    async (member: CrewRoomMember | null) => {
      if (!member) {
        setCreateOpen(true);
        return;
      }
      const name = directRoomNameFor(member.bot_id);
      if (!name) {
        setActionError('This member has no id, so a direct chat cannot be started.');
        return;
      }
      setBusyAction('new-chat');
      setActionError(null);
      setActionNotice(null);
      try {
        const created = await crewRoomCreate({
          name,
          topic: 'Direct messages',
          dir: detail?.room.workspace_dir || projectDir || lastProjectPath || undefined,
          memberBotIds: [member.bot_id],
        });
        if (!created?.id) return;
        const next = await roomGet(created.id);
        await loadRooms(true);
        skipDetailLoadRef.current = created.id;
        applyDetail(next);
        handleSelectRoom(created.id);
        setActionNotice('New chat started.');
      } catch (cause) {
        setActionError(errorMessage(cause, 'Could not start a new chat.'));
      } finally {
        setBusyAction(null);
      }
    },
    [applyDetail, detail, handleSelectRoom, lastProjectPath, loadRooms, projectDir],
  );

  const handleDelegate = useCallback(async () => {
    const target = selectedRef.current;
    if (!target) return;
    setBusyAction('delegate');
    setActionError(null);
    setActionNotice(null);
    try {
      const next = await roomDelegate(target);
      if (selectedRef.current === target) {
        detailSeq.current += 1;
        applyDetail(next);
      }
      setActionNotice('Room delegated.');
    } catch (cause) {
      setActionError(errorMessage(cause, 'Could not delegate the room.'));
    } finally {
      setBusyAction(null);
    }
  }, [applyDetail]);

  const handleComplete = useCallback(async () => {
    const target = selectedRef.current;
    if (!target) return;
    setBusyAction('complete');
    setActionError(null);
    setActionNotice(null);
    try {
      const room = await roomComplete(target);
      if (selectedRef.current === target) {
        detailSeq.current += 1;
        setDetail((previous) => (previous && previous.room.id === target ? { ...previous, room } : previous));
        setRooms((previous) => previous.map((entry) => (entry.id === room.id ? room : entry)));
      }
      setActionNotice('Room completed.');
    } catch (cause) {
      setActionError(errorMessage(cause, 'Room cannot be completed yet.'));
    } finally {
      setBusyAction(null);
    }
  }, []);

  const handleCancel = useCallback(async () => {
    const target = selectedRef.current;
    if (!target) return;
    setBusyAction('cancel');
    setActionError(null);
    setActionNotice(null);
    try {
      const room = await roomCancel(target);
      if (selectedRef.current === target) {
        detailSeq.current += 1;
        setDetail((previous) => (previous && previous.room.id === target ? { ...previous, room } : previous));
        setRooms((previous) => previous.map((entry) => (entry.id === room.id ? room : entry)));
      }
      setActionNotice('Room cancelled.');
    } catch (cause) {
      setActionError(errorMessage(cause, 'Could not cancel the room.'));
    } finally {
      setBusyAction(null);
    }
  }, []);

  const handleRefresh = useCallback(async () => {
    const target = selectedRef.current;
    if (!target) return;
    setBusyAction('refresh');
    setActionError(null);
    try {
      const next = await roomGet(target);
      if (selectedRef.current === target) {
        detailSeq.current += 1;
        applyDetail(next);
      }
      void loadRooms(true);
    } catch (cause) {
      setActionError(errorMessage(cause, 'Could not refresh the room.'));
    } finally {
      setBusyAction(null);
    }
  }, [applyDetail, loadRooms]);

  const handleOpenArtifacts = useCallback(() => {
    onOpenArtifacts?.();
  }, [onOpenArtifacts]);

  return (
    <div className="haru-room-root" data-embedded={Boolean(initialRoomId)}>
      {!initialRoomId && (
        <RoomSidebar
          rooms={rooms}
          filteredRooms={filteredRooms}
          botsById={botsById}
          status={listStatus}
          error={listError}
          query={query}
          onQueryChange={setQuery}
          statusFilter={statusFilter}
          onStatusFilterChange={setStatusFilter}
          selectedRoomId={selectedRoomId}
          onSelectRoom={handleSelectRoom}
          onNewRoom={() => setCreateOpen(true)}
          onRetry={() => void loadRooms(false)}
          onClearFilters={() => {
            setQuery('');
            setStatusFilter('All');
          }}
        />
      )}
      <main className="haru-room-main">
        {!selectedRoomId ? (
          <div className="haru-room-main-empty">
            <StateBlock
              icon={<PhosphorIcon icon={DoorOpenIcon} size={28} strokeWidth={1.5} color="currentColor" />}
              sentence="Select a room to see its progress."
              hint="Or create a new room to coordinate a crew around an objective."
              action={
                <button
                  type="button"
                  className="haru-room-btn haru-room-btn-primary"
                  onClick={() => setCreateOpen(true)}
                >
                  Create a room
                </button>
              }
            />
          </div>
        ) : detailStatus === 'loading' && !detail ? (
          <div className="haru-room-main-empty" role="status" aria-label="Loading room">
            <ProgressDots size={5} gap={3} />
            <span className="haru-room-muted">Loading room…</span>
          </div>
        ) : detailStatus === 'error' && !detail ? (
          <div className="haru-room-main-empty">
            <StateBlock
              tone="error"
              icon={<PhosphorIcon icon={WarningCircleIcon} size={28} strokeWidth={1.5} color="currentColor" />}
              sentence={detailError ?? 'Could not load this room.'}
              action={
                <button
                  type="button"
                  className="haru-room-btn"
                  onClick={() => {
                    if (selectedRoomId) void loadDetail(selectedRoomId, false);
                  }}
                >
                  Retry
                </button>
              }
            />
          </div>
        ) : detail ? (
          <>
            {actionError ? (
              <div className="haru-room-notice" data-tone="error" role="alert">
                <PhosphorIcon icon={WarningCircleIcon} size={14} strokeWidth={1.7} color="currentColor" />
                <span>{actionError}</span>
              </div>
            ) : null}
            {actionNotice ? (
              <div className="haru-room-notice" data-tone="success" role="status">
                <span>{actionNotice}</span>
              </div>
            ) : null}
            <RoomDetail
              detail={detail}
              botsById={botsById}
              activeTab={activeTab}
              embedded={Boolean(initialRoomId)}
              compact={Boolean(initialRoomId) && activeTab === 'conversation'}
              onTabChange={setActiveTab}
              busyAction={busyAction}
              onDelegate={() => void handleDelegate()}
              onComplete={() => void handleComplete()}
              onCancel={() => void handleCancel()}
              onRefresh={() => void handleRefresh()}
              onDetail={applyDetailFromPanel}
              onTaskSaved={updateTaskFromPanel}
              onChanges={updateChangesFromPanel}
              onOpenArtifacts={handleOpenArtifacts}
              onStartNewChat={handleStartNewChat}
            />
          </>
        ) : null}
      </main>

      <CreateRoomDialog
        open={createOpen}
        onClose={() => setCreateOpen(false)}
        projectDir={projectDir}
        lastProjectPath={lastProjectPath}
        projects={projects}
        onCreate={handleCreate}
      />
    </div>
  );
}
