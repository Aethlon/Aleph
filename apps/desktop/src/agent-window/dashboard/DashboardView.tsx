import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ActivityIcon,
  ArrowRightIcon,
  TargetIcon,
  TrendUpIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { formatEvoScore } from '../evo/EvoPanel';
import { evoHistory, evoStatus, type EvoHistoryEntry, type EvoStatus } from '../evo/api';
import { resolveEvoScopeDir, sameEvoScope } from '../evo/scope';
import { useEvoStore, type EvoLastChange } from '../evo/evoStore';
import { useAgentWindowStore } from '../agentStore';
import { useAgentPrefs } from '../prefs';
import { useHaruStore } from '../../store/haruStore';
import { useStore } from '../../store';
import { roomList, type CrewRoom } from '../../lib/api/crewRooms';
import type { ConversationItem } from '../conversations/useConversations';
import BugHunterCard from './BugHunterCard';
import HomeBackdrop from '../canvas/HomeBackdrop';
import {
  buildHeatmap,
  bumpUsageDay,
  localDateKey,
  readUsageHistory,
  seedUsageHistory,
  usageStats,
  writeUsageHistory,
  type UsageHistory,
} from './usageHistory';
import './dashboard.css';

const APP_VERSION = '0.1.0';
const WEEKDAY_LABELS = ['', 'Mon', '', 'Wed', '', 'Fri', ''];
const ROOM_REFRESH_MS = 20_000;

export interface DashboardViewProps {
  conversations: ConversationItem[];
  /** Canvas supplies one persistent backdrop across Home and New session. */
  showBackdrop?: boolean;
}

function useUsageHistory(conversations: ConversationItem[]): UsageHistory {
  const [history, setHistory] = useState<UsageHistory>(() =>
    seedUsageHistory(readUsageHistory(), conversations),
  );
  const mounted = useRef(false);

  const recordToday = useCallback((amount = 1) => {
    setHistory((previous) => {
      const next = bumpUsageDay(previous, localDateKey(new Date()), amount);
      writeUsageHistory(next);
      return next;
    });
  }, []);

  useEffect(() => {
    if (mounted.current) return;
    mounted.current = true;
    const seeded = seedUsageHistory(readUsageHistory(), conversations);
    const next = bumpUsageDay(seeded, localDateKey(new Date()), 1);
    writeUsageHistory(next);
    setHistory(next);
  }, [conversations]);

  useEffect(() => {
    setHistory((previous) => {
      const next = seedUsageHistory(previous, conversations);
      if (next !== previous) writeUsageHistory(next);
      return next;
    });
  }, [conversations]);

  useEffect(() => {
    let last = 0;
    const onInteraction = () => {
      const now = Date.now();
      if (now - last < 15_000) return;
      last = now;
      recordToday(1);
    };
    window.addEventListener('pointerdown', onInteraction);
    window.addEventListener('keydown', onInteraction);
    return () => {
      window.removeEventListener('pointerdown', onInteraction);
      window.removeEventListener('keydown', onInteraction);
    };
  }, [recordToday]);

  const activitySignature = conversations
    .map((item) => `${item.threadId}:${item.running ? '1' : '0'}`)
    .join('|');
  const previousSignature = useRef(activitySignature);
  useEffect(() => {
    if (previousSignature.current === activitySignature) return;
    previousSignature.current = activitySignature;
    recordToday(1);
  }, [activitySignature, recordToday]);

  return history;
}

function basename(path: string | null | undefined): string {
  const parts = (path ?? '').split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? '';
}

function heatmapCellTitle(dateKey: string, count: number): string {
  const unit = count === 1 ? 'use' : 'uses';
  return `${dateKey}: ${count} ${unit}`;
}

function relativeEvoTime(ms: number, now = Date.now()): string {
  if (!Number.isFinite(ms) || ms <= 0) return '';
  const seconds = Math.max(0, Math.floor((now - ms) / 1000));
  if (seconds < 45) return 'just now';
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${Math.max(1, minutes)}m ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h ago`;
  return `${Math.floor(hours / 24)}d ago`;
}

function signedDelta(value: number): string {
  return `${value >= 0 ? '+' : ''}${value.toFixed(2)}`;
}

function historyHeadline(entry: EvoHistoryEntry): string {
  const generation = entry.generation ? ` gen ${entry.generation}` : '';
  switch (entry.verdict) {
    case 'promoted':
      return `Promoted ${entry.strategy_name}${generation}`;
    case 'rollback':
      return `Rolled back to ${entry.strategy_name}`;
    case 'auto_rollback':
      return `Auto-rolled back to ${entry.strategy_name}`;
    case 'regressed':
      return `Regressed ${entry.strategy_name}`;
    case 'rejected':
      return `Rejected ${entry.strategy_name}`;
    default:
      return `${entry.verdict.replace(/_/g, ' ')} ${entry.strategy_name}`;
  }
}

function historyMeta(entry: EvoHistoryEntry): string {
  const parts: string[] = [];
  if (entry.fitness_delta != null && Number.isFinite(entry.fitness_delta)) {
    parts.push(`benchmark Δ ${signedDelta(entry.fitness_delta)}`);
  }
  if (entry.validated_episodes != null) {
    parts.push(`${entry.validated_episodes} validated`);
  }
  const time = relativeEvoTime(entry.created_at_ms);
  if (time) parts.push(time);
  return parts.join(' · ');
}

function liveHeadline(change: EvoLastChange): string {
  const strategy = change.strategy_name || change.strategy_id || 'strategy';
  const generation = change.generation ? ` gen ${change.generation}` : '';
  switch (change.kind) {
    case 'promoted':
      return `Promoted ${strategy}${generation}`;
    case 'rolled_back':
      return `Rolled back to ${strategy}`;
    case 'auto_rollback':
      return `Auto-rolled back to ${strategy}`;
    default:
      return `EVO updated ${strategy}`;
  }
}

export default function DashboardView({ conversations, showBackdrop = true }: DashboardViewProps) {
  const projects = useHaruStore((s) => s.projects);
  const currentProject = useHaruStore((s) => s.currentProject);
  const selectedProject = useHaruStore((s) => s.selectedProject);
  const lastProjectPath = useAgentPrefs((s) => s.lastProjectPath);
  const openConversationId = useAgentWindowStore((s) => s.openConversationId);
  const openConversation = useAgentWindowStore((s) => s.openConversation);
  const theme = useStore((s) => s.theme);
  const themeMode = useStore((s) => s.themeMode);

  const history = useUsageHistory(conversations);
  const weeks = useMemo(() => buildHeatmap(history, new Date()), [history]);
  const stats = useMemo(() => usageStats(history, new Date()), [history]);
  const fortnight = weeks.flatMap(week => week.days).filter(day => !day.isFuture).slice(-14);
  const recentDays = fortnight.slice(-7);
  const weeklyUses = recentDays.reduce((sum, day) => sum + day.count, 0);
  const previousUses = fortnight.slice(0, 7).reduce((sum, day) => sum + day.count, 0);

  const [rooms, setRooms] = useState<CrewRoom[]>([]);
  const loadRooms = useCallback(async () => {
    try {
      const list = await roomList({});
      setRooms(Array.isArray(list) ? list.filter(room => !room.is_direct)
        .sort((a, b) => b.updated_at_ms - a.updated_at_ms) : []);
    } catch {
      /* Rooms are optional on the dashboard. */
    }
  }, []);

  useEffect(() => {
    void loadRooms();
    const onFocus = () => void loadRooms();
    const onRoomsChanged = () => void loadRooms();
    const onVisibility = () => {
      if (document.visibilityState === 'visible') void loadRooms();
    };
    window.addEventListener('focus', onFocus);
    window.addEventListener('haru:rooms-changed', onRoomsChanged);
    document.addEventListener('visibilitychange', onVisibility);
    const timer = window.setInterval(() => void loadRooms(), ROOM_REFRESH_MS);
    return () => {
      window.removeEventListener('focus', onFocus);
      window.removeEventListener('haru:rooms-changed', onRoomsChanged);
      document.removeEventListener('visibilitychange', onVisibility);
      window.clearInterval(timer);
    };
  }, [loadRooms]);

  const selectedProjectPath = selectedProject?.path ?? null;
  const currentProjectPath = currentProject?.path ?? null;
  const evoDir = resolveEvoScopeDir({
    conversations,
    openConversationId,
    selectedProjectPath,
    currentProjectPath,
    lastProjectPath,
  });

  const [evo, setEvo] = useState<EvoStatus | null>(null);
  const [evoHistoryEntries, setEvoHistoryEntries] = useState<EvoHistoryEntry[]>([]);
  const [evoLoading, setEvoLoading] = useState(true);
  const [evoError, setEvoError] = useState(false);
  const evoRevision = useEvoStore((state) => state.revision);
  const lastEvoChange = useEvoStore((state) => state.lastChange);
  const lastEvoChangeKey = useEvoStore((state) => state.lastChangeKey);
  const lastEvoSeenKey = useEvoStore((state) => state.lastSeenKey);
  const openEvoPanel = useEvoStore((state) => state.openPanel);

  useEffect(() => {
    let cancelled = false;
    setEvoLoading(true);
    setEvoError(false);
    void Promise.all([
      evoStatus(evoDir),
      evoHistory(evoDir, 8).catch(() => [] as EvoHistoryEntry[]),
    ])
      .then(([status, history]) => {
        if (cancelled) return;
        setEvo(status ?? null);
        setEvoHistoryEntries(Array.isArray(history) ? history : []);
      })
      .catch(() => {
        if (cancelled) return;
        setEvo(null);
        setEvoError(true);
      })
      .finally(() => {
        if (!cancelled) setEvoLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [evoDir, evoRevision]);

  const liveChange =
    lastEvoChange && sameEvoScope(lastEvoChange.scope, evoDir) ? lastEvoChange : null;
  const latestHistory = evoHistoryEntries[0] ?? null;
  const preferLive =
    Boolean(liveChange) &&
    (!latestHistory || (liveChange?.received_at_ms ?? 0) >= latestHistory.created_at_ms);
  const changeHeadline = preferLive && liveChange
    ? liveHeadline(liveChange)
    : latestHistory
      ? historyHeadline(latestHistory)
      : null;
  const changeMeta = preferLive && liveChange
    ? relativeEvoTime(liveChange.received_at_ms)
    : latestHistory
      ? historyMeta(latestHistory)
      : '';
  const evoUnseen = Boolean(
    liveChange && lastEvoChangeKey && lastEvoChangeKey !== lastEvoSeenKey,
  );

  const activeProject = selectedProject ?? currentProject;
  const workspaceName =
    activeProject?.name?.trim() ||
    basename(activeProject?.path ?? lastProjectPath) ||
    'No workspace';
  const workspacePath = activeProject?.path ?? lastProjectPath ?? '—';
  const threads = useMemo(() => [...conversations]
    .sort((a, b) => (b.updatedAtMs ?? b.startedAtMs) - (a.updatedAtMs ?? a.startedAtMs)),
    [conversations]);
  const setView = useAgentWindowStore(s => s.setView);
  const setOpenRoomId = useAgentWindowStore(s => s.setOpenRoomId);
  const blockers = rooms.reduce((sum, room) => sum + room.blockers_count, 0);
  const running = threads.filter(item => item.running).length;
  const queued = threads.reduce((sum, item) => sum + (item.queuedCount ?? 0), 0);
  const runtime =
    typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window ? 'Desktop' : 'Web preview';
  const themeLabel = themeMode === 'system' ? `${theme} (system)` : `${theme} (${themeMode})`;

  return (
    <div className="haw-dash">
      {showBackdrop && <HomeBackdrop />}
      <div className="haw-dash-scroll">
      <div className="haw-dash-inner">
        <section className="haw-dash-section haw-dash-activity" aria-label="Activity">
          <div className="haw-dash-section-head">
            <div className="haw-dash-section-title">
              <PhosphorIcon icon={ActivityIcon} size={15} strokeWidth={1.6} color="currentColor" />
              <h2>Activity</h2>
            </div>
            <span className="haw-dash-meta">
              {stats.totalUses} {stats.totalUses === 1 ? 'use' : 'uses'} in the last year
            </span>
          </div>

          <div className="haw-dash-heat-scroll">
            <div className="haw-dash-heat">
              <div className="haw-dash-heat-months" aria-hidden="true">
                {weeks.map((week, index) => (
                  <span key={index} className="haw-dash-heat-month">
                    {week.monthLabel ?? ''}
                  </span>
                ))}
              </div>
              <div className="haw-dash-heat-body">
                <div className="haw-dash-heat-weekdays" aria-hidden="true">
                  {WEEKDAY_LABELS.map((label, index) => (
                    <span key={index}>{label}</span>
                  ))}
                </div>
                <div
                  className="haw-dash-heat-grid"
                  role="img"
                  aria-label={`Activity heatmap for the last ${weeks.length} weeks`}
                >
                  {weeks.map((week, weekIndex) => (
                    <div key={weekIndex} className="haw-dash-heat-week">
                      {week.days.map((day) => (
                        <span
                          key={day.dateKey}
                          className="haw-dash-heat-cell"
                          data-heat-cell="true"
                          data-level={day.level}
                          data-future={day.isFuture || undefined}
                          data-date={day.dateKey}
                          title={heatmapCellTitle(day.dateKey, day.count)}
                          aria-label={heatmapCellTitle(day.dateKey, day.count)}
                        />
                      ))}
                    </div>
                  ))}
                </div>
              </div>
            </div>
          </div>

          <div className="haw-dash-heat-footer">
            <dl className="haw-dash-stats">
              <div>
                <dt>Active days</dt>
                <dd>{stats.activeDays}</dd>
              </div>
              <div>
                <dt>Current streak</dt>
                <dd>{stats.currentStreak}</dd>
              </div>
              <div>
                <dt>Longest streak</dt>
                <dd>{stats.longestStreak}</dd>
              </div>
              <div>
                <dt>Sessions</dt>
                <dd>{conversations.length}</dd>
              </div>
              <div>
                <dt>Projects</dt>
                <dd>{projects.length}</dd>
              </div>
              <div>
                <dt>Rooms</dt>
                <dd>{rooms.length}</dd>
              </div>
            </dl>
            <div className="haw-dash-summary">
            <span>
              Last 7 days: <strong>{weeklyUses} {weeklyUses === 1 ? 'use' : 'uses'}</strong>
              {' · '}{recentDays.filter(day => day.count > 0).length} of 7 days active
              {' · '}{weeklyUses === previousUses ? 'Same as' :
                `${Math.abs(weeklyUses - previousUses)} ${weeklyUses > previousUses ? 'more' : 'fewer'} than`} the previous 7 days
            </span>
            <div className="haw-dash-legend" aria-label="Activity legend">
              <span>Less</span>
              {[0, 1, 2, 3, 4].map((level) => (
                <span
                  key={level}
                  className="haw-dash-heat-cell"
                  data-level={level}
                  aria-hidden="true"
                />
              ))}
              <span>More</span>
            </div>
            </div>
          </div>
        </section>

        <div className="haw-dash-columns">
          <section className="haw-dash-section haw-dash-details" aria-label="Details">
            <div className="haw-dash-section-head">
              <div className="haw-dash-section-title">
                <PhosphorIcon icon={TargetIcon} size={15} strokeWidth={1.6} color="currentColor" />
                <h2>Recent threads</h2>
              </div>
              <span className="haw-dash-meta">{running} running · {queued} queued</span>
            </div>
            {threads.length > 0 ? (
              <div className="haw-dash-recent">
                {threads.slice(0, 3).map(item => {
                  const updated = new Date(item.updatedAtMs ?? item.startedAtMs);
                  const metadata = [basename(item.dir), item.running ? 'Running' : item.status,
                    item.model].filter(Boolean).join(' · ');
                  return (
                    <button type="button" key={item.threadId}
                      onClick={() => openConversation(item.threadId, item.dir)}>
                      <span>
                        <strong title={item.title}>{item.title || 'Untitled thread'}</strong>
                        <small title={metadata}>{metadata}</small>
                      </span>
                      <time title={updated.toLocaleString()}>
                        {localDateKey(updated) === localDateKey(new Date())
                          ? updated.toLocaleTimeString([], {hour: 'numeric', minute: '2-digit'})
                          : updated.toLocaleDateString([], {month: 'short', day: 'numeric'})}
                      </time>
                      <PhosphorIcon icon={ArrowRightIcon} size={14} color="currentColor" />
                    </button>
                  );
                })}
              </div>
            ) : <p className="haw-dash-quiet">No recent threads</p>}
          </section>
          <section className="haw-dash-section" aria-label="Crew rooms">
            <div className="haw-dash-section-head">
              <div className="haw-dash-section-title"><h2>Crew rooms</h2></div>
              <span className="haw-dash-meta">{blockers} {blockers === 1 ? 'blocker' : 'blockers'}</span>
            </div>
            <div className="haw-dash-recent">
              {rooms.length === 0 && <p className="haw-dash-quiet">No rooms yet</p>}
              {rooms.slice(0, 3).map(room => (
                <button key={room.id} type="button" onClick={() => {
                  setView('rooms');
                  setOpenRoomId(room.id);
                }}>
                  <span>
                    <strong title={room.name}>{room.name}</strong>
                    <small>{room.status} · {room.members_count} members
                      {room.blockers_count > 0 && ` · ${room.blockers_count} blocked`}
                    </small>
                  </span>
                  <span>{room.tasks_total ? `${room.tasks_done}/${room.tasks_total} tasks` : `${room.active_agents} active`}</span>
                  <PhosphorIcon icon={ArrowRightIcon} size={14} color="currentColor" />
                </button>
              ))}
            </div>
          </section>
        </div>
        <div className="haw-dash-columns">
          <section className="haw-dash-section haw-dash-evo" aria-label="EVO">
            <div className="haw-dash-section-head">
              <div className="haw-dash-section-title">
                <PhosphorIcon icon={TrendUpIcon} size={15} strokeWidth={1.6} color="currentColor" />
                <h2>EVO</h2>
                {evoUnseen && (
                  <span
                    className="haw-dash-evo-unseen"
                    aria-label="Unseen EVO strategy change"
                    title="New EVO strategy change"
                  />
                )}
              </div>
              <div className="haw-dash-actions">
                {evo && (evo.pending_proposals ?? 0) > 0 && (
                  <button
                    type="button"
                    className="haw-dash-evo-pending"
                    title="Review pending EVO proposals"
                    onClick={() =>
                      openEvoPanel({
                        dir: evoDir,
                        threadId: openConversationId,
                        focus: 'proposals',
                      })
                    }
                  >
                    {evo.pending_proposals} pending
                  </button>
                )}
                <button
                  type="button"
                  className={`haw-dash-mini-btn haw-dash-evo-open${evoUnseen ? ' has-unseen' : ''}`}
                  onClick={() =>
                    openEvoPanel({
                      dir: evoDir,
                      threadId: openConversationId,
                      focus: evoUnseen ? 'history' : null,
                    })
                  }
                >
                  Open EVO
                  <PhosphorIcon icon={ArrowRightIcon} size={11} strokeWidth={1.9} color="currentColor" />
                </button>
              </div>
            </div>
            {evoLoading && !evo ? (
              <p className="haw-dash-quiet" role="status">Loading strategy…</p>
            ) : evo ? (
              <>
                <div className="haw-dash-evo-active">
                  <div className="haw-dash-evo-line">
                    <strong>{evo.active.name}</strong>
                    <span className="haw-dash-version">v{evo.active.version}</span>
                    <span className="haw-dash-chip" data-status={evo.active.status}>
                      {evo.active.status}
                    </span>
                    {evo.previous && (
                      <span className="haw-dash-version">from {evo.previous.name}</span>
                    )}
                  </div>
                  <div className="haw-dash-evo-meta">
                    <span>score {formatEvoScore(evo.active.score)}</span>
                    <span>
                      {evo.validated_episodes} validated / {evo.total_episodes} episodes
                    </span>
                  </div>
                  {(() => {
                    const needed = Math.max(1, evo.min_validated_episodes ?? 2);
                    const remaining = Math.max(0, needed - evo.validated_episodes);
                    const pct = Math.min(100, Math.round((evo.validated_episodes / needed) * 100));
                    return (
                      <div className="haw-dash-evo-progress" aria-label="Promotion progress">
                        <div className="haw-dash-evo-progress-head">
                          <span>
                            {Math.min(evo.validated_episodes, needed)} of {needed} validated
                          </span>
                          <span>
                            {remaining === 0
                              ? 'Ready for promotion review'
                              : `${remaining} more needed`}
                          </span>
                        </div>
                        <div className="haw-dash-evo-progress-track" aria-hidden="true">
                          <span style={{ width: `${pct}%` }} />
                        </div>
                      </div>
                    );
                  })()}
                </div>
                {changeHeadline ? (
                  <button
                    type="button"
                    className={`haw-dash-evo-change${evoUnseen ? ' is-unseen' : ''}`}
                    onClick={() =>
                      openEvoPanel({
                        dir: evoDir,
                        threadId: openConversationId,
                        focus: 'history',
                      })
                    }
                    title="Open EVO history"
                  >
                    <span className="haw-dash-evo-change-dot" aria-hidden="true" />
                    <span className="haw-dash-evo-change-copy">
                      <strong>{changeHeadline}</strong>
                      {changeMeta && <span>{changeMeta}</span>}
                    </span>
                    <PhosphorIcon icon={ArrowRightIcon} size={11} strokeWidth={1.8} color="currentColor" />
                  </button>
                ) : null}
              </>
            ) : evoError ? (
              <p className="haw-dash-quiet">EVO status unavailable.</p>
            ) : null}
          </section>

          <BugHunterCard scopeDir={evoDir} />
        </div>
        <details className="haw-dash-app">
          <summary>App information</summary>
          <dl className="haw-dash-detail-list">
            {workspacePath !== '—' && <div><dt>{workspaceName}</dt><dd>{workspacePath}</dd></div>}
            <div><dt>App</dt><dd>Aleph {APP_VERSION}</dd></div>
            <div><dt>Runtime</dt><dd>{runtime}</dd></div>
            <div><dt>Theme</dt><dd>{themeLabel}</dd></div>
          </dl>
        </details>
      </div>
      </div>
    </div>
  );
}
