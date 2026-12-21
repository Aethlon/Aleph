import React from 'react';
import ReactDOM from 'react-dom/client';
import { invoke } from '@tauri-apps/api/core';
import SurfaceHost from './SurfaceHost';
import AlephAuthGate from '../auth/AlephAuthGate';
import { installGlobalErrorHandlers } from '../lib/crashRecovery';
import { APP_VERSION } from '../lib/version';
import { useAgentWindowStore } from './agentStore';
import { XW_EVENTS, listenXw } from '../lib/windowAgent';
import type { ThemeChangedPayload } from '../lib/windowAgent';
import { ensureHarnessBridge } from '../lib/agent/stream/harness-bridge';
import {
  harnessRecoverTurns,
  harnessResumeInterruptedTurn,
  type HarnessRecoveryReport,
} from '../lib/api/harness';
import {
  claimRecoveryNotices,
  markNotificationSeen,
  recoveryNoticeKind,
  recoveryNotificationKey,
  type RecoveryNoticeItem,
  type RecoveryNoticeKind,
} from '../lib/completionAlerts';
import { toast } from 'sonner';
import { useWorldStore } from '../store/worldStore';
import { useAgentRunStore } from '../store/agentRunStore';
import { useHaruStore } from '../store/haruStore';
import { ensureWindowChrome } from '../lib/windowChrome';
import { restoreAgentWindowBounds, trackAgentWindowBounds } from '../lib/windowBounds';
import { refreshConversations, restoreConversationCache } from './conversations/useConversations';
import {
  LSP_SETTINGS_STORAGE_KEY,
  lspPolicySignature,
  pushLspAutoInstallPolicies,
} from '../lib/lsp/autoInstallPolicy';
import { applyHaruTheme, readPersistedUiState } from './theme';
import './agent-window.css';

// Cold-launch measurement only: inert Performance marks, read back over CDP via
// window.__haruBootTimings() (defined below). No UI, no console output.
performance.mark('haru:boot-start');

// Same global error reporting contract as the main window.
installGlobalErrorHandlers(() => ({
  activeTab: 'agent-window',
  currentDir: '',
  terminalTabCount: 0,
  timestamp: Date.now(),
  appVersion: APP_VERSION,
}));

(window as unknown as { __tauri_invoke?: typeof invoke }).__tauri_invoke = invoke;

// Apply persisted theme before first render to avoid a flash. This is
// non-sensitive UI preference state and stays available on the sign-in screen.
applyHaruTheme(readPersistedUiState());

// Window chrome singleton - label-agnostic (uses getCurrentWindow()), so it is
// safe per-webview: keeps data-window-* attributes + maximize state in sync.
ensureWindowChrome();

// Restore the user's last agent-window geometry, then keep it current. This is
// window geometry (not workspace data), so it also applies to the sign-in
// screen. The restore is best-effort and runs after mount.
void restoreAgentWindowBounds();
const stopTrackingBounds = trackAgentWindowBounds();
window.addEventListener('beforeunload', stopTrackingBounds, { once: true });

// Live theme sync: the sender persists to localStorage before emitting.
void listenXw<ThemeChangedPayload>(XW_EVENTS.themeChanged, () => {
  applyHaruTheme();
});

/**
 * Run non-critical boot work after the first paint. The world snapshot and the
 * durable sub-agent history are mirrors of backend state the rail does not
 * need to paint its first frame; running them inline only delays it.
 */
function runWhenIdle(work: () => void): void {
  const idle = (window as Window & {
    requestIdleCallback?: (callback: () => void, options?: { timeout: number }) => number;
  }).requestIdleCallback;
  if (typeof idle === 'function') idle(work, { timeout: 2_000 });
  else window.setTimeout(work, 150);
}

type RecoveryEntry = HarnessRecoveryReport['interrupted'][number];

/**
 * Stable identity for one recovery state: project, session, stage, the
 * retryable/plan flags and the plan. The backend's free-text reason is
 * deliberately excluded - it is rephrased between the interrupt path, the
 * review-list path and a failed automatic start, so hashing it minted a new
 * key for the same state on nearly every launch and dismissals never stuck.
 * A genuine state change (stage, flags, plan, session) still yields a new
 * key and may alert again.
 */
function recoveryKeyFor(dir: string, entry: RecoveryEntry): string {
  return recoveryNotificationKey({
    dir,
    sessionId: entry.session_id,
    stage: entry.stage,
    retryable: entry.retryable,
    planPending: entry.plan_pending,
    planId: entry.plan_id,
  });
}

const RECOVERY_NOTICE_TITLES: Record<RecoveryNoticeKind, string> = {
  plan: 'Plan needs approval',
  tools: 'Run needs review',
  retryable: 'Run needs retry',
  interrupted: 'Run was interrupted',
};

function recoveryItemLabel(item: RecoveryNoticeItem): string {
  const project = item.dir.split(/[\\/]/).filter(Boolean).pop() ?? item.dir;
  const session =
    item.sessionId.length > 12 ? `${item.sessionId.slice(0, 8)}…` : item.sessionId;
  return `${project} · ${session}`;
}

/**
 * Resume is only ever reached from an explicit click on a run's Resume
 * action - claiming never starts a run. Resolves once the backend accepts the
 * resume; rejects (after an error notice) so the row stays for another attempt.
 */
async function resumeRecoveryNotice(item: RecoveryNoticeItem): Promise<void> {
  // The attempt settles this exact state either way (the key was already
  // claimed when the row was shown; this keeps the dismissal explicit).
  markNotificationSeen(item.key);
  try {
    await harnessResumeInterruptedTurn(item.dir, item.sessionId);
  } catch (error) {
    toast.error('Could not resume', {
      id: `resume-failed:${item.key}`,
      description: String(error),
      duration: 8000,
    });
    throw error;
  }
  toast.dismiss(item.key);
  toast.info('Agent run resumed', {
    id: `resumed:${item.key}`,
    description: 'continues in the same thread',
    duration: 4000,
  });
  void refreshConversations();
}

/**
 * Claim every unacknowledged recovery state first, then push one quiet notice
 * per run into the shared ADE stack (the same minimal row every other source
 * uses). Claiming is the acknowledgement, so a state shown here - dismissed,
 * resumed, or left behind by closing the app - does not re-appear on the next
 * launch unless its stable key actually changes. The row's identity is that
 * key, so a rephrased backend reason updates it in place instead of stacking
 * a second toast.
 */
function offerRecoveryBatch(
  items: Array<{ path: string; entry: RecoveryEntry }>,
  isDisposed: () => boolean,
): void {
  if (items.length === 0 || isDisposed()) return;
  const notices: RecoveryNoticeItem[] = items.map(({ path, entry }) => ({
    key: recoveryKeyFor(path, entry),
    kind: recoveryNoticeKind({
      stage: entry.stage,
      retryable: entry.retryable,
      planPending: entry.plan_pending,
    }),
    dir: path,
    sessionId: entry.session_id,
    stage: entry.stage,
    detail: entry.reason,
  }));
  for (const item of claimRecoveryNotices(notices)) {
    toast.info(RECOVERY_NOTICE_TITLES[item.kind], {
      id: item.key,
      description: recoveryItemLabel(item),
      duration: 9000,
      action: {
        label: 'Resume',
        onClick: () => {
          void resumeRecoveryNotice(item).catch(() => undefined);
        },
      },
    });
  }
}

const RECOVERY_WAIT_NOTICE_ID = 'recovery:waiting';

/**
 * Recover provider-stage turns left running by a previous process.
 *
 * This launch scan passes `auto: true`, so it is consent-based: the backend
 * settles tools-stage claims as interrupted instead of replaying possibly
 * half-applied edits, and settles provider-stage claims the same way instead
 * of starting them. Nothing starts here — each returned run is offered with
 * its Resume action (`harnessResumeInterruptedTurn`) below. Recovery is
 * best-effort and must not delay first paint.
 *
 * A quick restart can overlap the previous process's shutdown, and a second
 * launch can see the first instance still alive, so a `deferred` result is
 * retried a few times. A live owner is never stolen: the retry only succeeds
 * once that process is actually gone.
 */
async function recoverInterruptedTurns(
  paths: string[],
  isDisposed: () => boolean,
): Promise<void> {
  const RETRY_DELAYS_MS = [0, 3000, 8000, 15000];
  let pending = new Set(paths);
  const review = new Map<
    string,
    { path: string; entry: HarnessRecoveryReport['interrupted'][number] }
  >();
  for (const delay of RETRY_DELAYS_MS) {
    if (isDisposed()) {
      toast.dismiss(RECOVERY_WAIT_NOTICE_ID);
      return;
    }
    if (delay > 0) {
      // The wait is the only slow part of recovery. Show it as one quiet row
      // with a live countdown instead of leaving the person with no feedback;
      // `repeat: 'replace'` keeps it a progress line, not a "×3" stack.
      toast.loading('Recovering interrupted runs', {
        id: RECOVERY_WAIT_NOTICE_ID,
        description: 'waiting for the previous session to close',
        duration: delay + 5000,
      });
      await new Promise<void>((resolve) => window.setTimeout(resolve, delay));
      if (isDisposed()) {
        toast.dismiss(RECOVERY_WAIT_NOTICE_ID);
        return;
      }
    }
    const deferred = new Set<string>();
    for (const path of paths) {
      if (isDisposed()) break;
      if (!pending.has(path)) continue;
      try {
        const report = await harnessRecoverTurns(path, undefined, true);
        if (isDisposed()) break;
        if ((report.resumed ?? []).length > 0) void refreshConversations();
        for (const entry of report.interrupted ?? []) {
          const key = `${path}\u0000${entry.session_id}`;
          if (!review.has(key)) review.set(key, { path, entry });
        }
        if ((report.deferred ?? []).length > 0) {
          deferred.add(path);
        }
      } catch {
        /* an unreachable or locked project DB must not block the others */
      }
    }
    pending = deferred;
    if (pending.size === 0) break;
  }
  toast.dismiss(RECOVERY_WAIT_NOTICE_ID);
  offerRecoveryBatch([...review.values()], isDisposed);
}

/**
 * Start every workspace-dependent boot side effect for the authenticated ADE.
 * The gate calls this only after a valid Aleph user is verified and invokes
 * the returned cleanup when the workspace unmounts on sign-out/expiry.
 */
function startAgentWorkspace(): () => void {
  let disposed = false;
  const unlisteners: Array<() => void> = [];
  const cleanups: Array<() => void> = [];

  restoreConversationCache();
  performance.mark('haru:cache-restored');

  // Persistent Tauri → event-bus bridge (same as main window).
  ensureHarnessBridge();
  void refreshConversations();

  // Agent tools publish the active native page. The dock attaches to it.
  void listenXw<string>('haru:embedded-browser-show', ({ payload }) => {
    if (disposed) return;
    useAgentWindowStore.getState().openBrowserUrl(payload, true);
  })
    .then((off) => {
      if (disposed) off();
      else unlisteners.push(off);
    })
    .catch(() => {});

  // Same mirrors the main window keeps: harness world deltas + agent runs, so
  // the rail/conversation surfaces are never empty on first paint. The agent
  // window is cross-project, so the world mirror stays unscoped here.
  // Subscriptions start now; the whole-world snapshot is deferred because the
  // rail paints from its own cached session list.
  void useWorldStore.getState().init();
  runWhenIdle(() => {
    if (disposed) return;
    performance.mark('haru:world-refresh');
    void useWorldStore.getState().refresh('');
  });
  useAgentRunStore.getState().clearFinished();
  cleanups.push(() => {
    try {
      useWorldStore.getState().dispose();
      useWorldStore.getState().clear();
    } catch {
      /* ignore */
    }
  });

  // ADE-first LSP automatic-install policy.
  //
  // The IDE owns the process-wide fallback (and passes an explicit policy on
  // every `lsp_start`). This window only records per-project entries, so a run in
  // project B cannot inherit project A's setting just because A pushed last.
  // Pushing every known project also makes switching between them correct without
  // a project-switch hook; the subscription covers a project added while the
  // window is open, and focus/storage re-reads pick up a settings change made in
  // the IDE. No LSP client or Monaco import.
  let lastLspPolicySignature = '';
  function syncLspAutoInstallPolicies(): void {
    if (disposed) return;
    const projects = useHaruStore.getState().projects;
    const signature = lspPolicySignature(projects);
    if (signature === lastLspPolicySignature) return;
    lastLspPolicySignature = signature;
    void pushLspAutoInstallPolicies(projects);
  }

  const unsubscribeHaru = useHaruStore.subscribe((state, previous) => {
    if (state.projects !== previous.projects) syncLspAutoInstallPolicies();
  });
  const onStorage = (event: StorageEvent) => {
    if (event.key === null || event.key === LSP_SETTINGS_STORAGE_KEY) {
      syncLspAutoInstallPolicies();
    }
  };
  const onFocus = () => syncLspAutoInstallPolicies();
  const onVisibility = () => {
    if (document.visibilityState === 'visible') syncLspAutoInstallPolicies();
  };
  window.addEventListener('storage', onStorage);
  window.addEventListener('focus', onFocus);
  document.addEventListener('visibilitychange', onVisibility);
  cleanups.push(() => {
    unsubscribeHaru();
    window.removeEventListener('storage', onStorage);
    window.removeEventListener('focus', onFocus);
    document.removeEventListener('visibilitychange', onVisibility);
  });

  void useHaruStore.getState().loadProjects().then(async () => {
    if (disposed) return;
    const projects = useHaruStore.getState().projects;
    syncLspAutoInstallPolicies();
    const dir = [...projects].sort((a, b) => b.last_opened_at - a.last_opened_at)[0]?.path;
    if (dir) {
      runWhenIdle(() => {
        if (disposed) return;
        performance.mark('haru:run-history-refresh');
        void useAgentRunStore.getState().refreshProject(dir);
      });
    }
    await recoverInterruptedTurns(projects.map((project) => project.path), () => disposed);
  });

  return () => {
    if (disposed) return;
    disposed = true;
    for (const off of unlisteners.splice(0)) {
      try {
        off();
      } catch {
        /* ignore */
      }
    }
    for (const cleanup of cleanups.splice(0)) {
      try {
        cleanup();
      } catch {
        /* ignore */
      }
    }
    toast.dismiss(RECOVERY_WAIT_NOTICE_ID);
  };
}

ReactDOM.createRoot(document.getElementById('agent-root') as HTMLElement).render(
  <React.StrictMode>
    <AlephAuthGate surface="agent" onAuthenticated={startAgentWorkspace}>
      <SurfaceHost />
    </AlephAuthGate>
  </React.StrictMode>,
);
requestAnimationFrame(() => performance.mark('haru:first-frame'));

// Measurement hook: returns every `haru:` mark with its start time. Safe to
// leave in production - it reads the browser's own performance timeline.
(window as unknown as { __haruBootTimings: () => { name: string; startTime: number }[] }).__haruBootTimings =
  () =>
    performance
      .getEntriesByType('mark')
      .filter((entry) => entry.name.startsWith('haru:'))
      .map((entry) => ({ name: entry.name, startTime: entry.startTime }));
