import type { CrewRoom, CrewRoomDetail, CrewRoomEvent, CrewRoomMember, CrewRoomTask } from '../../lib/api/crewRooms';

export type RoomStatusFilter = 'All' | 'Running' | 'Blocked' | 'Verifying' | 'Completed' | 'Failed';

export const ROOM_STATUS_FILTERS: readonly RoomStatusFilter[] = [
  'All',
  'Running',
  'Blocked',
  'Verifying',
  'Completed',
  'Failed',
];

export type RoomTone = 'running' | 'blocked' | 'verifying' | 'completed' | 'failed' | 'cancelled' | 'idle';

export type RoomTabId =
  'overview' | 'conversation' | 'agents' | 'tasks' | 'changes' | 'verification' | 'activity' | 'artifacts';

export const ROOM_TABS: readonly { id: RoomTabId; label: string }[] = [
  { id: 'overview', label: 'Overview' },
  { id: 'conversation', label: 'Conversation' },
  { id: 'agents', label: 'Agents' },
  { id: 'tasks', label: 'Tasks' },
  { id: 'changes', label: 'Changes' },
  { id: 'verification', label: 'Verification' },
  { id: 'activity', label: 'Activity' },
  { id: 'artifacts', label: 'Artifacts' },
];

/** Tabs that stay on the details nav; the rest live behind "More". */
export const ROOM_PRIMARY_TAB_IDS: readonly RoomTabId[] = ['overview', 'conversation', 'tasks', 'agents'];

export const ROOM_MORE_TAB_IDS: readonly RoomTabId[] = ['changes', 'verification', 'activity', 'artifacts'];

/** Mirrors the backend's accepted room kinds. */
export const ROOM_KINDS: readonly { value: string; label: string }[] = [
  { value: 'feature', label: 'Feature' },
  { value: 'repair', label: 'Repair' },
  { value: 'research', label: 'Research' },
  { value: 'automation', label: 'Automation' },
  { value: 'general', label: 'General' },
];

/** Mirrors the backend's task statuses. */
export const TASK_STATUS_OPTIONS: readonly string[] = [
  'queued',
  'ready',
  'running',
  'completed',
  'failed',
  'cancelled',
  'blocked',
];

export const VERIFICATION_KINDS: readonly string[] = ['test', 'build', 'diagnostics', 'review'];
export const VERIFICATION_STATUSES: readonly string[] = ['passed', 'failed', 'pending'];

export const TASK_PRIORITY_OPTIONS: readonly { value: string; label: string }[] = [
  { value: '', label: 'Normal' },
  { value: 'low', label: 'Low' },
  { value: 'high', label: 'High' },
  { value: 'urgent', label: 'Urgent' },
];

export function errorMessage(cause: unknown, fallback: string): string {
  if (cause instanceof Error && cause.message) return cause.message;
  if (typeof cause === 'string' && cause) return cause;
  if (cause && typeof cause === 'object' && 'message' in cause) {
    const value = (cause as { message?: unknown }).message;
    if (typeof value === 'string' && value) return value;
  }
  return fallback;
}

export function normalizeStatus(status: string | null | undefined): string {
  return (status ?? '').trim().toLowerCase();
}

export function formatPriority(priority: number | string | null | undefined): string | null {
  if (priority === null || priority === undefined || priority === '') return null;
  if (typeof priority === 'string') {
    const trimmed = priority.trim();
    if (!trimmed) return null;
    if (/^-?\d+$/.test(trimmed)) return formatPriority(Number(trimmed));
    return formatLabel(trimmed);
  }
  if (!Number.isFinite(priority) || priority === 0) return null;
  if (priority >= 30) return 'Urgent';
  if (priority >= 20) return 'High';
  if (priority >= 10) return 'Normal';
  return 'Low';
}

export function formatLabel(value: string | null | undefined): string {
  const raw = (value ?? '').trim();
  if (!raw) return 'Unknown';
  return raw.replace(/[_-]+/g, ' ').replace(/\b\w/g, (letter) => letter.toUpperCase());
}

export function roomStatusTone(status: string | null | undefined): RoomTone {
  switch (normalizeStatus(status)) {
    case 'running':
    case 'active':
    case 'in_progress':
    case 'planning':
    case 'delegating':
    case 'queued':
      return 'running';
    case 'blocked':
    case 'needs_input':
    case 'waiting':
      return 'blocked';
    case 'verifying':
    case 'reviewing':
      return 'verifying';
    case 'completed':
    case 'complete':
    case 'done':
    case 'succeeded':
      return 'completed';
    case 'failed':
    case 'error':
      return 'failed';
    case 'cancelled':
    case 'canceled':
    case 'stopped':
      return 'cancelled';
    default:
      return 'idle';
  }
}

export function taskStatusTone(status: string | null | undefined): RoomTone {
  switch (normalizeStatus(status)) {
    case 'running':
    case 'in_progress':
    case 'active':
      return 'running';
    case 'blocked':
      return 'blocked';
    case 'verifying':
      return 'verifying';
    case 'done':
    case 'completed':
    case 'succeeded':
      return 'completed';
    case 'failed':
    case 'error':
      return 'failed';
    case 'cancelled':
    case 'canceled':
      return 'cancelled';
    default:
      return 'idle';
  }
}

export function agentStatusTone(status: string | null | undefined): RoomTone {
  switch (normalizeStatus(status)) {
    case 'active':
    case 'running':
    case 'working':
    case 'busy':
      return 'running';
    case 'blocked':
    case 'waiting':
      return 'blocked';
    case 'verifying':
      return 'verifying';
    case 'done':
    case 'completed':
      return 'completed';
    case 'failed':
    case 'error':
      return 'failed';
    default:
      return 'idle';
  }
}

export function verificationStatusTone(status: string | null | undefined): RoomTone {
  switch (normalizeStatus(status)) {
    case 'passed':
    case 'pass':
    case 'ok':
      return 'completed';
    case 'failed':
    case 'fail':
    case 'error':
      return 'failed';
    case 'pending':
    case 'running':
      return 'verifying';
    default:
      return 'idle';
  }
}

export function matchesStatusFilter(status: string, filter: RoomStatusFilter): boolean {
  if (filter === 'All') return true;
  const tone = roomStatusTone(status);
  switch (filter) {
    case 'Running':
      return tone === 'running';
    case 'Blocked':
      return tone === 'blocked';
    case 'Verifying':
      return tone === 'verifying';
    case 'Completed':
      return tone === 'completed';
    case 'Failed':
      return tone === 'failed';
    default:
      return true;
  }
}

export function filterRooms(rooms: CrewRoom[], query: string, statusFilter: RoomStatusFilter): CrewRoom[] {
  const needle = query.trim().toLowerCase();
  return [...rooms]
    .filter((room) => matchesStatusFilter(room.status, statusFilter))
    .filter((room) => {
      if (!needle) return true;
      return [room.name, room.objective, room.latest_update ?? '', room.workspace_dir ?? ''].some((value) =>
        value.toLowerCase().includes(needle),
      );
    })
    .sort((a, b) => (b.updated_at_ms ?? 0) - (a.updated_at_ms ?? 0));
}

export function clampProgress(progress: number | null | undefined): number {
  if (typeof progress !== 'number' || !Number.isFinite(progress)) return 0;
  return Math.max(0, Math.min(100, Math.round(progress)));
}

export function isTaskDone(task: CrewRoomTask): boolean {
  return taskStatusTone(task.status) === 'completed';
}

export function isTaskRunning(task: CrewRoomTask): boolean {
  return taskStatusTone(task.status) === 'running';
}

export function isRoomActive(status: string | null | undefined): boolean {
  const tone = roomStatusTone(status);
  return tone === 'running' || tone === 'verifying';
}

/** A room that has ended: no Cancel, no fresh delegation work. */
export function isRoomTerminal(status: string | null | undefined): boolean {
  const tone = roomStatusTone(status);
  return tone === 'completed' || tone === 'failed' || tone === 'cancelled';
}

/**
 * A room that can no longer take replies: its run failed or was cancelled.
 * `completed` is terminal for the work, but the conversation stays readable,
 * so it is not deactivated.
 */
export function isRoomDeactivated(status: string | null | undefined): boolean {
  const tone = roomStatusTone(status);
  return tone === 'failed' || tone === 'cancelled';
}

/**
 * Human label for a room status. The `cancelled` family reads as
 * "Deactivated" because the room is closed, not because one operation was
 * stopped; every other status keeps its plain title-cased name.
 */
export function roomStatusLabel(status: string | null | undefined): string {
  if (roomStatusTone(status) === 'cancelled') return 'Deactivated';
  return formatLabel(status);
}

/** Poll only while the room or one of its tasks is still moving. */
export function shouldPollRoom(detail: CrewRoomDetail | null): boolean {
  if (!detail) return false;
  return isRoomActive(detail.room.status) || detail.tasks.some(isTaskRunning);
}

export function orderTasksByDependency(tasks: CrewRoomTask[]): CrewRoomTask[] {
  const byId = new Map(tasks.map((task) => [task.id, task]));
  const placed = new Set<string>();
  const remaining = [...tasks];
  const ordered: CrewRoomTask[] = [];
  let moved = true;
  while (remaining.length > 0 && moved) {
    moved = false;
    for (let index = 0; index < remaining.length;) {
      const task = remaining[index];
      const deps = (task.depends_on ?? []).filter((dep) => byId.has(dep));
      if (deps.every((dep) => placed.has(dep))) {
        ordered.push(task);
        placed.add(task.id);
        remaining.splice(index, 1);
        moved = true;
      } else {
        index += 1;
      }
    }
  }
  return [...ordered, ...remaining];
}

export function memberDisplayName(member: CrewRoomMember): string {
  const name = member.name?.trim();
  return name || member.bot_id;
}

/**
 * A member plus the backend's availability flag. It is serde-defaulted on the
 * wire, so an older payload without it reads as available.
 */
export type RoomMember = CrewRoomMember & { unavailable?: boolean };

/** True when the member's bot profile no longer resolves. */
export function memberIsUnavailable(member: CrewRoomMember): boolean {
  return (member as RoomMember).unavailable === true;
}

/** Members that can still take work or reply; unavailable ones stay listed. */
export function availableMembers(members: CrewRoomMember[]): CrewRoomMember[] {
  return members.filter((member) => !memberIsUnavailable(member));
}

/** The member a bot id belongs to, when the room still lists them. */
export function memberFor(
  detail: CrewRoomDetail,
  botId: string | null | undefined,
): CrewRoomMember | null {
  if (!botId) return null;
  return detail.members.find((entry) => entry.bot_id === botId) ?? null;
}

/**
 * "N members" for the members that can still act, plus "· M unavailable"
 * when some cannot. Falls back to the room's own count when no rows loaded.
 */
export function memberCountLabel(members: CrewRoomMember[], fallbackCount = 0): string {
  const total = members.length || fallbackCount;
  const unavailable = members.filter(memberIsUnavailable).length;
  const available = Math.max(0, total - unavailable);
  const base = `${available} member${available === 1 ? '' : 's'}`;
  return unavailable > 0 ? `${base} · ${unavailable} unavailable` : base;
}

export function memberLabelFor(detail: CrewRoomDetail, botId: string | null | undefined): string {
  if (!botId) return 'Unassigned';
  const member = detail.members.find((entry) => entry.bot_id === botId);
  return member ? memberDisplayName(member) : botId;
}

/* -- Direct rooms --------------------------------------------------------- */

/** Split a legacy `direct:<a>:<b>` room name exactly like the backend. */
export function directRoomParties(name: string | null | undefined): { left: string; right: string } | null {
  const rest = (name ?? '').trim();
  if (!rest.toLowerCase().startsWith('direct:')) return null;
  const body = rest.slice('direct:'.length);
  const split = body.indexOf(':');
  if (split < 0) return null;
  const left = body.slice(0, split).trim();
  const right = body.slice(split + 1).trim();
  if (!left || !right || right.includes(':')) return null;
  return { left, right };
}

function isUserToken(token: string): boolean {
  return token.trim().toLowerCase() === 'user';
}

function shortToken(token: string): string {
  const cleaned = token.trim().replace(/^bot[-_:]/i, '');
  return cleaned.length > 8 ? cleaned.slice(0, 8) : cleaned;
}

function findMemberForToken(token: string, members: CrewRoomMember[]): CrewRoomMember | null {
  const needle = token.trim().toLowerCase();
  if (!needle) return null;
  return (
    members.find((member) => member.bot_id.toLowerCase() === needle) ??
    members.find((member) => (member.name ?? '').trim().toLowerCase() === needle) ??
    null
  );
}

/** A member's title-worthy name: never a raw `bot-<uuid>`. */
function memberTitle(member: CrewRoomMember): string {
  const name = member.name?.trim();
  if (name) return name;
  if (isUserToken(member.bot_id)) return 'You';
  return /^bot[-_:]/i.test(member.bot_id) || /^[0-9a-f]{8}-/i.test(member.bot_id)
    ? `Bot ${shortToken(member.bot_id)}`
    : formatLabel(member.bot_id);
}

function directPartyLabel(token: string, members: CrewRoomMember[]): string {
  if (isUserToken(token)) return 'You';
  const member = findMemberForToken(token, members);
  if (member) return memberTitle(member);
  if (/^bot[-_:]/i.test(token) || /^[0-9a-f]{8}-/i.test(token)) {
    return `Bot ${shortToken(token)}`;
  }
  return formatLabel(token);
}

/**
 * Human title for a room. Direct rooms arrive as `direct:<a>:<b>` and are
 * resolved against the loaded members here, so a raw id never reaches the
 * header even when the backend did not resolve it.
 */
export function roomDisplayName(room: Pick<CrewRoom, 'name'>, members: CrewRoomMember[] = []): string {
  const parties = directRoomParties(room.name);
  if (!parties) return room.name;
  const left = directPartyLabel(parties.left, members);
  const right = directPartyLabel(parties.right, members);
  if (left === 'You' && right === 'You') return 'Direct message';
  if (left === 'You') return right;
  if (right === 'You') return left;
  return `${left} & ${right}`;
}

/** The member on the other side of a direct room, when the members include it. */
export function directRoomMember(detail: CrewRoomDetail): CrewRoomMember | null {
  const parties = directRoomParties(detail.room.name);
  if (parties) {
    for (const token of [parties.left, parties.right]) {
      if (isUserToken(token)) continue;
      const member = findMemberForToken(token, detail.members);
      if (member) return member;
    }
  }
  if (!detail.room.is_direct) return null;
  // The backend resolves a direct room's stored name to human names, so the
  // partner is whichever non-user member is left.
  const others = detail.members.filter((member) => !isUserToken(member.bot_id));
  return others.length === 1 ? others[0] : null;
}

/**
 * Canonical `direct:` room name for a chat with one member. Tokens are sorted
 * exactly like the backend so the same pair always maps to one name.
 */
export function directRoomNameFor(botId: string): string | null {
  const other = botId.trim();
  if (!other) return null;
  const tokens = [other, 'user'].sort();
  return `direct:${tokens.join(':')}`;
}

/** The `from` marker the room stores on an event's detail payload. */
export function eventFromToken(event: { detail_json?: string | null }): string | null {
  if (!event.detail_json) return null;
  try {
    const parsed = JSON.parse(event.detail_json) as { from?: unknown };
    const from = typeof parsed.from === 'string' ? parsed.from.trim() : '';
    return from || null;
  } catch {
    return null;
  }
}

/**
 * True only when the event explicitly came from the user: a user bot id or
 * `detail_json.from === 'user'`. A missing author is never the user.
 */
export function isOwnRoomMessage(event: { bot_id?: string | null; detail_json?: string | null }): boolean {
  if (event.bot_id) return isUserToken(event.bot_id);
  const from = eventFromToken(event);
  return from !== null && isUserToken(from);
}

/**
 * Who wrote a room event. System events are "System"; a bot resolves to its
 * member name (falling back to the raw id); only an explicit user origin is
 * "You"; an event with no author information is "Unknown".
 */
export function senderLabelFor(
  event: { kind: string; bot_id?: string | null; detail_json?: string | null },
  members: CrewRoomMember[],
): string {
  const kind = normalizeStatus(event.kind);
  if (kind === 'system') return 'System';
  if (event.bot_id) {
    if (isUserToken(event.bot_id)) return 'You';
    const member = members.find((entry) => entry.bot_id === event.bot_id);
    return member ? memberDisplayName(member) : event.bot_id;
  }
  const from = eventFromToken(event);
  if (!from) return 'Unknown';
  if (isUserToken(from)) return 'You';
  const member = findMemberForToken(from, members);
  return member ? memberDisplayName(member) : from;
}

/** The member a room event is attributable to, from its bot id or `from` marker. */
export function eventAuthorMember(
  event: { bot_id?: string | null; detail_json?: string | null },
  members: CrewRoomMember[],
): CrewRoomMember | null {
  const token = event.bot_id?.trim() || eventFromToken(event);
  if (!token || isUserToken(token)) return null;
  return findMemberForToken(token, members);
}

/**
 * The bot id to draw an avatar for: the resolved member first, then the raw
 * bot id so an unlisted bot still gets a deterministic fallback avatar. Null
 * for user-authored events and for events with no bot identity at all.
 */
export function eventAvatarId(
  event: { bot_id?: string | null; detail_json?: string | null },
  members: CrewRoomMember[],
): string | null {
  const member = eventAuthorMember(event, members);
  if (member) return member.bot_id;
  const raw = event.bot_id?.trim();
  if (!raw || isUserToken(raw)) return null;
  return raw;
}

export function formatTimestamp(ms: number | null | undefined): string {
  if (typeof ms !== 'number' || !Number.isFinite(ms) || ms <= 0) return '';
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return '';
  const now = new Date();
  const sameDay =
    date.getFullYear() === now.getFullYear() && date.getMonth() === now.getMonth() && date.getDate() === now.getDate();
  if (sameDay) {
    return date.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
  }
  return date.toLocaleString(undefined, {
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
  });
}

/** The machine-readable timestamp a `<time>` element and its tooltip need. */
export function timestampMeta(ms: number | null | undefined): { iso: string; label: string } | null {
  if (typeof ms !== 'number' || !Number.isFinite(ms) || ms <= 0) return null;
  const date = new Date(ms);
  if (Number.isNaN(date.getTime())) return null;
  return {
    iso: date.toISOString(),
    label: date.toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' }),
  };
}

export function isConversationEvent(kind: string | null | undefined): boolean {
  const normalized = normalizeStatus(kind);
  return (
    normalized === 'message' || normalized === 'system' || normalized === 'user_message' || normalized === 'bot_message'
  );
}

/**
 * Events the room writes for its own bookkeeping (`room.status`, `task.*`,
 * `member.*`, `plan.*`, `artifact.*`, `changes.*`). They belong to Activity,
 * not the conversation transcript; the reply lifecycle markers do stay.
 */
export function isInternalRoomEvent(kind: string | null | undefined): boolean {
  const normalized = normalizeStatus(kind);
  if (!normalized.includes('.')) return false;
  return normalized !== 'reply.started' && normalized !== 'reply.failed';
}

/** The backend's lightweight "a member started answering" marker. */
export function isReplyStartedEvent(kind: string | null | undefined): boolean {
  return normalizeStatus(kind) === 'reply.started';
}

/** The backend's lightweight "the reply could not start" marker. */
export function isReplyFailedEvent(kind: string | null | undefined): boolean {
  return normalizeStatus(kind) === 'reply.failed';
}

export type RoomTimelineEntry =
  | { kind: 'message'; event: CrewRoomEvent }
  | { kind: 'reply-pending'; event: CrewRoomEvent }
  | { kind: 'reply-failed'; event: CrewRoomEvent };

/**
 * The conversation transcript in order, with reply lifecycle markers folded
 * in as lightweight rows. A pending marker disappears once its member posts
 * a later message (or the reply fails), so the transcript never keeps a stale
 * "is replying…" line.
 */
export function buildConversationTimeline(events: CrewRoomEvent[]): RoomTimelineEntry[] {
  const sorted = [...events].sort((a, b) => a.created_at_ms - b.created_at_ms || a.id.localeCompare(b.id));
  const entries: RoomTimelineEntry[] = [];
  for (const event of sorted) {
    if (isInternalRoomEvent(event.kind)) continue;
    if (isConversationEvent(event.kind)) {
      entries.push({ kind: 'message', event });
    } else if (isReplyStartedEvent(event.kind)) {
      entries.push({ kind: 'reply-pending', event });
    } else if (isReplyFailedEvent(event.kind)) {
      entries.push({ kind: 'reply-failed', event });
    }
  }
  // Keep only the newest still-open pending marker per member.
  const openPending = new Map<string, number>();
  entries.forEach((entry, index) => {
    const bot = entry.event.bot_id ?? 'room';
    if (entry.kind === 'reply-pending') {
      openPending.set(bot, index);
    } else if (entry.kind === 'message' || entry.kind === 'reply-failed') {
      openPending.delete(bot);
    }
  });
  return entries.filter(
    (entry, index) => entry.kind !== 'reply-pending' || openPending.get(entry.event.bot_id ?? 'room') === index,
  );
}

/** A marker older than this is treated as abandoned, so polling can stop. */
const PENDING_REPLY_STALE_MS = 3 * 60_000;

/**
 * True while a member's reply is actually in flight. Conversation polling is
 * bounded by this (plus room activity), never by "the tab is open".
 */
export function hasPendingReply(detail: CrewRoomDetail | null, now = Date.now()): boolean {
  if (!detail) return false;
  return buildConversationTimeline(detail.events).some(
    (entry) => entry.kind === 'reply-pending' && now - entry.event.created_at_ms < PENDING_REPLY_STALE_MS,
  );
}

/** `@name` / `@bot-id` for a member, the form the backend resolves. */
export function memberMentionKey(member: CrewRoomMember): string {
  return `@${memberDisplayName(member)}`;
}

/** Byte spans of `@needle` in `lowered` as whole mentions (word boundaries). */
function mentionSpans(lowered: string, needle: string): Array<[number, number]> {
  const spans: Array<[number, number]> = [];
  let searchFrom = 0;
  while (searchFrom <= lowered.length) {
    const found = lowered.indexOf(needle, searchFrom);
    if (found < 0) break;
    const end = found + needle.length;
    const next = lowered.slice(end, end + 1);
    if (!next || !/[\p{L}\p{N}_-]/u.test(next)) {
      spans.push([found, end]);
    }
    searchFrom = end;
  }
  return spans;
}

/**
 * Every member a message targets via `@mention`, mirroring the backend:
 * longest mention first so `@nova prime` beats `@nova` and consumes the span
 * so the same text is not counted again as `@nova`. Names and bot ids both
 * match; the result is capped like the backend's reply fan-out.
 */
export function resolveMentionTargets(
  content: string,
  members: CrewRoomMember[],
  limit = 4,
): CrewRoomMember[] {
  const lowered = content.toLowerCase();
  const candidates: Array<{ key: string; member: CrewRoomMember }> = [];
  for (const member of members) {
    if (memberIsUnavailable(member)) continue;
    const labels = [member.bot_id, member.name?.trim()].filter((label): label is string =>
      Boolean(label && label.trim()),
    );
    for (const label of labels) {
      candidates.push({ key: `@${label.toLowerCase()}`, member });
    }
  }
  candidates.sort((a, b) => b.key.length - a.key.length);
  const covered: Array<[number, number]> = [];
  const targets: CrewRoomMember[] = [];
  for (const candidate of candidates) {
    if (targets.some((existing) => existing.bot_id === candidate.member.bot_id)) continue;
    const spans = mentionSpans(lowered, candidate.key);
    const fresh = spans.some(
      ([start, end]) => !covered.some(([coveredStart, coveredEnd]) => start >= coveredStart && end <= coveredEnd),
    );
    if (!fresh) continue;
    targets.push(candidate.member);
    covered.push(...spans);
    if (targets.length >= limit) break;
  }
  return targets;
}

/** The first member a message targets via `@mention`, if any. */
export function resolveMentionTarget(content: string, members: CrewRoomMember[]): CrewRoomMember | null {
  return resolveMentionTargets(content, members, 1)[0] ?? null;
}

/** Every bot id a sent message was routed to, read from its detail payload. */
export function replyTargetBotIds(event: CrewRoomEvent): string[] {
  if (!event.detail_json) return [];
  try {
    const parsed = JSON.parse(event.detail_json) as {
      reply_to_bot_id?: unknown;
      reply_to_bot_ids?: unknown;
    };
    const ids: string[] = [];
    if (Array.isArray(parsed.reply_to_bot_ids)) {
      for (const item of parsed.reply_to_bot_ids) {
        const id = typeof item === 'string' ? item.trim() : '';
        if (id && !ids.includes(id)) ids.push(id);
      }
    }
    if (ids.length === 0 && typeof parsed.reply_to_bot_id === 'string') {
      const id = parsed.reply_to_bot_id.trim();
      if (id) ids.push(id);
    }
    return ids;
  } catch {
    return [];
  }
}

/** The first bot id a sent message was routed to. */
export function replyTargetBotId(event: CrewRoomEvent): string | null {
  return replyTargetBotIds(event)[0] ?? null;
}

/** The member a sent message was routed to, when the room still lists them. */
export function replyTargetMemberFor(
  event: CrewRoomEvent,
  members: CrewRoomMember[],
): CrewRoomMember | null {
  const botId = replyTargetBotId(event);
  if (!botId) return null;
  return members.find((entry) => entry.bot_id === botId) ?? null;
}

/** Every member a sent message was routed to, labelled for display. */
export function replyTargetLabelFor(event: CrewRoomEvent, members: CrewRoomMember[]): string | null {
  const ids = replyTargetBotIds(event);
  if (ids.length === 0) return null;
  return ids
    .map((botId) => {
      const member = members.find((entry) => entry.bot_id === botId);
      return member ? memberDisplayName(member) : botId;
    })
    .join(', ');
}

export interface MentionState {
  /** Index of the `@` that opened the mention. */
  start: number;
  /** Text typed between `@` and the caret. */
  query: string;
}

/**
 * The mention being typed at `caret`, if any. Only opens after whitespace (or
 * the start), stays on one line, and closes once the text stops looking like a
 * name so a normal sentence after `@` is not swallowed by the picker.
 */
export function mentionAt(value: string, caret?: number | null): MentionState | null {
  const end =
    typeof caret === 'number' && Number.isFinite(caret)
      ? Math.max(0, Math.min(Math.trunc(caret), value.length))
      : value.length;
  const before = value.slice(0, end);
  const start = before.lastIndexOf('@');
  if (start < 0) return null;
  if (start > 0 && !/\s/.test(before[start - 1])) return null;
  const query = before.slice(start + 1);
  if (/[\r\n]/.test(query)) return null;
  if (!/^[\p{L}\p{N} _.-]*$/u.test(query)) return null;
  // A trailing space means the mention is finished ("@Nova "), so the picker
  // closes instead of hovering over the rest of the sentence.
  if (query.endsWith(' ')) return null;
  return { start, query };
}

/** Members whose name or bot id matches the typed mention text. */
export function mentionCandidates(members: CrewRoomMember[], query: string): CrewRoomMember[] {
  const needle = query.trim().toLowerCase();
  const seen = new Set<string>();
  return members.filter((member) => {
    // An unavailable member cannot reply, so it is never offered.
    if (memberIsUnavailable(member)) return false;
    if (seen.has(member.bot_id)) return false;
    seen.add(member.bot_id);
    if (!needle) return true;
    const name = memberDisplayName(member).toLowerCase();
    return name.startsWith(needle) || member.bot_id.toLowerCase().startsWith(needle);
  });
}

/** Replace `@query` at [start, end) with the member's mention and a space. */
export function applyMemberMention(
  value: string,
  start: number,
  end: number,
  member: CrewRoomMember,
): { value: string; caret: number } {
  const inserted = `${memberMentionKey(member)} `;
  const before = value.slice(0, start);
  const after = value.slice(end);
  return { value: `${before}${inserted}${after}`, caret: before.length + inserted.length };
}

/** Option label for member pickers: name, plus a non-default role. */
export function memberOptionLabel(member: CrewRoomMember): string {
  const name = memberDisplayName(member);
  const role = member.role?.trim();
  if (!role || role.toLowerCase() === 'member') return name;
  return `${name} · ${formatLabel(role)}`;
}

export function basename(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
}
