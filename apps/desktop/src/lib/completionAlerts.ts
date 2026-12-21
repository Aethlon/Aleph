/**
 * Completion alerts: a short generated chime and an optional desktop
 * notification when an agent run reaches a terminal state.
 *
 * The chime is synthesised with Web Audio instead of shipping an audio file:
 * two/three sine notes through a fast envelope, low enough not to startle and
 * distinct for success and failure. Web Audio also lets a settings preview
 * unlock the context with the user's gesture.
 */

import { invoke } from '@tauri-apps/api/core';

const SOUND_KEY = 'haru:completion-sound';
const NOTIFY_KEY = 'haru:completion-notifications';

function isTauri(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

function readFlag(key: string, fallback: boolean): boolean {
  try {
    const stored = localStorage.getItem(key);
    return stored === null ? fallback : stored === '1';
  } catch {
    return fallback;
  }
}

function writeFlag(key: string, value: boolean): void {
  try {
    localStorage.setItem(key, value ? '1' : '0');
  } catch {
    // A locked-down webview still gets the in-memory behaviour for this session.
  }
}

export function readCompletionSound(): boolean {
  return readFlag(SOUND_KEY, true);
}

export function setCompletionSound(enabled: boolean): void {
  writeFlag(SOUND_KEY, enabled);
}

export function readCompletionNotifications(): boolean {
  return readFlag(NOTIFY_KEY, true);
}

export function setCompletionNotifications(enabled: boolean): void {
  writeFlag(NOTIFY_KEY, enabled);
}

let audioContext: AudioContext | null = null;

function getAudioContext(): AudioContext | null {
  if (typeof window === 'undefined') return null;
  const Ctor = window.AudioContext
    ?? (window as typeof window & { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
  if (!Ctor) return null;
  if (!audioContext || audioContext.state === 'closed') {
    audioContext = new Ctor();
  }
  return audioContext;
}

/**
 * WebView2 suspends audio until a user gesture. Called from the first click or
 * keypress in the agent window so the completion chime is audible later.
 */
export function unlockCompletionAudio(): void {
  try {
    const context = getAudioContext();
    if (context && context.state === 'suspended') {
      void context.resume().catch(() => undefined);
    }
  } catch {
    // Audio is optional; a locked-down webview just stays silent.
  }
}

/** A short, quiet chime. Never throws: audio is an enhancement, not state. */
export function playCompletionChime(success = true): void {
  try {
    const context = getAudioContext();
    if (!context) return;
    if (context.state === 'suspended') {
      void context.resume().catch(() => undefined);
    }
    const start = context.currentTime;
    const notes = success ? [523.25, 659.25, 783.99] : [392, 329.63];
    notes.forEach((frequency, index) => {
      const at = start + index * 0.13;
      const oscillator = context.createOscillator();
      const gain = context.createGain();
      oscillator.type = 'sine';
      oscillator.frequency.setValueAtTime(frequency, at);
      gain.gain.setValueAtTime(0.0001, at);
      gain.gain.exponentialRampToValueAtTime(0.055, at + 0.025);
      gain.gain.exponentialRampToValueAtTime(0.0001, at + 0.34);
      oscillator.connect(gain);
      gain.connect(context.destination);
      oscillator.start(at);
      oscillator.stop(at + 0.36);
    });
  } catch {
    // Some webviews refuse audio until a gesture; the run still completed.
  }
}

export type NotificationPermissionState = 'granted' | 'denied' | 'default' | 'unsupported';

export async function requestNotificationPermission(): Promise<NotificationPermissionState> {
  if (isTauri()) {
    try {
      // Native plugin commands directly: the plugin's JS package imports
      // `addPluginListener`, which the transport shim intentionally omits.
      const state = await invoke<string>('plugin:notification|request_permission');
      return state === 'granted' ? 'granted' : state === 'denied' ? 'denied' : 'default';
    } catch {
      return 'unsupported';
    }
  }
  if (typeof window === 'undefined' || !('Notification' in window)) return 'unsupported';
  if (Notification.permission !== 'default') return Notification.permission;
  try {
    return await Notification.requestPermission();
  } catch {
    return 'denied';
  }
}

/**
 * Desktop notification, only while the app is in the background. In-app
 * toasts cover the focused case; a native notification for a window the user
 * is already looking at is noise.
 */
export async function showCompletionNotification(
  title: string,
  body: string,
  success: boolean,
  tag?: string,
): Promise<void> {
  if (typeof window === 'undefined') return;
  if (!document.hidden && document.hasFocus()) return;

  // The Tauri plugin is the reliable path on Windows: WebView2 does not
  // consistently expose the HTML Notification API. Fall back to the web API
  // in a plain browser tab.
  if (isTauri()) {
    try {
      const granted = await invoke<boolean | null>('plugin:notification|is_permission_granted');
      if (granted !== true) return;
      await invoke('plugin:notification|notify', {
        options: {
          title,
          body: body.slice(0, 180),
          group: tag ? `haru-completion:${tag}` : 'haru-completion',
          // HARU plays its own chime; a second OS sound would double it.
          silent: true,
        },
      });
    } catch {
      // The plugin can be absent in an older build; the in-app toast remains.
    }
    return;
  }

  if (!('Notification' in window) || Notification.permission !== 'granted') return;
  try {
    new Notification(title, {
      body: body.slice(0, 180),
      tag: tag ? `haru-completion:${tag}` : 'haru-completion',
      silent: true,
      // A failure is worth keeping on screen until dismissed; a success can go.
      requireInteraction: !success,
    });
  } catch {
    // Notification construction can fail in embedded webviews; the toast
    // already told the user what happened.
  }
}

/**
 * Desktop notification for non-completion events (for example EVO changing the
 * instructions the agent runs with). Same background-only rule as
 * [`showCompletionNotification`]: in-app notices cover the focused window, and
 * the OS notification is for when the person is looking elsewhere.
 */
export async function showDesktopNotification(
  title: string,
  body: string,
  tag?: string,
): Promise<void> {
  if (typeof window === 'undefined') return;
  if (!document.hidden && document.hasFocus()) return;

  if (isTauri()) {
    try {
      const granted = await invoke<boolean | null>('plugin:notification|is_permission_granted');
      if (granted !== true) return;
      await invoke('plugin:notification|notify', {
        options: {
          title,
          body: body.slice(0, 180),
          group: tag ? `haru-evo:${tag}` : 'haru-evo',
          silent: true,
        },
      });
    } catch {
      // The plugin can be absent in an older build; the in-app notice remains.
    }
    return;
  }

  if (!('Notification' in window) || Notification.permission !== 'granted') return;
  try {
    new Notification(title, {
      body: body.slice(0, 180),
      tag: tag ? `haru-evo:${tag}` : 'haru-evo',
      silent: true,
    });
  } catch {
    // Notification construction can fail in embedded webviews; the toast
    // already told the user what happened.
  }
}

/* --- Acknowledged-notification ledger ---------------------------------------
 *
 * Two producers used to re-alert on every launch:
 *  - the harness bridge replays durable `session.finish`/`session.error`
 *    events from sequence 0 in each new window (its cursor lives in
 *    sessionStorage), and
 *  - boot recovery re-lists resumable claims until the run is resumed.
 * Dismissing either recorded nothing, so the same toast returned forever.
 *
 * The ledger is the persisted record of what has already been shown. A
 * caller claims a key before alerting; claim-on-show is the acknowledgement,
 * so closing the app (without dismissing) cannot resurrect the alert either.
 * A genuinely new terminal event (new sequence/session) or a changed
 * recovery state produces a different key and may alert again - action-
 * required notices are not suppressed forever, they re-surface exactly when
 * their state changes. Only ids, hashes and timestamps are stored here,
 * never prompt/response text (bodies enter only as one-way hashes).
 * ------------------------------------------------------------------------- */

export const NOTIFICATION_LEDGER_STORAGE_KEY = 'haru:notification-ledger:v1';
export const NOTIFICATION_LEDGER_MAX_ENTRIES = 200;
/** Events stamped earlier than boot minus this grace are durable history. */
export const BOOT_REPLAY_GRACE_MS = 30_000;
/** Module load approximates window boot; replays carry their original ts. */
export const NOTIFICATIONS_BOOTED_AT_MS = Date.now();

interface NotificationLedgerEntry {
  k: string;
  t: number;
}

interface NotificationLedgerBlob {
  v: 1;
  seen: NotificationLedgerEntry[];
}

/** Fallback when localStorage itself is unavailable (locked-down webview). */
let memoryLedger: NotificationLedgerEntry[] = [];

/** FNV-1a + djb2, 16 hex chars. Stable identity hash, not cryptography. */
export function hashNotificationText(text: string): string {
  let fnv = 0x811c9dc5;
  let djb = 5381;
  for (let i = 0; i < text.length; i += 1) {
    const code = text.charCodeAt(i);
    fnv ^= code;
    fnv = Math.imul(fnv, 0x01000193);
    djb = Math.imul(djb, 33) ^ code;
  }
  const a = (fnv >>> 0).toString(16).padStart(8, '0');
  const b = (djb >>> 0).toString(16).padStart(8, '0');
  return `${a}${b}`;
}

/**
 * Migration-safe parse: accepts the v1 blob, an unversioned `{seen}` blob,
 * or a bare array of key strings / `{k,t}` entries. Anything else (corrupt
 * JSON, wrong shapes) yields an empty ledger instead of throwing - the next
 * claim simply overwrites the garbage with a valid blob.
 */
function normalizeLedgerEntries(raw: unknown): NotificationLedgerEntry[] {
  const list: unknown[] = Array.isArray(raw)
    ? raw
    : raw && typeof raw === 'object' && Array.isArray((raw as { seen?: unknown }).seen)
      ? ((raw as { seen: unknown[] }).seen)
      : [];
  const byKey = new Map<string, NotificationLedgerEntry>();
  const put = (k: string, t: number) => {
    if (!k) return;
    byKey.delete(k);
    byKey.set(k, { k: k.slice(0, 240), t });
  };
  for (const item of list) {
    if (typeof item === 'string') {
      put(item, 0);
    } else if (item && typeof item === 'object') {
      const record = item as Record<string, unknown>;
      const k = typeof record.k === 'string'
        ? record.k
        : typeof record.key === 'string'
          ? record.key
          : '';
      const t = typeof record.t === 'number' && Number.isFinite(record.t) ? record.t : 0;
      put(k, t);
    }
  }
  return [...byKey.values()].slice(-NOTIFICATION_LEDGER_MAX_ENTRIES);
}

function loadNotificationLedger(): NotificationLedgerEntry[] {
  try {
    const raw = localStorage.getItem(NOTIFICATION_LEDGER_STORAGE_KEY);
    if (raw === null) {
      memoryLedger = [];
      return memoryLedger;
    }
    try {
      return normalizeLedgerEntries(JSON.parse(raw) as unknown);
    } catch {
      return [];
    }
  } catch {
    return memoryLedger;
  }
}

function writeNotificationLedger(entries: NotificationLedgerEntry[]): void {
  memoryLedger = entries;
  try {
    const blob: NotificationLedgerBlob = { v: 1, seen: entries };
    localStorage.setItem(NOTIFICATION_LEDGER_STORAGE_KEY, JSON.stringify(blob));
  } catch {
    // Storage is an optimisation; the in-memory copy still dedupes this launch.
  }
}

function boundedKey(key: string): string {
  return key.slice(0, 240);
}

export function hasSeenNotification(key: string): boolean {
  const k = boundedKey(key);
  if (!k) return false;
  return loadNotificationLedger().some((entry) => entry.k === k);
}

export function markNotificationSeen(key: string, nowMs: number = Date.now()): void {
  const k = boundedKey(key);
  if (!k) return;
  const entries = loadNotificationLedger().filter((entry) => entry.k !== k);
  entries.push({ k, t: Number.isFinite(nowMs) ? nowMs : Date.now() });
  writeNotificationLedger(entries.slice(-NOTIFICATION_LEDGER_MAX_ENTRIES));
}

/**
 * Atomically (single-threaded webview) check-and-record: returns true exactly
 * once per key, the time the caller should show the notification.
 */
export function claimNotification(key: string, nowMs: number = Date.now()): boolean {
  const k = boundedKey(key);
  if (!k) return false;
  const entries = loadNotificationLedger();
  if (entries.some((entry) => entry.k === k)) return false;
  entries.push({ k, t: Number.isFinite(nowMs) ? nowMs : Date.now() });
  writeNotificationLedger(entries.slice(-NOTIFICATION_LEDGER_MAX_ENTRIES));
  return true;
}

function normalizeNotificationTsMs(value: unknown): number | null {
  if (typeof value !== 'number' || !Number.isFinite(value) || value <= 0) return null;
  // The backend stamps epoch milliseconds; tolerate epoch seconds too.
  return value < 100_000_000_000 ? Math.round(value * 1000) : Math.round(value);
}

/**
 * True when an event predates this window's boot (beyond the grace window
 * for events that genuinely finish during startup). Durable-history replays
 * delivered right after launch carry their original timestamps, so this
 * separates "replay" from "live" without trusting delivery order.
 */
export function isHistoricalNotificationTs(
  value: unknown,
  bootedAtMs: number = NOTIFICATIONS_BOOTED_AT_MS,
  graceMs: number = BOOT_REPLAY_GRACE_MS,
): boolean {
  const ts = normalizeNotificationTsMs(value);
  if (ts === null) return false;
  return ts < bootedAtMs - graceMs;
}

function safeIdPart(value: string): string {
  return value.replace(/[^A-Za-z0-9._-]/g, '-').slice(0, 128) || '-';
}

export interface CompletionNotificationIdentity {
  outcome: 'finish' | 'error';
  sessionId: string;
  /** Terminal sequence (`__haru_seq`); the primary identity when present. */
  seq?: number | null;
  tsMs?: number | null;
  /** Only hashed, and only as the no-sequence/no-timestamp fallback. */
  body?: string;
}

export function completionNotificationKey(identity: CompletionNotificationIdentity): string {
  const seq = typeof identity.seq === 'number' && Number.isFinite(identity.seq) && identity.seq > 0
    ? Math.floor(identity.seq)
    : null;
  const ts = normalizeNotificationTsMs(identity.tsMs ?? null);
  const terminal = seq !== null
    ? `seq-${seq}`
    : ts !== null
      ? `ts-${ts}`
      : `body-${hashNotificationText(identity.body ?? '')}`;
  return `completion:${identity.outcome}:${safeIdPart(identity.sessionId)}:${terminal}`;
}

export interface RecoveryNotificationIdentity {
  dir: string;
  sessionId: string;
  stage?: string | null;
  retryable?: boolean;
  planPending?: boolean;
  planId?: string | null;
  /**
   * Accepted for call-site compatibility but deliberately NOT part of the
   * identity. The backend rephrases the same recovery state on every launch
   * path ("stage 'tools' may have executed tools; leaving the workspace
   * as-is for review" when first interrupted, "previous run was interrupted
   * at the 'tools' stage; review and resume when ready" from the review
   * list, "resume failed: {error}" after a failed automatic start), so
   * hashing the free-text reason minted a fresh key for the same state on
   * nearly every launch and an acknowledgement could never stick. A
   * genuinely changed state still changes the key via session, stage, the
   * retryable/plan-pending flags or the plan.
   */
  reason?: string;
}

export function recoveryNotificationKey(identity: RecoveryNotificationIdentity): string {
  const flags = `${identity.retryable ? 1 : 0}${identity.planPending ? 1 : 0}`;
  return [
    'recovery',
    hashNotificationText(identity.dir),
    safeIdPart(identity.sessionId),
    safeIdPart(identity.stage ?? '-'),
    flags,
    // Hashed like the directory: only a stable fingerprint enters the ledger.
    hashNotificationText(identity.planId ?? ''),
  ].join(':');
}

/* --- Grouped recovery notices ---------------------------------------------
 *
 * Boot recovery used to raise one persistent toast per interrupted run, so
 * four waiting runs stacked four identical cards and each dismissal only
 * settled that run's own card. Notices now collapse by category ("kind")
 * into one group per kind with a count and an expandable per-run list;
 * every item carries its own stable ledger key and Resume action, and
 * resuming (or dismissing) settles exactly that key.
 * ------------------------------------------------------------------------- */

export type RecoveryNoticeKind = 'plan' | 'tools' | 'retryable' | 'interrupted';

/** The notice category a recovery state belongs to; mirrors the copy split. */
export function recoveryNoticeKind(identity: {
  stage?: string | null;
  retryable?: boolean;
  planPending?: boolean;
}): RecoveryNoticeKind {
  if (identity.planPending) return 'plan';
  if (identity.stage === 'tools') return 'tools';
  if (identity.retryable) return 'retryable';
  return 'interrupted';
}

export interface RecoveryNoticeItem {
  /** Stable ledger key from `recoveryNotificationKey`; claimed before showing. */
  key: string;
  kind: RecoveryNoticeKind;
  dir: string;
  sessionId: string;
  stage?: string | null;
  /** Backend reason text, display-only; never part of the identity. */
  detail?: string;
}

export interface RecoveryNoticeGroup {
  kind: RecoveryNoticeKind;
  items: RecoveryNoticeItem[];
}

/**
 * Collapses notices into one group per kind, preserving first-seen group and
 * item order. Duplicate keys (the same run reported twice in one batch)
 * collapse to their first occurrence.
 */
export function groupRecoveryNotices(
  items: readonly RecoveryNoticeItem[],
): RecoveryNoticeGroup[] {
  const groups: RecoveryNoticeGroup[] = [];
  const byKind = new Map<RecoveryNoticeKind, RecoveryNoticeGroup>();
  const seenKeys = new Set<string>();
  for (const item of items) {
    const key = boundedKey(item.key);
    if (!key || seenKeys.has(key)) continue;
    seenKeys.add(key);
    let group = byKind.get(item.kind);
    if (!group) {
      group = { kind: item.kind, items: [] };
      byKind.set(item.kind, group);
      groups.push(group);
    }
    group.items.push(item);
  }
  return groups;
}

/**
 * Claims every notice's ledger key before any of them is shown and returns
 * only the newly claimed ones. Claiming is the acknowledgement: a notice
 * dismissed with the close button, or left behind by closing the app, never
 * re-appears for the same recovery state. A changed state yields a new key
 * (see `recoveryNotificationKey`) and is claimed afresh.
 */
export function claimRecoveryNotices(
  items: readonly RecoveryNoticeItem[],
  nowMs: number = Date.now(),
): RecoveryNoticeItem[] {
  const claimed: RecoveryNoticeItem[] = [];
  const seenKeys = new Set<string>();
  for (const item of items) {
    const key = boundedKey(item.key);
    if (!key || seenKeys.has(key)) continue;
    seenKeys.add(key);
    if (claimNotification(key, nowMs)) claimed.push(item);
  }
  return claimed;
}

/** Drops one run from its group (after a successful Resume); empty groups go. */
export function removeRecoveryNoticeFromGroups(
  groups: readonly RecoveryNoticeGroup[],
  key: string,
): RecoveryNoticeGroup[] {
  const target = boundedKey(key);
  return groups
    .map((group) => ({
      kind: group.kind,
      items: group.items.filter((item) => boundedKey(item.key) !== target),
    }))
    .filter((group) => group.items.length > 0);
}

export function syncNoteNotificationKey(note: string, stamp: number): string {
  return `sync-note:${stamp}:${hashNotificationText(note)}`;
}
