import { APP_VERSION } from './version';
import { trackError } from './analytics';
import { invoke } from '@tauri-apps/api/core';

const CRASH_STATE_KEY = 'haru_crash_state';
const HEARTBEAT_KEY = 'haru_heartbeat';
const SESSION_STATE_KEY = 'haru_session_state';
const CRASH_FLAG_KEY = 'haru_crashed';

export interface SessionSnapshot {
  activeTab: string;
  currentDir: string;
  terminalTabCount: number;
  timestamp: number;
  appVersion: string;
}

export interface CrashReport {
  error_message: string;
  stack_trace: string;
  component: string;
  severity: 'warning' | 'error' | 'fatal';
  session_state: SessionSnapshot | null;
  platform: string;
  app_version: string;
  timestamp: number;
}

export function saveSessionSnapshot(state: SessionSnapshot): void {
  try {
    localStorage.setItem(SESSION_STATE_KEY, JSON.stringify(state));
  } catch { /* ignore */ }
}

export function getLastSessionSnapshot(): SessionSnapshot | null {
  try {
    const raw = localStorage.getItem(SESSION_STATE_KEY);
    if (!raw) return null;
    return parseSnapshot(JSON.parse(raw));
  } catch { return null; }
}

/** localStorage is user-writable and survives schema changes, so a parse
 *  success is not a validity check - a hand-edited or stale-version entry
 *  would otherwise come back as a "valid" snapshot. */
function parseSnapshot(value: unknown): SessionSnapshot | null {
  if (!value || typeof value !== 'object') return null;
  const v = value as Record<string, unknown>;
  if (typeof v.activeTab !== 'string') return null;
  if (typeof v.currentDir !== 'string') return null;
  if (typeof v.terminalTabCount !== 'number' || !Number.isFinite(v.terminalTabCount)) return null;
  if (typeof v.timestamp !== 'number' || !Number.isFinite(v.timestamp)) return null;
  if (typeof v.appVersion !== 'string') return null;
  return v as unknown as SessionSnapshot;
}

export function clearSessionSnapshot(): void {
  try { localStorage.removeItem(SESSION_STATE_KEY); } catch { /* ignore */ }
}

export function didCrashLastSession(): boolean {
  try { return localStorage.getItem(CRASH_FLAG_KEY) === 'true'; } catch { return false; }
}

export function markCrash(): void {
  try { localStorage.setItem(CRASH_FLAG_KEY, 'true'); } catch { /* ignore */ }
}

export function clearCrashFlag(): void {
  try { localStorage.removeItem(CRASH_FLAG_KEY); } catch { /* ignore */ }
}

let heartbeatInterval: ReturnType<typeof setInterval> | null = null;

export function startHeartbeat(): void {
  cleanupStaleHeartbeat();
  updateHeartbeat();
  heartbeatInterval = setInterval(updateHeartbeat, 10000);
}

function cleanupStaleHeartbeat(): void {
  try {
    const raw = localStorage.getItem(HEARTBEAT_KEY);
    if (!raw) return;
    const age = Date.now() - parseInt(raw, 10);
    if (age > 300000) localStorage.removeItem(HEARTBEAT_KEY);
  } catch { /* ignore */ }
}

export function stopHeartbeat(): void {
  if (heartbeatInterval) {
    clearInterval(heartbeatInterval);
    heartbeatInterval = null;
  }
  try { localStorage.removeItem(HEARTBEAT_KEY); } catch { /* ignore */ }
}

function updateHeartbeat(): void {
  try { localStorage.setItem(HEARTBEAT_KEY, Date.now().toString()); } catch { /* ignore */ }
}

export function detectAbnormalShutdown(): boolean {
  try {
    const lastBeat = localStorage.getItem(HEARTBEAT_KEY);
    if (!lastBeat) return false;
    return Date.now() - parseInt(lastBeat, 10) > 30000;
  } catch { return false; }
}

const ERROR_QUEUE_CAP = 50;
const errorQueue: CrashReport[] = [];

export function logError(report: CrashReport): void {
  try {
    const parsed = JSON.parse(localStorage.getItem(CRASH_STATE_KEY) || '[]');
    const existing = Array.isArray(parsed) ? parsed : [];
    existing.push(report);
    const trimmed = existing.slice(-50);
    localStorage.setItem(CRASH_STATE_KEY, JSON.stringify(trimmed));
  } catch { /* ignore */ }

  trackError('app', `${report.severity}: ${report.error_message?.slice(0, 200)}`);
  // No cloud flush in HARU, so the queue only ever grows. Cap it: the
  // localStorage ring above is the durable record.
  errorQueue.push(report);
  if (errorQueue.length > ERROR_QUEUE_CAP) errorQueue.splice(0, errorQueue.length - ERROR_QUEUE_CAP);
}

export interface CapturedFrontendError {
  message: string;
  stack?: string | null;
  url?: string | null;
  line?: number | null;
  col?: number | null;
  kind: 'error' | 'unhandledrejection';
}

const FRONTEND_RING_CAP = 200;
const DEDUPE_WINDOW_MS = 2000;

const recentFrontendErrors: CapturedFrontendError[] = [];
let lastCaptureKey = '';
let lastCaptureAt = -Infinity;

export function getRecentFrontendErrors(): readonly CapturedFrontendError[] {
  return recentFrontendErrors;
}

export function clearRecentFrontendErrors(): void {
  recentFrontendErrors.length = 0;
}

export function recordCapturedError(err: CapturedFrontendError, now: number = Date.now()): boolean {
  const key = `${err.kind}|${err.message}|${err.url ?? ''}`;
  if (key === lastCaptureKey && now - lastCaptureAt < DEDUPE_WINDOW_MS) return false;
  lastCaptureKey = key;
  lastCaptureAt = now;
  recentFrontendErrors.push({ ...err });
  if (recentFrontendErrors.length > FRONTEND_RING_CAP) {
    recentFrontendErrors.splice(0, recentFrontendErrors.length - FRONTEND_RING_CAP);
  }
  try {
    Promise.resolve(
      invoke('log_frontend_error', {
        error: {
          message: err.message,
          stack: err.stack ?? null,
          url: err.url ?? null,
          line: err.line ?? null,
          col: err.col ?? null,
          kind: err.kind,
        },
      })
    ).catch(() => {});
  } catch { /* never throw from an error handler */ }
  return true;
}

let globalHandlersStarted = false;

export function installGlobalErrorHandlers(getState: () => SessionSnapshot): void {
  // HMR and remounts re-run this module's callers; without the guard every
  // re-run stacks another set of global listeners (same pattern as
  // lib/windowChrome.ts `started`).
  if (globalHandlersStarted) return;
  globalHandlersStarted = true;

  window.onerror = (message, source, lineno, colno, error) => {
    const report: CrashReport = {
      error_message: String(message),
      stack_trace: error?.stack || `${source}:${lineno}:${colno}`,
      component: 'frontend',
      severity: 'error',
      session_state: getState(),
      platform: navigator.platform,
      app_version: APP_VERSION,
      timestamp: Date.now()
    };
    logError(report);
    markCrash();
    saveSessionSnapshot(getState());
    recordCapturedError({
      message: String(message),
      stack: error?.stack || `${source}:${lineno}:${colno}`,
      url: source || window.location.href,
      line: lineno,
      col: colno,
      kind: 'error'
    });
  };

  window.addEventListener('unhandledrejection', (event) => {
    const report: CrashReport = {
      error_message: event.reason?.message || String(event.reason),
      stack_trace: event.reason?.stack || 'No stack trace (unhandled promise rejection)',
      component: 'frontend',
      severity: 'error',
      session_state: getState(),
      platform: navigator.platform,
      app_version: APP_VERSION,
      timestamp: Date.now()
    };
    logError(report);
    recordCapturedError({
      message: event.reason?.message || String(event.reason),
      stack: event.reason?.stack || null,
      url: window.location.href,
      kind: 'unhandledrejection'
    });
  });

  window.addEventListener('beforeunload', () => {
    saveSessionSnapshot(getState());
    stopHeartbeat();
  });

  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'hidden') {
      saveSessionSnapshot(getState());
    }
  });
}

export interface RecoveryResult {
  recovered: boolean;
  snapshot: SessionSnapshot | null;
  crashCount: number;
}

export function checkAndRecover(): RecoveryResult {
  const crashed = didCrashLastSession() || detectAbnormalShutdown();
  const snapshot = crashed ? getLastSessionSnapshot() : null;

  let crashCount = 0;
  try {
    const logs = JSON.parse(localStorage.getItem(CRASH_STATE_KEY) || '[]');
    crashCount = Array.isArray(logs) ? logs.length : 0;
  } catch { /* ignore */ }

  clearCrashFlag();
  return { recovered: crashed && snapshot !== null, snapshot, crashCount };
}
