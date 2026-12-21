import { WebviewWindow } from '@tauri-apps/api/webviewWindow';
import type { Window } from '@tauri-apps/api/window';
import { emitTo, listen } from '@tauri-apps/api/event';
import type { EventCallback, UnlistenFn } from '@tauri-apps/api/event';

/**
 * Cross-window contract between the two HARU windows.
 *
 * The `agent` window hosts the ADE (`agent.html`) and the `main` window hosts
 * the IDE (`index.html`). They are separate native windows, so the helpers
 * below only focus/launch the other window - they never flip a surface inside
 * this document. Each window keeps its own state (IDE tabs, unsaved buffers,
 * terminal PTYs; ADE thread, draft and run) because it is its own webview.
 *
 * Communication model (Tauri v2):
 * - `emitTo(label, …)` sends a directed event to one webview.
 * - `listen(event, …)` receives app-wide events inside this webview.
 * So: senders use the emit* helpers, receivers use {@link listenXw}.
 */

export const AGENT_WINDOW_LABEL = 'agent';
export const MAIN_WINDOW_LABEL = 'main';
export const CREW_WINDOW_LABEL = 'crew';

export const XW_EVENTS = {
  newConversation: 'haru-xw:new-conversation',
  modelChanged: 'haru-xw:model-changed',
  themeChanged: 'haru-xw:theme-changed',
  sessionStarted: 'haru-xw:session-started',
  agentReady: 'haru-xw:agent-ready',
  agentReadyRequest: 'haru-xw:agent-ready-request',
  openProject: 'haru-xw:open-project',
  openInChat: 'haru-xw:open-in-chat',
  openBotThread: 'haru-xw:open-bot-thread',
} as const;

export type XwEventName = (typeof XW_EVENTS)[keyof typeof XW_EVENTS];


export interface NewConversationPayload {
  source?: string;
  ts?: number;
}

export interface ModelChangedPayload {
  modelId?: string;
  provider?: string;
}

export interface ThemeChangedPayload {
  id: string;
  mode: 'dark' | 'light';
}

export interface SessionStartedPayload {
  sessionId?: string;
  projectId?: string;
  /** Project directory the session was started against (main-window emit). */
  dir?: string;
}

export interface OpenProjectPayload {
  dir: string;
  /** Optional isolated checkout to open as the IDE workspace. */
  worktree?: string;
  /** Optional file to reveal once the IDE is on that project. */
  path?: string;
  line?: number;
  /**
   * Apply the handoff only while the IDE is still on its empty hub. A switch
   * from the agent window uses this so it can populate a fresh/empty IDE
   * without ever replacing a workspace the person is already editing.
   */
  ifEmpty?: boolean;
}

export interface OpenInChatPayload {
  /** Markdown/prompt seeded into the composer. */
  text: string;
  /** Short source label, shown in the composer context. */
  title?: string;
  /** `code`, `artifact`, `selection`, … */
  source?: string;
}

/** Shared handoff key: a newly created IDE webview reads it on boot. */
export const PENDING_OPEN_PROJECT_KEY = 'haru:pending-open-project';

/** A persistent bot's ADE thread, handed to a freshly created agent webview. */
export interface OpenBotThreadPayload {
  threadId: string;
  dir: string;
}

/** Shared handoff key: a newly created ADE webview reads it on boot. */
export const PENDING_OPEN_BOT_THREAD_KEY = 'haru-xw:pending-bot-thread';

/** Local DOM event used by both windows to seed the visible composer. */
export const COMPOSER_SEED_EVENT = 'haru:composer-seed';


function isAgentWebview(): boolean {
  return typeof window !== 'undefined' && /agent\.html$/i.test(window.location.pathname);
}

/**
 * Send code, a selection or an artifact into the agent composer.
 *
 * Inside the agent window this is a local DOM event (instant, no IPC). From the
 * IDE it raises the agent window and sends the cross-window event; the composer
 * is seeded whether the window was already open or just launched.
 */
export async function openInChat(payload: OpenInChatPayload): Promise<boolean> {
  if (!payload.text.trim()) return false;
  if (isAgentWebview()) {
    window.dispatchEvent(new CustomEvent<OpenInChatPayload>(COMPOSER_SEED_EVENT, { detail: payload }));
    return true;
  }
  const opened = await openAgentWindow();
  const sent = await emitToAgentWindow<OpenInChatPayload>(XW_EVENTS.openInChat, payload);
  return opened || sent;
}

type WebviewWindowOptions = NonNullable<ConstructorParameters<typeof WebviewWindow>[1]>;

/**
 * MUST stay byte-identical to `app.windows[0].additionalBrowserArgs` in
 * `backend/tauri.conf.json`.
 *
 * On Windows, Tauri forces every webview that does not set `dataDirectory`
 * onto ONE shared WebView2 user-data folder (`%LOCALAPPDATA%\<identifier>`),
 * and WebView2 rejects `CreateCoreWebView2EnvironmentWithOptions` for a folder
 * whose options differ from the live environment's: it fails with
 * ERROR_INVALID_STATE (0x8007139F, "The group or resource is not in the correct
 * state…"), `create_webview_window` returns Err, and no window ever appears.
 * Omitting the key here does NOT fall back to the main window's value - wry
 * substitutes its own shorter default, which is a different string and trips
 * that check.
 *
 * The two windows MUST also keep sharing that folder (rather than giving the
 * agent window a private `dataDirectory`): it reads the theme out of the main
 * window's `haru-storage` localStorage key (see `agent-window/theme.ts`), so a
 * private folder would silently break theme persistence.
 *
 * @see https://learn.microsoft.com/microsoft-edge/webview2/
 */
export const AGENT_WINDOW_BROWSER_ARGS =
  '--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --enable-features=ParallelDownloading --process-per-site --disk-cache-size=33554432';

/** Same WebView2 args as the agent window; both share one user-data folder. */
const AGENT_WINDOW_OPTIONS = {
  url: 'agent.html',
  title: 'Aleph Agent',
  width: 1200,
  height: 820,
  minWidth: 900,
  minHeight: 620,
  decorations: false,
  transparent: true,
  shadow: true,
  // Not declared by `@tauri-apps/api`'s `WindowOptions`, but Tauri's Rust
  // `WindowConfig` accepts it and the options object is forwarded verbatim.
  additionalBrowserArgs: AGENT_WINDOW_BROWSER_ARGS,
} as unknown as WebviewWindowOptions;

/**
 * Compile-time flavor flag: `vite build --mode ade` ships the Agent Desktop
 * (agent.html + crew.html) without the IDE entry, so `index.html` does not
 * exist in that bundle. Vite statically replaces `import.meta.env.MODE`, which
 * makes this branch dead code (and tree-shaken) in every other build, including
 * tests and `tauri dev`.
 */
const ADE_ONLY = import.meta.env.MODE === 'ade';

/**
 * The IDE window, created on demand from the ADE. `main` is declared with
 * `create: false` in `tauri.conf.json`, so nothing exists until a switch,
 * a file handoff or the agent's own "open IDE" action asks for it.
 */
const MAIN_WINDOW_OPTIONS = {
  url: 'index.html',
  title: 'Aleph',
  width: 1280,
  height: 800,
  minWidth: 900,
  minHeight: 560,
  decorations: false,
  transparent: true,
  shadow: true,
  additionalBrowserArgs: AGENT_WINDOW_BROWSER_ARGS,
} as unknown as WebviewWindowOptions;

/**
 * The Crew window: its own HTML entry (`crew.html`), declared with
 * `create: false` in `tauri.conf.json`. It is a first-class surface like the
 * ADE and the IDE, not a panel inside the ADE, and it can be opened from any
 * window (or independently in dev) through {@link openCrewWindow}.
 */
const CREW_WINDOW_OPTIONS = {
  url: 'crew.html',
  title: 'Aleph Crew',
  width: 1180,
  height: 800,
  minWidth: 860,
  minHeight: 560,
  decorations: false,
  transparent: true,
  shadow: true,
  additionalBrowserArgs: AGENT_WINDOW_BROWSER_ARGS,
} as unknown as WebviewWindowOptions;

/** How long to wait for `tauri://created` before calling the launch failed. */
const CREATION_TIMEOUT_MS = 15_000;

/** Evaluated lazily so WebView2 injection can land before first call. */
function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

function describeError(error: unknown): string {
  if (typeof error === 'string') return error;
  if (error && typeof error === 'object' && 'message' in error) {
    return String((error as { message: unknown }).message);
  }
  try {
    return JSON.stringify(error) ?? String(error);
  } catch {
    return String(error);
  }
}

/**
 * The one user-visible failure channel. Every silent `.catch(() => false)` in
 * this module used to turn a hard launch failure into "clicking the button does
 * nothing", which is undiagnosable without this.
 */
async function reportFailure(what: string, error: unknown): Promise<void> {
  console.error(`[haru-xw] ${what}:`, error);
  try {
    const { useStore } = await import('../store');
    useStore.getState().addNotification(`${what}: ${describeError(error)}`, 'error');
  } catch {
    // No toast host in this webview (the agent window has no Toasts mount) —
    // the console line above is all we can do.
  }
}

/**
 * Cross-window sends to the agent window are held until it has mounted its
 * listeners.
 *
 * `tauri://created` only means the HWND + WebView2 controller exist; the
 * document may still be loading, so a
 * `newConversation` emitted straight after launch is dropped on the floor. The
 * agent window announces {@link XW_EVENTS.agentReady} from the same effect that
 * registers those listeners, and the queue is drained exactly once.
 */
let agentReady = false;
let agentReadyAnnounced = false;
let watchingAgentReady = false;
const queuedForAgent: Array<{ event: string; payload: unknown }> = [];

function flushQueuedForAgent(): void {
  const queued = queuedForAgent.splice(0, queuedForAgent.length);
  for (const item of queued) {
    void emitToLabel(AGENT_WINDOW_LABEL, item.event, item.payload);
  }
}

/**
 * Declare this webview able to receive agent-window events. Called by the agent
 * window once its listeners are live; safe (and idempotent) to call from the
 * main window, where it only installs the readiness watcher.
 */
export function markAgentWindowReady(): void {
  agentReady = true;
  if (!agentReadyAnnounced) {
    agentReadyAnnounced = true;
    void emitToLabel(MAIN_WINDOW_LABEL, XW_EVENTS.agentReady, { ts: Date.now() });
  }
  flushQueuedForAgent();
}

/** The IDE can be created after the agent's initial readiness announcement. */
export function replyAgentWindowReady(): void {
  if (agentReady) void emitToLabel(MAIN_WINDOW_LABEL, XW_EVENTS.agentReady, { ts: Date.now() });
}

function watchAgentReady(): void {
  if (watchingAgentReady) return;
  watchingAgentReady = true;
  void listen(XW_EVENTS.agentReady, () => {
    agentReady = true;
    flushQueuedForAgent();
  }).then(() => emitToLabel(AGENT_WINDOW_LABEL, XW_EVENTS.agentReadyRequest)).catch((e) => {
    watchingAgentReady = false;
    void reportFailure('Could not watch for the agent window becoming ready', e);
  });
}

/**
 * Un-minimise and raise an already-open window.
 *
 * A transparent, undecorated WebView2 window that was minimised comes back
 * looking absent, so restore before focusing. Both checks are guarded: a bare
 * `unminimize()` would knock a maximised window back to its normal size.
 */
async function raiseWindow(
  win: Pick<Window, 'isMinimized' | 'unminimize' | 'isVisible' | 'show' | 'setFocus'>,
  name: string,
): Promise<boolean> {
  try {
    if (await win.isMinimized()) await win.unminimize();
    if (!(await win.isVisible())) await win.show();
    await win.setFocus();
    return true;
  } catch (e) {
    await reportFailure(`The ${name} window is open but could not be raised`, e);
    return false;
  }
}

async function raiseAgentWindow(win: WebviewWindow): Promise<boolean> {
  return raiseWindow(win, 'agent');
}

async function launchAgentWindow(): Promise<boolean> {
  watchAgentReady();

  let existing: WebviewWindow | null = null;
  try {
    existing = await WebviewWindow.getByLabel(AGENT_WINDOW_LABEL);
  } catch (e) {
    await reportFailure('Could not look up the agent window', e);
    return false;
  }
  if (existing) return raiseAgentWindow(existing);

  agentReady = false;
  const created = await createWindow(AGENT_WINDOW_LABEL, AGENT_WINDOW_OPTIONS, 'agent');
  if (!created) return false;
  try {
    const opened = await WebviewWindow.getByLabel(AGENT_WINDOW_LABEL);
    return opened ? raiseAgentWindow(opened) : true;
  } catch {
    // The window exists (creation resolved); a failed re-query is not a
    // reason to report the launch as failed.
    return true;
  }
}

/** Same raise-or-create flow for the on-demand IDE window. */
async function launchMainWindow(): Promise<boolean> {
  if (ADE_ONLY) {
    // ADE-only bundle: `index.html` is not embedded, so creating the window
    // would show a blank 404 document. Tell the person instead.
    console.warn('[haru-xw] The IDE window is not part of this ADE-only build.');
    try {
      const { useStore } = await import('../store');
      useStore.getState().addNotification(
        'This build ships the Agent Desktop only — the IDE is not included.',
        'info',
      );
    } catch {
      // No toast host in this webview; the console line above is all we can do.
    }
    return false;
  }
  let existing: WebviewWindow | null = null;
  try {
    existing = await WebviewWindow.getByLabel(MAIN_WINDOW_LABEL);
  } catch (e) {
    await reportFailure('Could not look up the IDE window', e);
    return false;
  }
  if (existing) return raiseWindow(existing, 'IDE');

  const created = await createWindow(MAIN_WINDOW_LABEL, MAIN_WINDOW_OPTIONS, 'IDE');
  if (!created) return false;
  try {
    const opened = await WebviewWindow.getByLabel(MAIN_WINDOW_LABEL);
    return opened ? raiseWindow(opened, 'IDE') : true;
  } catch {
    return true;
  }
}

/**
 * Raise the Crew window, creating it when it is not open. One crew window is
 * the whole point: a second create for the same label fails and would surface
 * as a spurious error, so an existing window is only raised.
 */
async function launchCrewWindow(): Promise<boolean> {
  let existing: WebviewWindow | null = null;
  try {
    existing = await WebviewWindow.getByLabel(CREW_WINDOW_LABEL);
  } catch (e) {
    await reportFailure('Could not look up the Crew window', e);
    return false;
  }
  if (existing) return raiseWindow(existing, 'Crew');

  const created = await createWindow(CREW_WINDOW_LABEL, CREW_WINDOW_OPTIONS, 'Crew');
  if (!created) return false;
  try {
    const opened = await WebviewWindow.getByLabel(CREW_WINDOW_LABEL);
    return opened ? raiseWindow(opened, 'Crew') : true;
  } catch {
    return true;
  }
}

/** Shared create-and-wait used by both windows. */
async function createWindow(
  label: string,
  options: WebviewWindowOptions,
  name: string,
): Promise<boolean> {
  try {
    const created = new WebviewWindow(label, options);
    // Per Tauri docs the constructor returns immediately; success and failure
    // arrive as one-shot `tauri://created` / `tauri://error`.
    return await new Promise<boolean>((resolve) => {
      const timeout = setTimeout(() => {
        void reportFailure(
          `The ${name} window never finished opening`,
          new Error(`no tauri://created within ${CREATION_TIMEOUT_MS}ms`),
        );
        resolve(false);
      }, CREATION_TIMEOUT_MS);

      void created.once('tauri://created', () => {
        clearTimeout(timeout);
        resolve(true);
      });
      void created.once('tauri://error', (event) => {
        clearTimeout(timeout);
        void reportFailure(`The ${name} window failed to open`, event.payload);
        resolve(false);
      });
    });
  } catch (e) {
    await reportFailure(`The ${name} window failed to open`, e);
    return false;
  }
}

/**
 * In-flight launch, shared by every concurrent caller for that window.
 *
 * The titlebar button, `Ctrl+T`/`+`, the agents chip and the command palette all
 * funnel here, and several of them fire in the same tick. Without this a second
 * `create_webview_window` for a label that already exists would surface as a
 * spurious "failed to open" toast for an intent that is already satisfied.
 */
let agentLaunch: Promise<boolean> | null = null;
let mainLaunch: Promise<boolean> | null = null;
let crewLaunch: Promise<boolean> | null = null;

/** Bring the ADE forward, creating its window if it is not open yet. */
export function openAgentWindow(): Promise<boolean> {
  agentLaunch ??= launchAgentWindow().finally(() => {
    agentLaunch = null;
  });
  return agentLaunch;
}

/** Bring the IDE window forward, creating it when it is not open yet. */
export function openMainWindow(): Promise<boolean> {
  mainLaunch ??= launchMainWindow().finally(() => {
    mainLaunch = null;
  });
  return mainLaunch;
}

/** Bring the Crew window forward, creating it when it is not open yet. */
export function openCrewWindow(): Promise<boolean> {
  crewLaunch ??= launchCrewWindow().finally(() => {
    crewLaunch = null;
  });
  return crewLaunch;
}

/**
 * Close the Crew window when it is open. The window is independent of the
 * app: closing it leaves the ADE and the IDE running (Tauri only exits when
 * every window is gone, and the ADE is always there).
 */
export async function closeCrewWindow(): Promise<boolean> {
  try {
    const existing = await WebviewWindow.getByLabel(CREW_WINDOW_LABEL);
    if (!existing) return false;
    await existing.close();
    return true;
  } catch (e) {
    await reportFailure('Could not close the Crew window', e);
    return false;
  }
}

async function emitToLabel<T>(label: string, event: string, payload?: T): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  try {
    await emitTo(label, event, payload);
    return true;
  } catch (e) {
    // Expected and not actionable: the target window simply is not running
    // (the theme broadcast fires on every theme change, agent window or not).
    // Anything else is a real failure and gets the full treatment.
    if (describeError(e).includes('not found')) {
      console.debug(`[haru-xw] ${label} is not running, dropped "${event}"`);
      return false;
    }
    await reportFailure(`Could not send "${event}" to the ${label} window`, e);
    return false;
  }
}

export async function emitToAgentWindow<T>(
  event: XwEventName | string,
  payload?: T,
): Promise<boolean> {
  if (!agentReady) {
    if (!isAgentWebview() && isTauriRuntime()) watchAgentReady();
    // Coalesce by event name so an unopened agent window cannot grow the queue
    // without bound (the theme broadcast fires on every theme change). Last
    // write wins, which is the right semantic for every event we queue: a
    // stale theme is worthless and a second "new conversation" is redundant.
    const existing = queuedForAgent.findIndex((item) => item.event === event);
    if (existing >= 0) queuedForAgent[existing] = { event, payload };
    else queuedForAgent.push({ event, payload });
    return true;
  }
  return emitToLabel(AGENT_WINDOW_LABEL, event, payload);
}

export async function emitToMainWindow<T>(
  event: XwEventName | string,
  payload?: T,
): Promise<boolean> {
  return emitToLabel(MAIN_WINDOW_LABEL, event, payload);
}

export async function focusMainWindow(): Promise<boolean> {
  return openMainWindow();
}

/**
 * Raise the ADE on a persistent bot's thread. Inside the agent window this
 * is a local DOM event (instant, no IPC); from the IDE the payload is
 * written to the shared handoff key before the window is raised (so a
 * freshly created webview still applies it on boot) and then emitted.
 */
export async function openBotThreadInAgent(payload: OpenBotThreadPayload): Promise<boolean> {
  if (!payload?.threadId) return false;
  if (isAgentWebview()) {
    window.dispatchEvent(new CustomEvent<OpenBotThreadPayload>(XW_EVENTS.openBotThread, { detail: payload }));
    return true;
  }
  try {
    localStorage.setItem(PENDING_OPEN_BOT_THREAD_KEY, JSON.stringify(payload));
  } catch {
    /* storage can be unavailable; the live event still works */
  }
  const opened = await openAgentWindow();
  if (!opened) return false;
  await emitToAgentWindow<OpenBotThreadPayload>(XW_EVENTS.openBotThread, payload);
  return true;
}

/** Read-and-consume the pending bot-thread handoff (ADE boot). */
export function takePendingOpenBotThread(): OpenBotThreadPayload | null {
  try {
    const raw = localStorage.getItem(PENDING_OPEN_BOT_THREAD_KEY);
    if (!raw) return null;
    localStorage.removeItem(PENDING_OPEN_BOT_THREAD_KEY);
    const parsed = JSON.parse(raw) as OpenBotThreadPayload;
    return parsed?.threadId ? parsed : null;
  } catch {
    return null;
  }
}

function writePendingOpenProject(payload: OpenProjectPayload): void {
  try {
    localStorage.setItem(PENDING_OPEN_PROJECT_KEY, JSON.stringify(payload));
  } catch {
    /* storage can be unavailable; the live event still works */
  }
}

/**
 * A normal handoff replaces the IDE workspace; an `ifEmpty` handoff (window
 * switch) only fills a hub that has no project yet.
 */
export function shouldApplyOpenProject(
  payload: OpenProjectPayload,
  currentProjectPath?: string | null,
): boolean {
  if (!payload?.dir) return false;
  if (payload.ifEmpty && currentProjectPath) return false;
  return true;
}

/**
 * Open the IDE on a thread's project. The payload is written to the shared
 * handoff key before the window is raised, so a freshly created webview (which
 * may not have its event listeners yet) still applies it on boot. An already
 * open IDE only applies it when the payload allows it (`ifEmpty` never
 * replaces a workspace the person is editing).
 */
export async function openProjectInMainWindow(payload: OpenProjectPayload): Promise<boolean> {
  if (!payload?.dir) return false;
  writePendingOpenProject(payload);
  const opened = await openMainWindow();
  if (!opened) return false;
  await emitToLabel(MAIN_WINDOW_LABEL, XW_EVENTS.openProject, payload);
  return true;
}

/**
 * Subscribe to a cross-window event inside this webview.
 * Pair with the emit* helpers above (`listen` receives what any
 * `emit`/`emitTo` delivered to this label).
 */
export function listenXw<T>(
  event: XwEventName | string,
  cb: EventCallback<T>,
): Promise<UnlistenFn> {
  return listen<T>(event, cb);
}
