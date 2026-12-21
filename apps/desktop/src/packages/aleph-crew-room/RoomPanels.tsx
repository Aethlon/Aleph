import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
} from 'react';
import { AnimatePresence, motion, useReducedMotion } from 'framer-motion';
import type { Icon } from '@phosphor-icons/react';
import {
  ArrowDownIcon,
  ArrowRightIcon,
  ChatCircleDotsIcon,
  CheckCircleIcon,
  ClockCounterClockwiseIcon,
  CubeIcon,
  GitDiffIcon,
  ListChecksIcon,
  PaintBrushIcon,
  PaperPlaneRightIcon,
  PlusIcon,
  ProhibitIcon,
  ShieldCheckIcon,
  UsersThreeIcon,
  WarningCircleIcon,
  XCircleIcon,
  ArrowClockwiseIcon,
} from '@phosphor-icons/react';
import { BotAvatar } from '../../components/BotAvatar';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import ProgressDots from '../../components/agentic/ProgressDots';
import { StateBlock } from '../ui/patterns/StateBlock';
import {
  roomChangesRefresh,
  roomGet,
  roomSendMessage,
  roomSettingsUpdate,
  roomTaskCreate,
  roomTaskUpdate,
  roomVerify,
  type CrewRoomChange,
  type CrewRoomDetail,
  type CrewRoomEvent,
  type CrewRoomMember,
  type CrewRoomTask,
  type CrewRoomTaskPatch,
} from '../../lib/api/crewRooms';
import type { BotProfile } from '../../lib/api/bots';
import {
  filterModelsForProvider,
  providerList,
  providerListModels,
  type ProviderInfo,
  type ProviderModelListResponse,
} from '../../lib/api/providers';
import { StatusBadge } from './RoomBadge';
import { ModelSuggestions } from './ModelSuggestions';
import {
  agentStatusTone,
  applyMemberMention,
  availableMembers,
  buildConversationTimeline,
  directRoomMember,
  directRoomParties,
  errorMessage,
  eventAvatarId,
  formatLabel,
  formatPriority,
  formatTimestamp,
  isConversationEvent,
  isOwnRoomMessage,
  isRoomDeactivated,
  isTaskDone,
  isTaskRunning,
  memberDisplayName,
  memberFor,
  memberIsUnavailable,
  memberLabelFor,
  memberOptionLabel,
  mentionAt,
  mentionCandidates,
  normalizeStatus,
  orderTasksByDependency,
  replyTargetLabelFor,
  replyTargetMemberFor,
  resolveMentionTargets,
  senderLabelFor,
  TASK_PRIORITY_OPTIONS,
  TASK_STATUS_OPTIONS,
  taskStatusTone,
  timestampMeta,
  VERIFICATION_KINDS,
  VERIFICATION_STATUSES,
  verificationStatusTone,
  type RoomTabId,
  type RoomTimelineEntry,
} from './roomModel';

function EmptyPanel({
  icon,
  sentence,
  hint,
  action,
}: {
  icon: Icon;
  sentence: string;
  hint?: string;
  action?: ReactNode;
}) {
  return (
    <div className="haru-room-empty-panel">
      <StateBlock
        icon={<PhosphorIcon icon={icon} size={26} strokeWidth={1.5} color="currentColor" />}
        sentence={sentence}
        hint={hint}
        action={action}
      />
    </div>
  );
}

/* -- Shared member bits --------------------------------------------------- */

const UNAVAILABLE_HINT = 'This bot is no longer available, so it cannot reply.';

/** A member label that dims and explains itself when the bot is gone. */
function MemberChip({
  detail,
  botId,
  className,
}: {
  detail: CrewRoomDetail;
  botId: string | null | undefined;
  className: string;
}) {
  const member = memberFor(detail, botId);
  const unavailable = member !== null && memberIsUnavailable(member);
  return (
    <span
      className={className}
      data-unavailable={unavailable ? 'true' : undefined}
      title={unavailable ? UNAVAILABLE_HINT : undefined}
    >
      {memberLabelFor(detail, botId)}
    </span>
  );
}

/* -- Overview ------------------------------------------------------------- */

const OVERVIEW_TASK_LIMIT = 5;
const OVERVIEW_MEMBER_LIMIT = 6;

export function OverviewPanel({
  detail,
  onOpenTab,
  onDetail,
}: {
  detail: CrewRoomDetail;
  onOpenTab?: (tab: RoomTabId) => void;
  onDetail?: (next: CrewRoomDetail) => void;
}) {
  const { room } = detail;
  const ordered = useMemo(() => orderTasksByDependency(detail.tasks), [detail.tasks]);
  const doneCount = detail.tasks.length > 0 ? detail.tasks.filter(isTaskDone).length : (room.tasks_done ?? 0);
  const totalCount = detail.tasks.length > 0 ? detail.tasks.length : (room.tasks_total ?? 0);
  const unavailableMembers = detail.members.filter(memberIsUnavailable).length;
  const membersCount = Math.max(0, (detail.members.length || room.members_count || 0) - unavailableMembers);
  const blockedTasks = detail.tasks.filter((task) => {
    const tone = taskStatusTone(task.status);
    return tone === 'blocked' || tone === 'failed';
  });
  const blockers = Math.max(room.blockers_count ?? 0, blockedTasks.length);
  const visibleTasks = ordered.slice(0, OVERVIEW_TASK_LIMIT);
  const visibleMembers = detail.members.slice(0, OVERVIEW_MEMBER_LIMIT);
  const openTab = (tab: RoomTabId) => () => onOpenTab?.(tab);

  return (
    <>
      <section className="haru-room-section" aria-label="Objective">
        <h3 className="haru-room-section-title">Objective</h3>
        <p className="haru-room-objective">{room.objective || 'No objective recorded.'}</p>
        {room.latest_update ? <p className="haru-room-latest-line">{room.latest_update}</p> : null}
      </section>

      {blockers > 0 ? (
        <section className="haru-room-section" aria-label="Blockers">
          <div className="haru-room-section-head">
            <h3 className="haru-room-section-title">Blockers · {blockers}</h3>
            {onOpenTab ? (
              <button type="button" className="haru-room-text-btn" onClick={openTab('tasks')}>
                Review tasks
              </button>
            ) : null}
          </div>
          {blockedTasks.length > 0 ? (
            <ul className="haru-room-blocker-rows" aria-label="Blocked tasks">
              {blockedTasks.map((task) => (
                <li key={task.id} className="haru-room-blocker-row">
                  <span className="haru-room-dot" data-tone={taskStatusTone(task.status)} aria-hidden="true" />
                  <span className="haru-room-blocker-title">{task.title}</span>
                  <MemberChip
                    detail={detail}
                    botId={task.assigned_bot_id}
                    className="haru-room-blocker-assignee"
                  />
                  <StatusBadge label={task.status} tone={taskStatusTone(task.status)} dot={false} />
                </li>
              ))}
            </ul>
          ) : (
            <p className="haru-room-muted">
              {blockers} blocker{blockers === 1 ? '' : 's'} reported by the room. Open Tasks for the detail.
            </p>
          )}
        </section>
      ) : null}

      <section className="haru-room-section" aria-label="Tasks">
        <div className="haru-room-section-head">
          <h3 className="haru-room-section-title">
            Tasks · {doneCount}/{totalCount}
          </h3>
          {onOpenTab ? (
            <button type="button" className="haru-room-text-btn" onClick={openTab('tasks')}>
              Open tasks
            </button>
          ) : null}
        </div>
        {ordered.length === 0 ? (
          <p className="haru-room-muted">No tasks yet.</p>
        ) : (
          <>
            <ul className="haru-room-checklist" aria-label="Task checklist">
              {visibleTasks.map((task) => (
                <li key={task.id} className="haru-room-check-row">
                  <span className="haru-room-dot" data-tone={taskStatusTone(task.status)} aria-hidden="true" />
                  <span className="haru-room-check-title">{task.title}</span>
                  <MemberChip
                    detail={detail}
                    botId={task.assigned_bot_id}
                    className="haru-room-check-assignee"
                  />
                  <StatusBadge label={task.status} tone={taskStatusTone(task.status)} dot={false} />
                </li>
              ))}
            </ul>
            {ordered.length > visibleTasks.length && onOpenTab ? (
              <button type="button" className="haru-room-text-btn" onClick={openTab('tasks')}>
                View all {ordered.length} tasks
              </button>
            ) : null}
          </>
        )}
      </section>

      <section className="haru-room-section" aria-label="Members">
        <div className="haru-room-section-head">
          <h3 className="haru-room-section-title">
            Members · {membersCount}
            {unavailableMembers > 0 ? ` · ${unavailableMembers} unavailable` : ''}
          </h3>
          {onOpenTab ? (
            <button type="button" className="haru-room-text-btn" onClick={openTab('agents')}>
              Open agents
            </button>
          ) : null}
        </div>
        {detail.members.length === 0 ? (
          <p className="haru-room-muted">No agents in this room yet.</p>
        ) : (
          <ul className="haru-room-member-list" aria-label="Room members">
            {visibleMembers.map((member) => {
              const name = memberDisplayName(member);
              const isLead = Boolean(detail.room.lead_bot_id && detail.room.lead_bot_id === member.bot_id);
              const unavailable = memberIsUnavailable(member);
              return (
                <li
                  key={member.bot_id}
                  className="haru-room-member-row"
                  data-unavailable={unavailable ? 'true' : undefined}
                  title={unavailable ? UNAVAILABLE_HINT : undefined}
                >
                  <BotAvatar
                    id={member.bot_id}
                    size={22}
                    running={!unavailable && agentStatusTone(member.status) === 'running'}
                  />
                  <span className="haru-room-member-name">{name}</span>
                  {isLead ? <span className="haru-room-badge">Lead</span> : null}
                  {unavailable ? (
                    <span className="haru-room-badge" data-tone="unavailable">
                      Unavailable
                    </span>
                  ) : null}
                  <span className="haru-room-member-role">{formatLabel(member.role || 'member')}</span>
                  {unavailable ? null : (
                    <span className="haru-room-member-state">
                      <span
                        className="haru-room-dot"
                        data-tone={agentStatusTone(member.status)}
                        aria-hidden="true"
                      />
                      {member.status || 'idle'}
                    </span>
                  )}
                </li>
              );
            })}
          </ul>
        )}
        {detail.members.length > visibleMembers.length && onOpenTab ? (
          <button type="button" className="haru-room-text-btn" onClick={openTab('agents')}>
            View all {detail.members.length} members
          </button>
        ) : null}
      </section>

      <RoomSettingsSection detail={detail} onDetail={onDetail} />
    </>
  );
}

/* -- Room settings -------------------------------------------------------- */

const PROVIDER_DEFAULT_LABEL = 'Default provider';
const MODEL_DEFAULT_LABEL = 'Default model';

type RoomModelOption = ProviderModelListResponse['models'][number];
type ModelCatalogState = 'idle' | 'loading' | 'ready' | 'unavailable';

function RoomSettingsSection({
  detail,
  onDetail,
}: {
  detail: CrewRoomDetail;
  onDetail?: (next: CrewRoomDetail) => void;
}) {
  const { room } = detail;
  const [providers, setProviders] = useState<ProviderInfo[]>([]);
  const [provider, setProvider] = useState(room.provider ?? '');
  const [model, setModel] = useState(room.model ?? '');
  const [models, setModels] = useState<RoomModelOption[]>([]);
  const [modelsState, setModelsState] = useState<ModelCatalogState>('idle');
  const [modelsError, setModelsError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const selectedProvider = provider.trim();
  // The provider the loaded catalog belongs to; lets a switch clear a model
  // that the new provider does not offer without touching the initial value.
  const lastProviderRef = useRef(selectedProvider);

  // Follow the stored override when the room or its saved values change; the
  // notice and error stay until the next save so "Saved." remains readable.
  useEffect(() => {
    setProvider(room.provider ?? '');
    setModel(room.model ?? '');
  }, [room.id, room.provider, room.model]);

  // The provider catalog is optional: without it the select still offers the
  // default and the model stays free text.
  useEffect(() => {
    let disposed = false;
    providerList()
      .then((rows) => {
        if (!disposed) setProviders(Array.isArray(rows) ? rows : []);
      })
      .catch(() => {
        /* keep the empty catalog; the controls still work */
      });
    return () => {
      disposed = true;
    };
  }, []);

  // The model options come from the selected provider's own catalog. A
  // provider with no selection has nothing to list; a failed listing falls
  // back to free text so an override can still be typed.
  useEffect(() => {
    if (selectedProvider === 'crew-local-claude') {
      setModels([]);
      setModelsState('ready');
      setModelsError(null);
      if (lastProviderRef.current !== selectedProvider) setModel('');
      lastProviderRef.current = selectedProvider;
      return;
    }
    if (!selectedProvider) {
      setModels([]);
      setModelsState('idle');
      setModelsError(null);
      lastProviderRef.current = '';
      return;
    }
    let disposed = false;
    setModelsState('loading');
    setModelsError(null);
    providerListModels(selectedProvider)
      .then((response) => {
        if (disposed) return;
        const rows = filterModelsForProvider(selectedProvider, response.models ?? []);
        setModels(rows);
        const listable = response.source !== 'error' && response.source !== 'unavailable';
        setModelsState(listable ? 'ready' : 'unavailable');
        setModelsError(listable ? null : (response.error ?? 'Models could not be listed.'));
        // Only a listed catalog can judge the model; a failure keeps the draft.
        if (listable && lastProviderRef.current !== selectedProvider) {
          lastProviderRef.current = selectedProvider;
          // A model from another provider does not survive the switch.
          setModel((current) => (current && !rows.some((row) => row.id === current) ? '' : current));
        }
      })
      .catch((cause: unknown) => {
        if (disposed) return;
        setModels([]);
        setModelsState('unavailable');
        setModelsError(errorMessage(cause, 'Models could not be listed.'));
      });
    return () => {
      disposed = true;
    };
  }, [selectedProvider]);

  const providerOptions = useMemo(() => {
    const seen = new Set<string>();
    const options = [{ value: 'crew-local-claude', label: 'Claude Code · local sign-in (text only)' }];
    seen.add('crew-local-claude');
    for (const info of providers) {
      const value = info.provider?.trim();
      if (!value || seen.has(value)) continue;
      seen.add(value);
      options.push({ value, label: info.name?.trim() || value });
    }
    const current = provider.trim();
    // A saved provider missing from the catalog still has to be selectable.
    if (current && !seen.has(current)) options.push({ value: current, label: current });
    return options;
  }, [providers, provider]);

  const modelOptions = useMemo(() => {
    if (selectedProvider === 'crew-local-claude') {
      return ['Sonnet', 'Opus', 'Haiku'].map((label) => ({ value: label.toLowerCase(), label }));
    }
    const seen = new Set<string>();
    const options: Array<{ value: string; label: string }> = [];
    for (const row of models) {
      const value = row.id?.trim();
      if (!value || seen.has(value)) continue;
      seen.add(value);
      options.push({ value, label: row.name?.trim() || value });
    }
    const current = model.trim();
    // While the catalog loads (or when it omits the saved model) keep the
    // current value visible instead of silently showing the default.
    if (current && !seen.has(current)) options.push({ value: current, label: current });
    return options;
  }, [models, model, selectedProvider]);

  const modelNeedsInput = Boolean(selectedProvider) && modelsState === 'unavailable';
  const modelHint = selectedProvider === 'crew-local-claude'
    ? 'Run claude auth login first. Claude receives the room prompt and context; only Aleph runs tools. Codex is disabled until its CLI can turn tools off.'
    : !selectedProvider
    ? 'Choose a provider to list its models.'
    : modelsState === 'loading'
      ? 'Loading models…'
      : modelsState === 'ready' && models.length === 0
        ? 'No models listed for this provider.'
        : modelsState === 'unavailable'
          ? (modelsError ?? 'Models could not be listed; type one instead.')
          : null;

  const apply = async (next: { provider: string | null; model: string | null }) => {
    if (!onDetail || saving) return;
    setSaving(true);
    setError(null);
    setNotice(null);
    try {
      const updated = await roomSettingsUpdate(room.id, next);
      onDetail({ ...detail, room: updated });
      setNotice(next.provider === null && next.model === null ? 'Cleared.' : 'Saved.');
    } catch (cause) {
      setError(errorMessage(cause, 'Could not update room settings.'));
    } finally {
      setSaving(false);
    }
  };

  const save = () => apply({ provider: provider.trim() || null, model: model.trim() || null });

  const clear = () => {
    setProvider('');
    setModel('');
    void apply({ provider: null, model: null });
  };

  return (
    <section className="haru-room-section" aria-label="Room settings">
      <h3 className="haru-room-section-title">Room settings</h3>
      <p className="haru-room-muted">
        Override the provider and model for this room's agents. Empty fields use the app default.
      </p>
      <div className="haru-room-field-row">
        <label className="haru-room-field">
          <span>Provider</span>
          <select aria-label="Room provider" value={provider} onChange={(event) => setProvider(event.target.value)}>
            <option value="">{PROVIDER_DEFAULT_LABEL}</option>
            {providerOptions.map((option) => (
              <option key={option.value} value={option.value}>
                {option.label}
              </option>
            ))}
          </select>
        </label>
        <label className="haru-room-field">
          <span>Model</span>
          {modelNeedsInput ? (
            <input
              type="text"
              aria-label="Room model"
              value={model}
              placeholder="Default model"
              spellCheck={false}
              onChange={(event) => setModel(event.target.value)}
            />
          ) : (
            <select
              aria-label="Room model"
              value={model}
              disabled={modelsState === 'loading'}
              onChange={(event) => setModel(event.target.value)}
            >
              <option value="">{selectedProvider === 'crew-local-claude' ? 'Default (Sonnet)' : MODEL_DEFAULT_LABEL}</option>
              {modelOptions.map((option) => (
                <option key={option.value} value={option.value}>
                  {option.label}
                </option>
              ))}
            </select>
          )}
          {modelHint ? <span className="haru-room-field-hint">{modelHint}</span> : null}
        </label>
      </div>
      <ModelSuggestions
        provider={provider}
        model={model}
        onPick={(nextProvider, nextModel) => {
          setProvider(nextProvider);
          setModel(nextModel);
        }}
      />
      <div className="haru-room-settings-actions">
        <button
          type="button"
          className="haru-room-btn haru-room-btn-primary"
          onClick={() => void save()}
          disabled={saving || !onDetail}
        >
          {saving ? 'Saving…' : 'Save'}
        </button>
        <button type="button" className="haru-room-btn" onClick={clear} disabled={saving || !onDetail}>
          Clear
        </button>
        {notice ? (
          <span className="haru-room-notice-inline" role="status">
            {notice}
          </span>
        ) : null}
        {error ? (
          <span className="haru-room-error" role="alert">
            {error}
          </span>
        ) : null}
      </div>
    </section>
  );
}

/* -- Conversation --------------------------------------------------------- */

/** Keep a transcript pinned to the newest row unless the reader scrolled up. */
const STICK_THRESHOLD_PX = 48;

/** Reply rows arrive on a poll, so they get a short, quiet entrance. */
const REPLY_ENTRANCE_EASE: [number, number, number, number] = [0.16, 1, 0.3, 1];

export function ConversationPanel({
  detail,
  botsById,
  onDetail,
  onStartNewChat,
  onOpenMember,
}: {
  detail: CrewRoomDetail;
  botsById?: Map<string, BotProfile>;
  onDetail: (next: CrewRoomDetail) => void;
  /** Start a fresh chat: a new direct chat for a DM, else the create-room flow. */
  onStartNewChat?: (member: CrewRoomMember | null) => void | Promise<void>;
  /** Open the right-side crew member inspector. */
  onOpenMember?: (member: CrewRoomMember) => void;
}) {
  const [draft, setDraft] = useState('');
  const [sending, setSending] = useState(false);
  const [startingChat, setStartingChat] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [caret, setCaret] = useState<number | null>(null);
  const [dismissedMentionStart, setDismissedMentionStart] = useState<number | null>(null);
  const [activeMentionIndex, setActiveMentionIndex] = useState(0);
  const [awayFromBottom, setAwayFromBottom] = useState(false);
  const threadRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLTextAreaElement | null>(null);
  const stickToBottomRef = useRef(true);
  const reduceMotion = useReducedMotion();

  // New rows fade in; rows already on screen (and first mounts, via
  // AnimatePresence initial={false}) never re-animate on a poll. Reduced motion
  // keeps the rows static.
  const entrance = reduceMotion
    ? {}
    : {
        initial: { opacity: 0, y: 6 },
        animate: { opacity: 1, y: 0 },
        transition: { duration: 0.18, ease: REPLY_ENTRANCE_EASE },
      };

  // A failed or cancelled room is closed: it cannot answer a new message, so
  // the composer is replaced instead of letting a send disappear silently.
  const deactivated = isRoomDeactivated(detail.room.status);
  const dmMember = directRoomMember(detail);
  const isDirectChat =
    dmMember !== null || Boolean(detail.room.is_direct) || directRoomParties(detail.room.name) !== null;

  const timeline = useMemo(() => buildConversationTimeline(detail.events), [detail.events]);
  const mention = mentionAt(draft, caret ?? draft.length);
  const mentionOpen = mention !== null && mention.start !== dismissedMentionStart;
  const candidates = useMemo(
    () => (mention && mentionOpen ? mentionCandidates(detail.members, mention.query) : []),
    [mention, mentionOpen, detail.members],
  );
  const activeIndex = candidates.length === 0 ? 0 : Math.min(activeMentionIndex, candidates.length - 1);
  const mentionTargets = useMemo(() => resolveMentionTargets(draft, detail.members), [draft, detail.members]);

  useEffect(() => {
    setActiveMentionIndex(0);
  }, [mention?.start, mention?.query]);

  const scrollToBottom = useCallback(() => {
    const thread = threadRef.current;
    if (!thread) return;
    thread.scrollTop = thread.scrollHeight;
    stickToBottomRef.current = true;
    setAwayFromBottom(false);
  }, []);

  useLayoutEffect(() => {
    if (!stickToBottomRef.current) return;
    const thread = threadRef.current;
    if (thread) thread.scrollTop = thread.scrollHeight;
  }, [timeline, sending]);

  // Grow with the draft up to a cap; no manual resize grip.
  useLayoutEffect(() => {
    const input = inputRef.current;
    if (!input) return;
    input.style.height = 'auto';
    if (input.scrollHeight > 0) {
      input.style.height = `${Math.min(input.scrollHeight, 140)}px`;
    }
  }, [draft]);

  const handleThreadScroll = useCallback(() => {
    const thread = threadRef.current;
    if (!thread) return;
    const distance = thread.scrollHeight - thread.scrollTop - thread.clientHeight;
    const stuck = distance <= STICK_THRESHOLD_PX;
    stickToBottomRef.current = stuck;
    setAwayFromBottom((previous) => (previous === !stuck ? previous : !stuck));
  }, []);

  const applyMention = useCallback(
    (member: CrewRoomMember) => {
      if (!mention) return;
      const end = typeof caret === 'number' ? Math.max(caret, mention.start + 1) : draft.length;
      const next = applyMemberMention(draft, mention.start, end, member);
      setDraft(next.value);
      setCaret(next.caret);
      // Stay closed on the just-inserted mention until the draft changes again.
      setDismissedMentionStart(mention.start);
      setActiveMentionIndex(0);
      const restore = () => {
        const input = inputRef.current;
        if (!input) return;
        input.focus();
        input.setSelectionRange(next.caret, next.caret);
      };
      if (typeof window.requestAnimationFrame === 'function') {
        window.requestAnimationFrame(restore);
      } else {
        restore();
      }
    },
    [mention, caret, draft],
  );

  const send = async () => {
    const content = draft.trim();
    if (!content || sending || deactivated) return;
    setSending(true);
    setError(null);
    try {
      await roomSendMessage(detail.room.id, content);
      setDraft((current) => (current.trim() === content ? '' : current));
      setCaret(0);
      setDismissedMentionStart(null);
      stickToBottomRef.current = true;
      const next = await roomGet(detail.room.id);
      onDetail(next);
    } catch (cause) {
      setError(errorMessage(cause, 'Could not send the message.'));
    } finally {
      setSending(false);
    }
  };

  const startNewChat = async () => {
    if (!onStartNewChat || startingChat) return;
    setStartingChat(true);
    try {
      await onStartNewChat(isDirectChat ? dmMember : null);
    } finally {
      setStartingChat(false);
    }
  };

  const handleComposerKeyDown = (event: ReactKeyboardEvent<HTMLTextAreaElement>) => {
    if (mentionOpen && candidates.length > 0) {
      if (event.key === 'ArrowDown') {
        event.preventDefault();
        setActiveMentionIndex((index) => (index + 1) % candidates.length);
        return;
      }
      if (event.key === 'ArrowUp') {
        event.preventDefault();
        setActiveMentionIndex((index) => (index - 1 + candidates.length) % candidates.length);
        return;
      }
      if (event.key === 'Enter' || event.key === 'Tab') {
        event.preventDefault();
        applyMention(candidates[activeIndex]);
        return;
      }
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        setDismissedMentionStart(mention?.start ?? null);
        return;
      }
    }
    if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
      event.preventDefault();
      void send();
    }
  };

  const renderEntry = (entry: RoomTimelineEntry) => {
    const { event } = entry;
    const author = senderLabelFor(event, detail.members);
    const own = isOwnRoomMessage(event);
    const avatarId = own ? null : eventAvatarId(event, detail.members);
    const stamp = timestampMeta(event.created_at_ms);
    const time = stamp ? (
      <time className="haru-room-message-time" dateTime={stamp.iso} title={stamp.label} aria-label={stamp.label}>
        {formatTimestamp(event.created_at_ms)}
      </time>
    ) : null;
    if (entry.kind === 'reply-pending') {
      return (
        <motion.li key={event.id} {...entrance} className="haru-room-status-row" data-tone="pending" role="status">
          {avatarId ? (
            <span className="haru-room-status-avatar" aria-hidden="true">
              <BotAvatar id={avatarId} size={22} running />
            </span>
          ) : null}
          <ProgressDots size={3} gap={2} />
          <span className="haru-room-status-text">{event.message || `${author} is replying…`}</span>
          {time}
        </motion.li>
      );
    }
    if (entry.kind === 'reply-failed') {
      return (
        <motion.li key={event.id} {...entrance} className="haru-room-status-row" data-tone="error" role="alert">
          {avatarId ? (
            <span className="haru-room-status-avatar" aria-hidden="true">
              <BotAvatar id={avatarId} size={22} />
            </span>
          ) : null}
          <PhosphorIcon icon={WarningCircleIcon} size={13} strokeWidth={1.7} color="currentColor" />
          <span className="haru-room-status-text">{event.message || `${author} could not reply.`}</span>
          {time}
        </motion.li>
      );
    }
    const kind = normalizeStatus(event.kind);
    const target = replyTargetLabelFor(event, detail.members);
    const targetMember = replyTargetMemberFor(event, detail.members);
    const targetUnavailable = targetMember !== null && memberIsUnavailable(targetMember);
    const messageAvatarId = kind === 'system' ? null : avatarId;
    const avatarMember = messageAvatarId ? memberFor(detail, messageAvatarId) : null;
    return (
      <motion.li
        key={event.id}
        {...entrance}
        className="haru-room-message"
        data-kind={kind}
        data-own={own}
        data-avatar={messageAvatarId ? 'true' : 'false'}
      >
        {messageAvatarId ? (
          onOpenMember && avatarMember ? (
            <button
              type="button"
              className="haru-room-message-avatar is-clickable"
              aria-label={`Open ${author} details`}
              title={`Open ${author} details`}
              onClick={() => onOpenMember(avatarMember)}
            >
              <BotAvatar id={messageAvatarId} size={28} />
            </button>
          ) : (
            <span className="haru-room-message-avatar" aria-hidden="true">
              <BotAvatar id={messageAvatarId} size={28} />
            </span>
          )
        ) : null}
        <div className="haru-room-message-head">
          {own ? null : <span className="haru-room-message-author">{author}</span>}
          {time}
          {kind === 'system' ? <span className="haru-room-badge">system</span> : null}
          {target ? (
            <span
              className="haru-room-message-target"
              data-unavailable={targetUnavailable ? 'true' : undefined}
              title={targetUnavailable ? UNAVAILABLE_HINT : undefined}
            >
              to {target}
            </span>
          ) : null}
        </div>
        <p className="haru-room-message-body">{event.message}</p>
      </motion.li>
    );
  };

  const mentionListOpen = mentionOpen && candidates.length > 0;

  return (
    <>
      <div className="haru-room-thread-wrap">
        <div
          ref={threadRef}
          className="haru-room-thread"
          role="log"
          aria-label="Room conversation"
          aria-live="polite"
          onScroll={handleThreadScroll}
        >
          {timeline.length === 0 && !sending ? (
            <EmptyPanel
              icon={ChatCircleDotsIcon}
              sentence="No messages yet."
              hint={deactivated ? 'This room ended without a conversation.' : 'Send a message to the room below.'}
            />
          ) : (
            <ul className="haru-room-messages">
              <AnimatePresence initial={false}>{timeline.map(renderEntry)}</AnimatePresence>
              {sending ? (
                <li className="haru-room-status-row" data-tone="pending" role="status">
                  <ProgressDots size={3} gap={2} />
                  <span className="haru-room-status-text">Sending…</span>
                </li>
              ) : null}
            </ul>
          )}
        </div>
        {awayFromBottom ? (
          <button type="button" className="haru-room-jump" onClick={scrollToBottom}>
            <PhosphorIcon icon={ArrowDownIcon} size={12} strokeWidth={2} color="currentColor" />
            Jump to latest
          </button>
        ) : null}
      </div>

      <div className="haru-room-composer-wrap">
        {deactivated ? (
          <div className="haru-room-deactivated">
            <div className="haru-room-deactivated-copy">
              <p className="haru-room-deactivated-title">
                <PhosphorIcon icon={ProhibitIcon} size={13} strokeWidth={1.8} color="currentColor" />
                Room deactivated
              </p>
              <p className="haru-room-deactivated-hint">
                This room has ended, so new messages cannot be answered here.
              </p>
            </div>
            {onStartNewChat ? (
              <button
                type="button"
                className="haru-room-btn haru-room-btn-primary"
                onClick={() => void startNewChat()}
                disabled={startingChat}
              >
                {startingChat ? 'Starting…' : isDirectChat && dmMember ? 'Start a new chat' : 'New room'}
              </button>
            ) : null}
          </div>
        ) : (
          <>
            {mentionListOpen ? (
              <ul
                className="haru-room-mentions"
                role="listbox"
                aria-label="Mention a member"
                id="haru-room-mention-list"
              >
                {candidates.map((member, index) => {
                  const name = memberDisplayName(member);
                  const selected = index === activeIndex;
                  return (
                    <li
                      key={member.bot_id}
                      id={`haru-room-mention-${member.bot_id}`}
                      role="option"
                      aria-selected={selected}
                      className={`haru-room-mention-option${selected ? ' is-active' : ''}`}
                      onMouseDown={(event) => {
                        event.preventDefault();
                        applyMention(member);
                      }}
                    >
                      <span className="haru-room-avatar" aria-hidden="true">
                        <BotAvatar
                          id={member.bot_id}
                          avatar={botsById?.get(member.bot_id)?.avatar}
                          size={20}
                        />
                      </span>
                      <span className="haru-room-mention-name">{name}</span>
                      {detail.room.lead_bot_id === member.bot_id ? <span className="haru-room-badge">Lead</span> : null}
                      <span className="haru-room-mention-meta">
                        <span className="haru-room-dot" data-tone={agentStatusTone(member.status)} aria-hidden="true" />
                        {member.role ? <span>{formatLabel(member.role)}</span> : null}
                        <span>{member.status || 'idle'}</span>
                      </span>
                    </li>
                  );
                })}
              </ul>
            ) : null}

            <form
              className="haru-room-composer"
              onSubmit={(event) => {
                event.preventDefault();
                void send();
              }}
            >
              <textarea
                ref={inputRef}
                className="haru-room-composer-input"
                aria-label="Message"
                aria-autocomplete="list"
                aria-expanded={mentionListOpen}
                aria-controls={mentionListOpen ? 'haru-room-mention-list' : undefined}
                aria-activedescendant={
                  mentionListOpen ? `haru-room-mention-${candidates[activeIndex].bot_id}` : undefined
                }
                placeholder="Message the room… @ to target a member"
                rows={1}
                value={draft}
                onChange={(event) => {
                  setDraft(event.target.value);
                  setCaret(event.target.selectionStart);
                  setDismissedMentionStart(null);
                }}
                onSelect={(event) => setCaret(event.currentTarget.selectionStart)}
                onKeyDown={handleComposerKeyDown}
              />
              <button
                type="submit"
                className="haru-room-send"
                aria-label="Send message"
                title="Send message"
                disabled={sending || draft.trim().length === 0}
              >
                <PhosphorIcon icon={PaperPlaneRightIcon} size={15} strokeWidth={1.8} color="currentColor" />
              </button>
            </form>
            {mentionTargets.length > 0 ? (
              <p
                className="haru-room-target"
                aria-live="polite"
                data-unavailable={mentionTargets.some(memberIsUnavailable) ? 'true' : undefined}
                title={mentionTargets.some(memberIsUnavailable) ? UNAVAILABLE_HINT : undefined}
              >
                To <strong>{mentionTargets.map(memberDisplayName).join(', ')}</strong>
              </p>
            ) : null}
            {error ? (
              <p className="haru-room-error" role="alert">
                {error}
              </p>
            ) : null}
          </>
        )}
      </div>
    </>
  );
}

/* -- Agents --------------------------------------------------------------- */

export function AgentsPanel({
  detail,
  botsById,
  onOpenMember,
}: {
  detail: CrewRoomDetail;
  botsById?: Map<string, BotProfile>;
  onOpenMember?: (member: CrewRoomMember) => void;
}) {
  if (detail.members.length === 0) {
    return (
      <EmptyPanel
        icon={UsersThreeIcon}
        sentence="No agents in this room yet."
        hint="Members assigned to this room will appear here."
      />
    );
  }
  return (
    <ul className="haru-room-agent-list" aria-label="Room agents">
      {detail.members.map((member) => {
        const activeTasks = detail.tasks.filter(
          (task) => task.assigned_bot_id === member.bot_id && isTaskRunning(task),
        );
        const name = memberDisplayName(member);
        const isLead = Boolean(detail.room.lead_bot_id && detail.room.lead_bot_id === member.bot_id);
        const unavailable = memberIsUnavailable(member);
        return (
          <li
            key={member.bot_id}
            className="haru-room-agent"
            data-unavailable={unavailable ? 'true' : undefined}
            title={unavailable ? UNAVAILABLE_HINT : undefined}
          >
            {onOpenMember && !unavailable ? (
              <button
                type="button"
                className="haru-room-avatar is-clickable"
                aria-label={`Open ${name} details`}
                title={`Open ${name} details`}
                onClick={() => onOpenMember(member)}
              >
                <BotAvatar
                  id={member.bot_id}
                  avatar={botsById?.get(member.bot_id)?.avatar}
                  size={28}
                />
              </button>
            ) : (
              <span className="haru-room-avatar" aria-hidden="true">
                <BotAvatar
                  id={member.bot_id}
                  avatar={botsById?.get(member.bot_id)?.avatar}
                  size={28}
                />
              </span>
            )}
            <div className="haru-room-agent-body">
              <div className="haru-room-agent-top">
                <span className="haru-room-agent-name">{name}</span>
                {isLead ? <span className="haru-room-badge">Lead</span> : null}
                <StatusBadge label={member.role || 'member'} tone="idle" dot={false} />
                {unavailable ? (
                  <span className="haru-room-badge" data-tone="unavailable">
                    Unavailable
                  </span>
                ) : (
                  <StatusBadge label={member.status || 'idle'} tone={agentStatusTone(member.status)} />
                )}
              </div>
              <div className="haru-room-agent-meta">
                <span className="haru-room-agent-id">{member.bot_id}</span>
                <span>
                  {activeTasks.length} active task{activeTasks.length === 1 ? '' : 's'}
                </span>
              </div>
              {activeTasks.length > 0 ? (
                <ul className="haru-room-agent-tasks">
                  {activeTasks.map((task) => (
                    <li key={task.id}>{task.title}</li>
                  ))}
                </ul>
              ) : null}
            </div>
          </li>
        );
      })}
    </ul>
  );
}

/* -- Tasks ---------------------------------------------------------------- */

export function TasksPanel({
  detail,
  onTaskSaved,
}: {
  detail: CrewRoomDetail;
  onTaskSaved: (task: CrewRoomTask) => void;
}) {
  const [selectedTaskId, setSelectedTaskId] = useState<string | null>(null);
  const [addOpen, setAddOpen] = useState(false);
  const [title, setTitle] = useState('');
  const [prompt, setPrompt] = useState('');
  const [assignee, setAssignee] = useState('');
  const [priority, setPriority] = useState('');
  const [dependsOn, setDependsOn] = useState<string[]>([]);
  const [saving, setSaving] = useState(false);
  const [updating, setUpdating] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const ordered = useMemo(() => orderTasksByDependency(detail.tasks), [detail.tasks]);
  const selected = detail.tasks.find((task) => task.id === selectedTaskId) ?? null;
  const taskTitleFor = (id: string) => detail.tasks.find((task) => task.id === id)?.title ?? id;

  const submitNew = async () => {
    const trimmedTitle = title.trim();
    const trimmedPrompt = prompt.trim();
    if (!trimmedTitle) {
      setError('Give the task a title.');
      return;
    }
    if (!trimmedPrompt) {
      setError('Describe what the task should do.');
      return;
    }
    setSaving(true);
    setError(null);
    setNotice(null);
    try {
      const created = await roomTaskCreate(detail.room.id, {
        title: trimmedTitle,
        prompt: trimmedPrompt,
        assigned_bot_id: assignee || null,
        depends_on: dependsOn,
        priority: priority || null,
      });
      onTaskSaved(created);
      setSelectedTaskId(created.id);
      setTitle('');
      setPrompt('');
      setAssignee('');
      setPriority('');
      setDependsOn([]);
      setAddOpen(false);
      setNotice('Task added.');
    } catch (cause) {
      setError(errorMessage(cause, 'Could not add the task.'));
    } finally {
      setSaving(false);
    }
  };

  const updateTask = async (task: CrewRoomTask, patch: CrewRoomTaskPatch) => {
    setUpdating(true);
    setError(null);
    setNotice(null);
    try {
      const updated = await roomTaskUpdate(detail.room.id, task.id, patch);
      onTaskSaved(updated);
      setNotice('Task updated.');
    } catch (cause) {
      setError(errorMessage(cause, 'Could not update the task.'));
    } finally {
      setUpdating(false);
    }
  };

  const selectedStatusOptions = selected
    ? TASK_STATUS_OPTIONS.includes(selected.status)
      ? TASK_STATUS_OPTIONS
      : [selected.status, ...TASK_STATUS_OPTIONS]
    : TASK_STATUS_OPTIONS;
  const selectedAssigneeKnown =
    !selected?.assigned_bot_id || detail.members.some((member) => member.bot_id === selected.assigned_bot_id);
  // A dead bot cannot take work, so it is never offered - but a task already
  // assigned to one keeps showing that assignment.
  const assignableMembers = availableMembers(detail.members);
  const selectedAssigneeMember = memberFor(detail, selected?.assigned_bot_id);
  const selectedAssigneeUnavailable =
    selectedAssigneeMember !== null && memberIsUnavailable(selectedAssigneeMember);

  return (
    <>
      <div className="haru-room-section-head">
        <h3 className="haru-room-section-title">Tasks</h3>
        <button
          type="button"
          className="haru-room-btn"
          aria-label="Add task"
          onClick={() => setAddOpen((open) => !open)}
        >
          <PhosphorIcon icon={PlusIcon} size={13} strokeWidth={2} color="currentColor" />
          Add task
        </button>
      </div>

      {error ? (
        <p className="haru-room-error" role="alert">
          {error}
        </p>
      ) : null}
      {notice ? (
        <p className="haru-room-notice-inline" role="status">
          {notice}
        </p>
      ) : null}

      {addOpen ? (
        <form
          className="haru-room-form"
          aria-label="New task"
          onSubmit={(event) => {
            event.preventDefault();
            void submitNew();
          }}
        >
          <label className="haru-room-field">
            <span>Title</span>
            <input
              type="text"
              aria-label="New task title"
              value={title}
              onChange={(event) => setTitle(event.target.value)}
              placeholder="Add parser tests"
            />
          </label>
          <label className="haru-room-field">
            <span>Prompt</span>
            <textarea
              aria-label="New task prompt"
              rows={3}
              value={prompt}
              onChange={(event) => setPrompt(event.target.value)}
              placeholder="What should the assigned agent do?"
            />
          </label>
          <div className="haru-room-field-row">
            <label className="haru-room-field">
              <span>Assignee</span>
              <select
                aria-label="New task assignee"
                value={assignee}
                onChange={(event) => setAssignee(event.target.value)}
              >
                <option value="">Unassigned</option>
                {assignableMembers.map((member) => (
                  <option key={member.bot_id} value={member.bot_id}>
                    {memberOptionLabel(member)}
                  </option>
                ))}
              </select>
            </label>
            <label className="haru-room-field">
              <span>Priority</span>
              <select
                aria-label="New task priority"
                value={priority}
                onChange={(event) => setPriority(event.target.value)}
              >
                {TASK_PRIORITY_OPTIONS.map((option) => (
                  <option key={option.value} value={option.value}>
                    {option.label}
                  </option>
                ))}
              </select>
            </label>
          </div>
          {detail.tasks.length > 0 ? (
            <label className="haru-room-field">
              <span>Depends on</span>
              <select
                aria-label="New task dependencies"
                multiple
                value={dependsOn}
                onChange={(event) => setDependsOn(Array.from(event.target.selectedOptions, (option) => option.value))}
              >
                {detail.tasks.map((task) => (
                  <option key={task.id} value={task.id}>
                    {task.title}
                  </option>
                ))}
              </select>
            </label>
          ) : null}
          <div className="haru-room-dialog-actions">
            <button type="button" className="haru-room-btn" onClick={() => setAddOpen(false)} disabled={saving}>
              Cancel
            </button>
            <button type="submit" className="haru-room-btn haru-room-btn-primary" disabled={saving}>
              {saving ? 'Creating…' : 'Create task'}
            </button>
          </div>
        </form>
      ) : null}

      {ordered.length === 0 ? (
        <EmptyPanel
          icon={ListChecksIcon}
          sentence="No tasks yet."
          hint="Add a task or delegate the room to let the lead plan work."
        />
      ) : (
        <ul className="haru-room-task-list" aria-label="Room tasks">
          {ordered.map((task) => {
            const isSelected = task.id === selectedTaskId;
            const deps = task.depends_on ?? [];
            const priorityLabel = formatPriority(task.priority);
            return (
              <li key={task.id}>
                <button
                  type="button"
                  className={`haru-room-task-row${isSelected ? ' is-selected' : ''}`}
                  aria-current={isSelected ? 'true' : undefined}
                  onClick={() => setSelectedTaskId(task.id)}
                >
                  <span className="haru-room-task-top">
                    <StatusBadge label={task.status} tone={taskStatusTone(task.status)} />
                    <span className="haru-room-task-title">{task.title}</span>
                    {priorityLabel ? <span className="haru-room-badge">{priorityLabel}</span> : null}
                  </span>
                  <span className="haru-room-task-meta">
                    <MemberChip
                      detail={detail}
                      botId={task.assigned_bot_id}
                      className="haru-room-task-assignee"
                    />
                    {deps.map((dep) => (
                      <span key={dep} className="haru-room-dep">
                        Depends on {taskTitleFor(dep)}
                      </span>
                    ))}
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
      )}

      {selected ? (
        <section className="haru-room-task-detail" aria-label="Task details">
          <div className="haru-room-section-head">
            <h3 className="haru-room-section-title">Task details</h3>
            <StatusBadge label={selected.status} tone={taskStatusTone(selected.status)} />
          </div>
          <div className="haru-room-task-detail-title">{selected.title}</div>
          <div className="haru-room-field-row">
            <label className="haru-room-field">
              <span>Status</span>
              <select
                aria-label="Task status"
                value={selected.status}
                disabled={updating}
                onChange={(event) => void updateTask(selected, { status: event.target.value })}
              >
                {selectedStatusOptions.map((status) => (
                  <option key={status} value={status}>
                    {formatLabel(status)}
                  </option>
                ))}
              </select>
            </label>
            <label className="haru-room-field">
              <span>Assignee</span>
              <select
                aria-label="Task assignee"
                value={selected.assigned_bot_id ?? ''}
                disabled={updating}
                onChange={(event) =>
                  // Empty string clears the assignment on the backend; null
                  // would be treated as "leave unchanged".
                  void updateTask(selected, { assigned_bot_id: event.target.value })
                }
              >
                <option value="">Unassigned</option>
                {assignableMembers.map((member) => (
                  <option key={member.bot_id} value={member.bot_id}>
                    {memberOptionLabel(member)}
                  </option>
                ))}
                {!selectedAssigneeKnown && selected.assigned_bot_id ? (
                  <option value={selected.assigned_bot_id}>{selected.assigned_bot_id}</option>
                ) : null}
                {selectedAssigneeUnavailable && selected.assigned_bot_id ? (
                  <option value={selected.assigned_bot_id}>
                    {memberDisplayName(selectedAssigneeMember)} · Unavailable
                  </option>
                ) : null}
              </select>
            </label>
          </div>
          <div className="haru-room-section">
            <span className="haru-room-section-title">Prompt</span>
            <pre className="haru-room-task-detail-prompt">{selected.prompt}</pre>
          </div>
          {(selected.depends_on ?? []).length > 0 ? (
            <div className="haru-room-section">
              <span className="haru-room-section-title">Depends on</span>
              <div className="haru-room-task-meta">
                {(selected.depends_on ?? []).map((dep) => (
                  <span key={dep} className="haru-room-dep">
                    {taskTitleFor(dep)}
                  </span>
                ))}
              </div>
            </div>
          ) : null}
          {selected.result ? (
            <div className="haru-room-section">
              <span className="haru-room-section-title">Result</span>
              <div className="haru-room-task-output">{selected.result}</div>
            </div>
          ) : null}
          {selected.evidence ? (
            <div className="haru-room-section">
              <span className="haru-room-section-title">Evidence</span>
              <pre className="haru-room-evidence">{selected.evidence}</pre>
            </div>
          ) : null}
          {selected.error ? (
            <div className="haru-room-section">
              <span className="haru-room-section-title">Error</span>
              <p className="haru-room-error">{selected.error}</p>
            </div>
          ) : null}
        </section>
      ) : null}
    </>
  );
}

/* -- Changes -------------------------------------------------------------- */

export function ChangesPanel({
  detail,
  onChanges,
}: {
  detail: CrewRoomDetail;
  onChanges: (roomId: string, changes: CrewRoomChange[]) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = async () => {
    setBusy(true);
    setError(null);
    try {
      const changes = await roomChangesRefresh(detail.room.id);
      onChanges(detail.room.id, Array.isArray(changes) ? changes : []);
    } catch (cause) {
      setError(errorMessage(cause, 'Could not refresh changes.'));
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <div className="haru-room-section-head">
        <h3 className="haru-room-section-title">Changes</h3>
        <button
          type="button"
          className="haru-room-btn"
          aria-label="Refresh changes"
          disabled={busy}
          onClick={() => void refresh()}
        >
          <PhosphorIcon icon={ArrowClockwiseIcon} size={13} strokeWidth={1.8} color="currentColor" />
          Refresh
        </button>
      </div>
      {error ? (
        <p className="haru-room-error" role="alert">
          {error}
        </p>
      ) : null}
      {detail.changes.length === 0 ? (
        <EmptyPanel
          icon={GitDiffIcon}
          sentence="No file changes yet."
          hint="Changes made by room tasks will appear here."
        />
      ) : (
        <ul className="haru-room-change-list" aria-label="Room changes">
          {detail.changes.map((change) => (
            <li key={change.id} className="haru-room-change-row">
              <span className="haru-room-badge">{formatLabel(change.action)}</span>
              <span className="haru-room-change-path" title={change.file_path}>
                {change.file_path}
              </span>
              {change.conflict ? <span className="haru-room-conflict">conflict</span> : null}
              <span className="haru-room-add">+{change.additions ?? 0}</span>
              <span className="haru-room-del">-{change.deletions ?? 0}</span>
            </li>
          ))}
        </ul>
      )}
    </>
  );
}

/* -- Verification --------------------------------------------------------- */

export function VerificationPanel({
  detail,
  onDetail,
}: {
  detail: CrewRoomDetail;
  onDetail: (next: CrewRoomDetail) => void;
}) {
  const [kind, setKind] = useState(VERIFICATION_KINDS[0]);
  const [status, setStatus] = useState(VERIFICATION_STATUSES[2]);
  const [summary, setSummary] = useState('');
  const [evidence, setEvidence] = useState('');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const verifications = useMemo(
    () => [...detail.verifications].sort((a, b) => b.created_at_ms - a.created_at_ms),
    [detail.verifications],
  );

  const submit = async () => {
    const trimmedSummary = summary.trim();
    if (!trimmedSummary) {
      setError('Add a verification summary.');
      return;
    }
    setSaving(true);
    setError(null);
    setNotice(null);
    try {
      const next = await roomVerify(detail.room.id, {
        kind,
        status,
        summary: trimmedSummary,
        evidence: evidence.trim() || null,
      });
      onDetail(next);
      setSummary('');
      setEvidence('');
      setNotice('Verification recorded.');
    } catch (cause) {
      setError(errorMessage(cause, 'Could not record the verification.'));
    } finally {
      setSaving(false);
    }
  };

  return (
    <>
      <div className="haru-room-section-head">
        <h3 className="haru-room-section-title">Verification</h3>
      </div>
      {verifications.length === 0 ? (
        <EmptyPanel
          icon={ShieldCheckIcon}
          sentence="No verifications recorded yet."
          hint="Record a test, build, diagnostics or review result below."
        />
      ) : (
        <ul className="haru-room-verification-list" aria-label="Room verifications">
          {verifications.map((entry) => {
            const tone = verificationStatusTone(entry.status);
            const time = formatTimestamp(entry.created_at_ms);
            return (
              <li key={entry.id} className="haru-room-verification-row">
                <div className="haru-room-verification-head">
                  <StatusBadge label={formatLabel(entry.kind)} tone="idle" dot={false} />
                  <StatusBadge label={entry.status} tone={tone} />
                  {time ? <span className="haru-room-verification-time">{time}</span> : null}
                </div>
                <p className="haru-room-verification-summary">{entry.summary}</p>
                {entry.evidence ? <pre className="haru-room-evidence">{entry.evidence}</pre> : null}
                {entry.task_id ? <span className="haru-room-muted">Task {entry.task_id}</span> : null}
              </li>
            );
          })}
        </ul>
      )}

      <form
        className="haru-room-form"
        aria-label="Record verification"
        onSubmit={(event) => {
          event.preventDefault();
          void submit();
        }}
      >
        <div className="haru-room-field-row">
          <label className="haru-room-field">
            <span>Kind</span>
            <select aria-label="Verification kind" value={kind} onChange={(event) => setKind(event.target.value)}>
              {VERIFICATION_KINDS.map((entry) => (
                <option key={entry} value={entry}>
                  {formatLabel(entry)}
                </option>
              ))}
            </select>
          </label>
          <label className="haru-room-field">
            <span>Status</span>
            <select aria-label="Verification status" value={status} onChange={(event) => setStatus(event.target.value)}>
              {VERIFICATION_STATUSES.map((entry) => (
                <option key={entry} value={entry}>
                  {formatLabel(entry)}
                </option>
              ))}
            </select>
          </label>
        </div>
        <label className="haru-room-field">
          <span>Summary</span>
          <input
            type="text"
            aria-label="Verification summary"
            value={summary}
            onChange={(event) => setSummary(event.target.value)}
            placeholder="Tests pass on the release branch"
          />
        </label>
        <label className="haru-room-field">
          <span>Evidence</span>
          <textarea
            aria-label="Verification evidence"
            rows={2}
            value={evidence}
            onChange={(event) => setEvidence(event.target.value)}
            placeholder="Command output, links or notes"
          />
        </label>
        {error ? (
          <p className="haru-room-error" role="alert">
            {error}
          </p>
        ) : null}
        {notice ? (
          <p className="haru-room-notice-inline" role="status">
            {notice}
          </p>
        ) : null}
        <div className="haru-room-dialog-actions">
          <button type="submit" className="haru-room-btn haru-room-btn-primary" disabled={saving}>
            {saving ? 'Recording…' : 'Record verification'}
          </button>
        </div>
      </form>
    </>
  );
}

/* -- Activity ------------------------------------------------------------- */

function activityIcon(kind: string): Icon {
  const normalized = normalizeStatus(kind);
  if (isConversationEvent(normalized)) return ChatCircleDotsIcon;
  if (normalized.includes('task')) return ListChecksIcon;
  if (normalized.includes('verif')) return ShieldCheckIcon;
  if (normalized.includes('change') || normalized.includes('file')) return GitDiffIcon;
  if (normalized.includes('error') || normalized.includes('fail') || normalized.includes('block')) {
    return WarningCircleIcon;
  }
  if (normalized.includes('complete') || normalized.includes('done')) return CheckCircleIcon;
  if (normalized.includes('cancel')) return XCircleIcon;
  return ClockCounterClockwiseIcon;
}

function eventLabel(event: CrewRoomEvent, detail: CrewRoomDetail): string {
  const normalized = normalizeStatus(event.kind);
  if (normalized === 'system') return 'System';
  if (!event.bot_id) return 'You';
  return memberLabelFor(detail, event.bot_id);
}

export function ActivityPanel({ detail }: { detail: CrewRoomDetail }) {
  const events = useMemo(() => [...detail.events].sort((a, b) => b.created_at_ms - a.created_at_ms), [detail.events]);
  if (events.length === 0) {
    return (
      <EmptyPanel icon={ClockCounterClockwiseIcon} sentence="No activity yet." hint="Room events will show up here." />
    );
  }
  return (
    <ul className="haru-room-activity" aria-label="Room activity">
      {events.map((event) => {
        const IconComponent = activityIcon(event.kind);
        const time = formatTimestamp(event.created_at_ms);
        const label = formatLabel(event.kind);
        const actor = eventLabel(event, detail);
        return (
          <li key={event.id} className="haru-room-activity-item">
            <span className="haru-room-activity-icon" aria-hidden="true">
              <PhosphorIcon icon={IconComponent} size={14} strokeWidth={1.6} color="currentColor" />
            </span>
            <div className="haru-room-activity-body">
              <div className="haru-room-activity-head">
                <span className="haru-room-activity-kind">{label}</span>
                {time ? <span className="haru-room-activity-time">{time}</span> : null}
              </div>
              <p className="haru-room-activity-message">{event.message}</p>
              <div className="haru-room-activity-meta">
                <span>{actor}</span>
                {event.task_id ? <span>Task {event.task_id}</span> : null}
              </div>
            </div>
          </li>
        );
      })}
    </ul>
  );
}

/* -- Artifacts ------------------------------------------------------------ */

export function ArtifactsPanel({ detail, onOpenArtifacts }: { detail: CrewRoomDetail; onOpenArtifacts: () => void }) {
  if (detail.artifacts.length === 0) {
    return (
      <EmptyPanel
        icon={CubeIcon}
        sentence="No artifacts attached."
        hint="Artifacts created in this room will appear here."
      />
    );
  }
  return (
    <>
      <div className="haru-room-section-head">
        <h3 className="haru-room-section-title">Artifacts</h3>
        <button type="button" className="haru-room-btn" onClick={onOpenArtifacts}>
          <PhosphorIcon icon={PaintBrushIcon} size={13} strokeWidth={1.7} color="currentColor" />
          Open Artifacts
          <PhosphorIcon icon={ArrowRightIcon} size={12} strokeWidth={1.8} color="currentColor" />
        </button>
      </div>
      <ul className="haru-room-artifact-list" aria-label="Room artifacts">
        {detail.artifacts.map((artifact) => (
          <li key={artifact.id} className="haru-room-artifact-row">
            <span className="haru-room-artifact-title">{artifact.title}</span>
            <span className="haru-room-badge">{formatLabel(artifact.type)}</span>
            <span className="haru-room-badge">{artifact.renderer}</span>
            <span className="haru-room-artifact-version">v{artifact.version}</span>
          </li>
        ))}
      </ul>
    </>
  );
}
