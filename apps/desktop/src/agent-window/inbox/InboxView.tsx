import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { openUrl } from '@tauri-apps/plugin-opener';
import {
  ArrowClockwiseIcon,
  ArrowSquareOutIcon,
  BugIcon,
  CalendarDotsIcon,
  ChatCircleDotsIcon,
  CheckCircleIcon,
  ClockIcon,
  ColumnsIcon,
  GithubLogoIcon,
  RobotIcon,
  RowsIcon,
  WarningCircleIcon,
  XIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { botList, botTasks, type BotProfile, type BotTask } from '../../lib/api/bots';
import { bugHunterDismiss, bugHunterList, type BugHunterFinding } from '../../lib/api/bugHunter';
import { scheduledTasksList, type ScheduledTask } from '../../lib/api/scheduledTasks';
import { scmListPullRequests, type ScmPullRequestSummary } from '../../lib/api/scm';
import { globalEventBus } from '../../lib/agent/stream/event-bus';
import { SCHEDULED_TASK } from '../../lib/agent/stream/event-names';
import { useHaruStore } from '../../store/haruStore';
import { useAgentWindowStore } from '../agentStore';
import type { ConversationItem } from '../conversations/useConversations';
import {
  buildInboxCards,
  cardsForColumn,
  EMPTY_INBOX_FILTERS,
  filterInboxCards,
  INBOX_COLUMNS,
  INBOX_SOURCES,
  memberOptions,
  projectOptions,
  sourceCounts,
  type InboxCard,
  type InboxFilters,
  type InboxSource,
} from './inboxModel';
import './inbox.css';

const PREFS_KEY = 'haru:inbox-prefs-v1';
const SEEN_KEY = 'haru:inbox-seen-v1';
const MAX_SEEN = 400;

type InboxViewMode = 'table' | 'kanban';

interface StoredPrefs {
  view: InboxViewMode;
  filters: InboxFilters;
}

const SOURCE_ICON = {
  github: GithubLogoIcon,
  crew: RobotIcon,
  automation: CalendarDotsIcon,
  run: ChatCircleDotsIcon,
  bug: BugIcon,
} as const;

const SOURCE_LABEL: Record<InboxSource, string> = {
  github: 'GitHub',
  crew: 'Crew',
  automation: 'Automation',
  run: 'Run',
  bug: 'Bug Hunter',
};

function loadPrefs(): StoredPrefs {
  try {
    const raw = localStorage.getItem(PREFS_KEY);
    if (!raw) return { view: 'table', filters: EMPTY_INBOX_FILTERS };
    const parsed = JSON.parse(raw) as Partial<StoredPrefs> | null;
    const view: InboxViewMode = parsed?.view === 'kanban' ? 'kanban' : 'table';
    const rawFilters = (parsed?.filters ?? {}) as Partial<InboxFilters>;
    const source =
      typeof rawFilters.source === 'string' &&
      (rawFilters.source === 'all' ||
        INBOX_SOURCES.some((item) => item.id === rawFilters.source))
        ? rawFilters.source
        : 'all';
    return {
      view,
      filters: {
        source,
        project: typeof rawFilters.project === 'string' ? rawFilters.project : 'all',
        member: typeof rawFilters.member === 'string' ? rawFilters.member : 'all',
        todayOnly: rawFilters.todayOnly === true,
        mineOnly: rawFilters.mineOnly === true,
      },
    };
  } catch {
    return { view: 'table', filters: EMPTY_INBOX_FILTERS };
  }
}

function savePrefs(view: InboxViewMode, filters: InboxFilters): void {
  try {
    localStorage.setItem(PREFS_KEY, JSON.stringify({ view, filters }));
  } catch {
    /* storage is optional */
  }
}

function loadSeen(): Set<string> {
  try {
    const raw = localStorage.getItem(SEEN_KEY);
    const parsed = raw ? (JSON.parse(raw) as unknown) : [];
    return new Set(Array.isArray(parsed) ? parsed.filter((id): id is string => typeof id === 'string') : []);
  } catch {
    return new Set();
  }
}

function persistSeen(seen: Set<string>): void {
  try {
    localStorage.setItem(SEEN_KEY, JSON.stringify([...seen].slice(-MAX_SEEN)));
  } catch {
    /* storage is optional */
  }
}

function relativeTime(ms: number | undefined, now: number): string | null {
  if (!ms || !Number.isFinite(ms)) return null;
  const diff = Math.max(0, now - ms);
  const secs = Math.floor(diff / 1000);
  if (secs < 45) return 'just now';
  const mins = Math.floor(secs / 60);
  if (mins < 60) return `${Math.max(1, mins)}m ago`;
  const hrs = Math.floor(mins / 60);
  if (hrs < 24) return `${hrs}h ago`;
  return `${Math.floor(hrs / 24)}d ago`;
}

interface InboxData {
  prs: ScmPullRequestSummary[];
  bots: BotProfile[];
  crewTasks: BotTask[];
  scheduledTasks: ScheduledTask[];
  findings: BugHunterFinding[];
}

const EMPTY_DATA: InboxData = {
  prs: [],
  bots: [],
  crewTasks: [],
  scheduledTasks: [],
  findings: [],
};

export interface InboxViewProps {
  conversations: ConversationItem[];
}

/**
 * Inbox — a Notion-like table by default (with a kanban option) over GitHub,
 * Crew, automations, runs and Bug Hunter. Automations are always Crew-owned;
 * their rows open the owning Crew member's routines.
 */
export default function InboxView({ conversations }: InboxViewProps) {
  const initial = useMemo(() => loadPrefs(), []);
  const [data, setData] = useState<InboxData>(EMPTY_DATA);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [viewMode, setViewMode] = useState<InboxViewMode>(initial.view);
  const [filters, setFilters] = useState<InboxFilters>(initial.filters);
  const [seen, setSeen] = useState<Set<string>>(() => loadSeen());
  const [now, setNow] = useState(() => Date.now());
  const requestSeq = useRef(0);
  const openConversation = useAgentWindowStore((s) => s.openConversation);
  const setView = useAgentWindowStore((s) => s.setView);
  const setCrewBotId = useAgentWindowStore((s) => s.setCrewBotId);
  const activeProjectDir = useHaruStore(
    (s) => s.currentProject?.path ?? s.selectedProject?.path ?? null,
  );

  useEffect(() => {
    savePrefs(viewMode, filters);
  }, [viewMode, filters]);

  // Let the rail refresh its unread Inbox badge whenever cards are marked seen.
  useEffect(() => {
    window.dispatchEvent(new Event('haru:inbox-seen'));
  }, [seen]);

  const markSeen = useCallback((ids: string[]) => {
    if (ids.length === 0) return;
    setSeen((previous) => {
      let changed = false;
      const next = new Set(previous);
      for (const id of ids) {
        if (!next.has(id)) {
          next.add(id);
          changed = true;
        }
      }
      if (!changed) return previous;
      while (next.size > MAX_SEEN) {
        const oldest = next.values().next().value;
        if (oldest === undefined) break;
        next.delete(oldest);
      }
      persistSeen(next);
      return next;
    });
  }, []);

  const load = useCallback(async (quiet = false) => {
    const seq = ++requestSeq.current;
    if (quiet) setRefreshing(true);
    else setLoading(true);
    const [prs, bots, tasks, automations, findings] = await Promise.allSettled([
      scmListPullRequests('open'),
      botList(),
      botTasks(),
      scheduledTasksList(),
      bugHunterList(),
    ]);
    if (seq !== requestSeq.current) return;
    setData({
      prs: prs.status === 'fulfilled' && Array.isArray(prs.value) ? prs.value : [],
      bots: bots.status === 'fulfilled' && Array.isArray(bots.value) ? bots.value : [],
      crewTasks: tasks.status === 'fulfilled' && Array.isArray(tasks.value) ? tasks.value : [],
      scheduledTasks:
        automations.status === 'fulfilled' && Array.isArray(automations.value) ? automations.value : [],
      findings: findings.status === 'fulfilled' && Array.isArray(findings.value) ? findings.value : [],
    });
    setNow(Date.now());
    setLoading(false);
    setRefreshing(false);
  }, []);

  useEffect(() => {
    void load(false);
  }, [load]);

  useEffect(() => {
    let timer: number | null = null;
    const schedule = () => {
      if (timer !== null) return;
      timer = window.setTimeout(() => {
        timer = null;
        void load(true);
      }, 700);
    };
    const offs = [
      globalEventBus.on('session.finish', schedule),
      globalEventBus.on('session.error', schedule),
      globalEventBus.on(SCHEDULED_TASK.UPDATED, schedule),
      globalEventBus.on(SCHEDULED_TASK.TRIGGERED, schedule),
    ];
    return () => {
      if (timer !== null) window.clearTimeout(timer);
      offs.forEach((off) => off());
    };
  }, [load]);

  useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now()), 30_000);
    return () => window.clearInterval(id);
  }, []);

  const cards = useMemo(
    () =>
      buildInboxCards({
        prs: data.prs,
        bots: data.bots,
        crewTasks: data.crewTasks,
        scheduledTasks: data.scheduledTasks,
        findings: data.findings,
        conversations,
        activeProjectDir,
        now,
      }),
    [activeProjectDir, conversations, data, now],
  );
  const counts = useMemo(() => sourceCounts(cards), [cards]);
  const projects = useMemo(() => projectOptions(cards), [cards]);
  const members = useMemo(() => memberOptions(cards), [cards]);
  const visibleCards = useMemo(
    () => filterInboxCards(cards, filters, now),
    [cards, filters, now],
  );
  const unreadIds = useMemo(
    () => new Set(visibleCards.filter((card) => !seen.has(card.id)).map((card) => card.id)),
    [seen, visibleCards],
  );
  const unreadCount = useMemo(
    () => cards.filter((card) => !seen.has(card.id)).length,
    [cards, seen],
  );
  const attentionCount = cards.filter((card) => card.column === 'attention').length;

  const markAllRead = useCallback(() => {
    markSeen(cards.map((card) => card.id));
  }, [cards, markSeen]);

  const setFilter = useCallback(<K extends keyof InboxFilters>(key: K, value: InboxFilters[K]) => {
    setFilters((previous) => ({ ...previous, [key]: value }));
  }, []);

  const runAction = useCallback(
    async (card: InboxCard) => {
      markSeen([card.id]);
      const action = card.action;
      if (!action) return;
      if (action.kind === 'url') {
        try {
          await openUrl(action.url);
        } catch {
          window.open(action.url, '_blank', 'noopener,noreferrer');
        }
        return;
      }
      if (action.kind === 'thread') {
        openConversation(action.threadId, action.dir ?? null);
        return;
      }
      if (action.kind === 'scm') {
        setView('scm');
        return;
      }
      if (action.kind === 'crew') {
        setCrewBotId(action.botId ?? null);
        setView('bots');
        return;
      }
      if (action.kind === 'dismiss-bug') {
        try {
          await bugHunterDismiss(action.id);
        } catch {
          /* best effort: the next refresh reconciles */
        }
        await load(true);
      }
    },
    [load, markSeen, openConversation, setCrewBotId, setView],
  );

  const total = cards.length;
  const filteredEmpty = total > 0 && visibleCards.length === 0;
  const hasActiveFilters =
    filters.source !== 'all' ||
    filters.project !== 'all' ||
    filters.member !== 'all' ||
    filters.todayOnly ||
    filters.mineOnly;

  const renderStatus = (card: InboxCard) =>
    card.statusLabel ? (
      <span className="haw-inbox-pill" data-tone={card.tone ?? 'neutral'}>
        {card.statusLabel}
      </span>
    ) : null;

  const renderSource = (card: InboxCard) => {
    const Icon = SOURCE_ICON[card.source];
    return (
      <span className="haw-inbox-source">
        <PhosphorIcon icon={Icon} size={12} strokeWidth={1.8} color="currentColor" />
        {SOURCE_LABEL[card.source]}
      </span>
    );
  };

  return (
    <div className="haw-inbox">
      <header className="haw-inbox-head">
        <div className="haw-inbox-heading">
          <h1>Inbox</h1>
          <p>
            What needs you across GitHub, Crew, automations, runs and Bug Hunter.
            {total > 0 && (
              <>
                {' '}
                <span className="haw-inbox-summary">
                  {attentionCount} need{attentionCount === 1 ? 's' : ''} attention · {total} total
                  {unreadCount > 0 ? ` · ${unreadCount} unread` : ''}
                </span>
              </>
            )}
          </p>
        </div>
        <div className="haw-inbox-head-actions">
          <button
            type="button"
            className="haw-mini-btn haw-inbox-markread"
            aria-label="Mark all read"
            title="Mark every inbox item as read"
            disabled={unreadCount === 0}
            onClick={markAllRead}
          >
            <PhosphorIcon icon={CheckCircleIcon} size={13} strokeWidth={1.8} color="currentColor" />
            <span>Mark all read</span>
            {unreadCount > 0 && (
              <span className="haw-inbox-markread-count" aria-hidden="true">
                {unreadCount}
              </span>
            )}
          </button>
          <div className="haw-inbox-viewswitch" role="group" aria-label="Inbox view">
            <button
              type="button"
              className="haw-inbox-viewbtn"
              data-active={viewMode === 'table' ? 'true' : undefined}
              aria-pressed={viewMode === 'table'}
              onClick={() => setViewMode('table')}
            >
              <PhosphorIcon icon={RowsIcon} size={13} strokeWidth={1.8} color="currentColor" />
              Table
            </button>
            <button
              type="button"
              className="haw-inbox-viewbtn"
              data-active={viewMode === 'kanban' ? 'true' : undefined}
              aria-pressed={viewMode === 'kanban'}
              onClick={() => setViewMode('kanban')}
            >
              <PhosphorIcon icon={ColumnsIcon} size={13} strokeWidth={1.8} color="currentColor" />
              Kanban
            </button>
          </div>
          <button
            type="button"
            className="haw-mini-btn haw-inbox-refresh"
            onClick={() => void load(true)}
            disabled={refreshing}
            aria-label="Refresh inbox"
          >
            <PhosphorIcon icon={ArrowClockwiseIcon} size={13} strokeWidth={1.8} color="currentColor" />
            {refreshing ? 'Refreshing…' : 'Refresh'}
          </button>
        </div>
      </header>

      <div className="haw-inbox-toolbar">
        <div className="haw-inbox-filters" role="group" aria-label="Filter inbox by source">
          <button
            type="button"
            className="haw-inbox-filter"
            data-active={filters.source === 'all' ? 'true' : undefined}
            aria-pressed={filters.source === 'all'}
            onClick={() => setFilter('source', 'all')}
          >
            All <span>{total}</span>
          </button>
          {INBOX_SOURCES.map((item) => {
            const Icon = SOURCE_ICON[item.id];
            return (
              <button
                key={item.id}
                type="button"
                className="haw-inbox-filter"
                data-active={filters.source === item.id ? 'true' : undefined}
                aria-pressed={filters.source === item.id}
                onClick={() => setFilter('source', item.id)}
              >
                <PhosphorIcon icon={Icon} size={13} strokeWidth={1.8} color="currentColor" />
                {item.label} <span>{counts[item.id]}</span>
              </button>
            );
          })}
        </div>

        <div className="haw-inbox-tools">
          <select
            className="haw-inbox-select"
            aria-label="Filter by project"
            value={filters.project}
            onChange={(event) => setFilter('project', event.target.value)}
          >
            <option value="all">All projects</option>
            {projects.map((project) => (
              <option key={project.id} value={project.id}>
                {project.label}
              </option>
            ))}
          </select>
          <select
            className="haw-inbox-select"
            aria-label="Filter by member"
            value={filters.member}
            onChange={(event) => setFilter('member', event.target.value)}
          >
            <option value="all">All members</option>
            {members.map((member) => (
              <option key={member} value={member}>
                {member}
              </option>
            ))}
          </select>
          <button
            type="button"
            className="haw-inbox-toggle"
            data-active={filters.todayOnly ? 'true' : undefined}
            aria-pressed={filters.todayOnly}
            onClick={() => setFilter('todayOnly', !filters.todayOnly)}
          >
            Today
          </button>
          <button
            type="button"
            className="haw-inbox-toggle"
            data-active={filters.mineOnly ? 'true' : undefined}
            aria-pressed={filters.mineOnly}
            onClick={() => setFilter('mineOnly', !filters.mineOnly)}
          >
            Assigned to me
          </button>
          {hasActiveFilters && (
            <button
              type="button"
              className="haw-inbox-toggle"
              onClick={() => setFilters((previous) => ({ ...EMPTY_INBOX_FILTERS, source: previous.source }))}
            >
              Clear filters
            </button>
          )}
        </div>
      </div>

      {loading ? (
        <div className="haw-inbox-empty" role="status">
          <PhosphorIcon icon={ClockIcon} size={22} strokeWidth={1.6} color="currentColor" />
          <strong>Loading inbox…</strong>
        </div>
      ) : total === 0 ? (
        <div className="haw-inbox-empty">
          <PhosphorIcon icon={CheckCircleIcon} size={24} strokeWidth={1.6} color="var(--success)" />
          <strong>Nothing waiting right now</strong>
          <p>
            Connect GitHub, start a Crew task, or let a run finish — new work shows up here
            automatically.
          </p>
        </div>
      ) : filteredEmpty ? (
        <div className="haw-inbox-empty">
          <strong>No items match these filters</strong>
          <button
            type="button"
            className="haw-mini-btn"
            onClick={() => setFilters(EMPTY_INBOX_FILTERS)}
          >
            Clear filters
          </button>
        </div>
      ) : viewMode === 'table' ? (
        <div className="haw-inbox-table-wrap">
          <table className="haw-inbox-table" aria-label="Inbox items">
            <thead>
              <tr>
                <th>Name</th>
                <th>Source</th>
                <th>Status</th>
                <th>Project</th>
                <th>Updated</th>
                <th aria-label="Action" />
              </tr>
            </thead>
            <tbody>
              {visibleCards.map((card) => {
                const when = relativeTime(card.timestampMs, now);
                const unread = unreadIds.has(card.id);
                const canOpenRow = card.action && card.action.kind !== 'dismiss-bug';
                return (
                  <tr
                    key={card.id}
                    data-source={card.source}
                    data-column={card.column}
                    data-unread={unread ? 'true' : undefined}
                  >
                    <td className="haw-inbox-cell-name">
                      <button
                        type="button"
                        className="haw-inbox-row-btn"
                        disabled={!canOpenRow}
                        onClick={() => void runAction(card)}
                      >
                        <span
                          className="haw-inbox-unread-dot"
                          data-visible={unread ? 'true' : undefined}
                          aria-hidden="true"
                        />
                        <span className="haw-inbox-row-main">
                          <span className="haw-inbox-row-title">{card.title}</span>
                          {card.subtitle && (
                            <span className="haw-inbox-row-sub">{card.subtitle}</span>
                          )}
                        </span>
                      </button>
                    </td>
                    <td>{renderSource(card)}</td>
                    <td>{renderStatus(card)}</td>
                    <td className="haw-inbox-cell-muted">{card.projectName ?? '—'}</td>
                    <td className="haw-inbox-cell-time">{when ?? '—'}</td>
                    <td className="haw-inbox-cell-action">
                      {card.action && (
                        <button
                          type="button"
                          className="haw-inbox-card-action"
                          aria-label={
                            card.action.kind === 'dismiss-bug'
                              ? `Dismiss ${card.title}`
                              : `Open ${card.title}`
                          }
                          onClick={() => void runAction(card)}
                        >
                          {card.action.kind === 'dismiss-bug' ? 'Dismiss' : 'Open'}
                          <PhosphorIcon
                            icon={
                              card.action.kind === 'dismiss-bug'
                                ? XIcon
                                : card.action.kind === 'url'
                                  ? ArrowSquareOutIcon
                                  : WarningCircleIcon
                            }
                            size={11}
                            strokeWidth={1.8}
                            color="currentColor"
                          />
                        </button>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      ) : (
        <div className="haw-inbox-board">
          {INBOX_COLUMNS.map((column) => {
            const columnCards = cardsForColumn(visibleCards, column.id, 'all');
            return (
              <section
                key={column.id}
                className="haw-inbox-column"
                data-column={column.id}
                aria-label={column.title}
              >
                <div className="haw-inbox-column-head">
                  <span className="haw-inbox-column-dot" aria-hidden="true" />
                  <h2>{column.title}</h2>
                  <span className="haw-inbox-column-count">{columnCards.length}</span>
                </div>
                <p className="haw-inbox-column-hint">{column.hint}</p>
                <div className="haw-inbox-column-list">
                  {columnCards.length === 0 ? (
                    <p className="haw-inbox-column-empty">Nothing here.</p>
                  ) : (
                    columnCards.map((card) => {
                      const when = relativeTime(card.timestampMs, now);
                      const unread = unreadIds.has(card.id);
                      return (
                        <article
                          key={card.id}
                          className="haw-inbox-card"
                          data-source={card.source}
                          data-unread={unread ? 'true' : undefined}
                        >
                          <div className="haw-inbox-card-top">
                            <span className="haw-inbox-source">
                              <span
                                className="haw-inbox-unread-dot"
                                data-visible={unread ? 'true' : undefined}
                                aria-hidden="true"
                              />
                              {renderSource(card)}
                            </span>
                            {renderStatus(card)}
                          </div>
                          <h3 className="haw-inbox-card-title">{card.title}</h3>
                          {card.subtitle && <p className="haw-inbox-card-subtitle">{card.subtitle}</p>}
                          {card.detail && <p className="haw-inbox-card-detail">{card.detail}</p>}
                          <div className="haw-inbox-card-foot">
                            <span className="haw-inbox-time">{when ?? ''}</span>
                            {card.action && (
                              <button
                                type="button"
                                className="haw-inbox-card-action"
                                aria-label={
                                  card.action.kind === 'dismiss-bug'
                                    ? `Dismiss ${card.title}`
                                    : `Open ${card.title}`
                                }
                                onClick={() => void runAction(card)}
                              >
                                {card.action.kind === 'dismiss-bug' ? 'Dismiss' : 'Open'}
                                <PhosphorIcon
                                  icon={
                                    card.action.kind === 'dismiss-bug'
                                      ? XIcon
                                      : card.action.kind === 'url'
                                        ? ArrowSquareOutIcon
                                        : WarningCircleIcon
                                  }
                                  size={11}
                                  strokeWidth={1.8}
                                  color="currentColor"
                                />
                              </button>
                            )}
                          </div>
                        </article>
                      );
                    })
                  )}
                </div>
              </section>
            );
          })}
        </div>
      )}
    </div>
  );
}
