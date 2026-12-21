import { WebviewWindow } from '@tauri-apps/api/webviewWindow';
import { emitTo, listen } from '@tauri-apps/api/event';
import type { EventCallback, UnlistenFn } from '@tauri-apps/api/event';
import { MAIN_WINDOW_LABEL } from './windowAgent';

export const VANTA_VIEWER_LABEL = 'vanta-viewer';

export const VANTA_VIEWER_EVENTS = {
  /** Main window → viewer: the project to show. */
  project: 'vanta-viewer:project',
  /** Viewer → main window: listeners are mounted, sends will land. */
  ready: 'vanta-viewer:ready',
} as const;

type WebviewWindowOptions = NonNullable<ConstructorParameters<typeof WebviewWindow>[1]>;

/**
 * MUST stay byte-identical to `app.windows[0].additionalBrowserArgs` in
 * `backend/tauri.conf.json` — and to `AGENT_WINDOW_BROWSER_ARGS`. See
 * `windowAgent.ts` for why a mismatch makes `create_webview_window` fail with
 * 0x8007139F and no window at all.
 */
const VIEWER_WINDOW_BROWSER_ARGS =
  '--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --enable-features=ParallelDownloading --process-per-site --disk-cache-size=33554432';

const VIEWER_WINDOW_OPTIONS = {
  url: 'vanta-viewer.html',
  title: 'VANTA',
  width: 1480,
  height: 940,
  minWidth: 1100,
  minHeight: 700,
  // Standard decorations, unlike the main window: the inspector is a tool
  // window and a custom titlebar would only duplicate what the OS already draws.
  decorations: true,
  transparent: false,
  additionalBrowserArgs: VIEWER_WINDOW_BROWSER_ARGS,
} as unknown as WebviewWindowOptions;

const CREATION_TIMEOUT_MS = 15_000;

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

async function reportFailure(what: string, error: unknown): Promise<void> {
  console.error(`[vanta-viewer] ${what}:`, error);
  try {
    const { useStore } = await import('../store');
    useStore.getState().addNotification(`${what}: ${describeError(error)}`, 'error');
  } catch {
    // No toast host reachable from this module's caller in every context.
  }
}

async function emitToViewer<T>(event: string, payload?: T): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  try {
    await emitTo(VANTA_VIEWER_LABEL, event, payload);
    return true;
  } catch (e) {
    if (describeError(e).includes('not found')) {
      console.debug(`[vanta-viewer] ${VANTA_VIEWER_LABEL} is not running, dropped "${event}"`);
      return false;
    }
    await reportFailure(`Could not send "${event}" to the ${VANTA_VIEWER_LABEL} window`, e);
    return false;
  }
}

/**
 * Sends held until the viewer has mounted its listeners.
 *
 * `tauri://created` only means the window exists; the document is still loading,
 * so a project emitted straight after launch is dropped. The viewer announces
 * {@link VANTA_VIEWER_EVENTS.ready} from the effect that registers the listener,
 * and the queue is drained exactly once.
 */
let viewerReady = false;
let readyAnnounced = false;
let watchingReady = false;
let queuedProject: string | null = null;

export function markVantaViewerReady(): void {
  viewerReady = true;
  if (!readyAnnounced) {
    readyAnnounced = true;
    // Directed at the main window, matching the send it answers. A bare
    // `emitTo(event, payload)` would broadcast the "ready" signal app-wide and
    // look like `emitTo(label, event)` to a reader, which is how it ends up
    // filtered on the wrong argument slot.
    void emitTo(MAIN_WINDOW_LABEL, VANTA_VIEWER_EVENTS.ready, { ts: Date.now() }).catch(
      () => undefined,
    );
  }
  flushQueuedProject();
}

function flushQueuedProject(): void {
  if (queuedProject === null) return;
  const dir = queuedProject;
  queuedProject = null;
  void emitToViewer(VANTA_VIEWER_EVENTS.project, dir);
}

function watchViewerReady(): void {
  if (watchingReady) return;
  watchingReady = true;
  void listen(VANTA_VIEWER_EVENTS.ready, () => {
    viewerReady = true;
    flushQueuedProject();
  }).catch((e) => {
    watchingReady = false;
    void reportFailure('Could not watch for the VANTA viewer becoming ready', e);
  });
}

/**
 * Point the inspector at a project, queueing it if the window is not listening yet.
 *
 * Last write wins: a queued project that the viewer already showed from its URL
 * is stale the moment the user switches projects, and only the newest choice is
 * ever what they meant.
 */
export function emitProjectToVantaViewer(dir: string | null): Promise<boolean> {
  if (dir === null) return Promise.resolve(false);
  if (!viewerReady) {
    watchViewerReady();
    queuedProject = dir;
    return Promise.resolve(true);
  }
  return emitToViewer(VANTA_VIEWER_EVENTS.project, dir);
}

/** Subscribe to a viewer event from inside the viewer window. */
export function listenVantaViewer<T>(
  event: string,
  cb: EventCallback<T>,
): Promise<UnlistenFn> {
  return listen<T>(event, cb);
}

async function raiseViewer(win: WebviewWindow): Promise<boolean> {
  try {
    if (await win.isMinimized()) await win.unminimize();
    if (!(await win.isVisible())) await win.show();
    await win.setFocus();
    return true;
  } catch (e) {
    await reportFailure('The VANTA viewer is open but could not be raised', e);
    return false;
  }
}

/**
 * Open the inspector, focusing an existing window rather than stacking a second.
 *
 * Deduplicated: a double-click or two hotkeys in a row must not produce two
 * windows reading the same store.
 *
 * `dir` travels twice on purpose. The query parameter lets a freshly created
 * window render the right project before its first registry poll lands, and the
 * event covers both an existing window and one created before it was listening.
 */
async function launchViewer(dir: string | null): Promise<boolean> {
  const existing = await WebviewWindow.getByLabel(VANTA_VIEWER_LABEL);
  if (existing) {
    const raised = await raiseViewer(existing);
    if (dir) await emitProjectToVantaViewer(dir);
    return raised;
  }

  const options: WebviewWindowOptions = dir
    ? { ...VIEWER_WINDOW_OPTIONS, url: `vanta-viewer.html?dir=${encodeURIComponent(dir)}` }
    : VIEWER_WINDOW_OPTIONS;

  const created = new WebviewWindow(VANTA_VIEWER_LABEL, options);
  // Per Tauri docs the constructor returns immediately; success and failure
  // arrive as one-shot `tauri://created` / `tauri://error`.
  const opened = await new Promise<boolean>((resolve) => {
    const timeout = setTimeout(() => {
      void reportFailure(
        'The VANTA viewer never finished opening',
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
      void reportFailure('The VANTA viewer failed to open', event.payload);
      resolve(false);
    });
  });

  if (opened && dir) await emitProjectToVantaViewer(dir);
  return opened;
}

/**
 * In-flight launch, shared by every concurrent caller.
 *
 * The sidebar entry and a hotkey can fire in the same tick, and a second
 * `create_webview_window` for a live label surfaces as a spurious failure.
 */
let launch: Promise<boolean> | null = null;

export function openVantaViewer(dir: string | null): Promise<boolean> {
  if (!isTauriRuntime()) return Promise.resolve(false);
  watchViewerReady();
  launch ??= launchViewer(dir).catch((e) => {
    void reportFailure('The VANTA viewer failed to open', e);
    return false;
  }).finally(() => {
    launch = null;
  });
  return launch;
}