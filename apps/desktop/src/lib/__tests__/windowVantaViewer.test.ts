import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';

/**
 * The main-window half of the viewer handoff.
 *
 * The bug this guards is invisible from the UI: a project emitted before the
 * viewer's listener is mounted is dropped by Tauri with no error, and the window
 * opens on the wrong project (or none) while the sender believes it succeeded.
 */

const readyListeners: Array<() => void> = [];
const emitTo = vi.fn().mockResolvedValue(undefined);
const listen = vi.fn((event: string, cb: () => void) => {
  if (event === 'vanta-viewer:ready') readyListeners.push(cb);
  return Promise.resolve(() => {});
});

const windowStubs = {
  focus: vi.fn().mockResolvedValue(undefined),
  minimized: false,
  visible: true,
};

let getByLabelImpl: () => FakeWebviewWindow | null = () => null;

class FakeWebviewWindow {
  static created: FakeWebviewWindow[] = [];
  static existing: FakeWebviewWindow | null = null;
  once: (event: string, cb: () => void) => void;
  constructor(public label: string, public options: unknown) {
    FakeWebviewWindow.created.push(this);
    // Tauri's constructor returns before the window exists; success arrives as a
    // one-shot event on a later tick. Reproduce that ordering so the test sees
    // the real race rather than a synchronously-created window.
    this.once = (event, cb) => {
      if (event === 'tauri://created') setTimeout(cb, 0);
    };
  }
  isMinimized = vi.fn(async () => windowStubs.minimized);
  isVisible = vi.fn(async () => windowStubs.visible);
  unminimize = vi.fn(async () => undefined);
  show = vi.fn(async () => undefined);
  setFocus = vi.fn(() => windowStubs.focus());
}

vi.mock('@tauri-apps/api/webviewWindow', () => ({
  WebviewWindow: Object.assign(FakeWebviewWindow, {
    getByLabel: vi.fn(() => Promise.resolve(getByLabelImpl())),
  }),
}));

vi.mock('@tauri-apps/api/event', () => ({
  emitTo: (...args: unknown[]) => emitTo(...args),
  listen: (...args: [string, () => void]) => listen(...args),
  emit: vi.fn().mockResolvedValue(undefined),
}));

function load(): Promise<typeof import('../windowVantaViewer')> {
  return import('../windowVantaViewer');
}

beforeEach(() => {
  emitTo.mockClear();
  listen.mockClear();
  readyListeners.length = 0;
  FakeWebviewWindow.created = [];
  getByLabelImpl = () => null;
  windowStubs.minimized = false;
  windowStubs.visible = true;
  (globalThis as Record<string, unknown>).window = {
    __TAURI_INTERNALS__: {},
  };
  vi.resetModules();
});

afterEach(() => {
  delete (globalThis as Record<string, unknown>).window;
});

describe('openVantaViewer', () => {
  it('creates one window carrying the project in its URL', async () => {
    const mod = await load();
    const opened = await mod.openVantaViewer('C:\\proj\\alpha');

    expect(opened).toBe(true);
    expect(FakeWebviewWindow.created).toHaveLength(1);
    expect(FakeWebviewWindow.created[0].options).toMatchObject({
      url: 'vanta-viewer.html?dir=C%3A%5Cproj%5Calpha',
    });
  });

  it('opens with no parameter when there is no project to show', async () => {
    const mod = await load();
    await mod.openVantaViewer(null);
    expect(FakeWebviewWindow.created[0].options).toMatchObject({ url: 'vanta-viewer.html' });
  });

  it('focuses the existing window instead of stacking a second one', async () => {
    const existing = new FakeWebviewWindow('vanta-viewer', {});
    FakeWebviewWindow.created = [];
    getByLabelImpl = () => existing;

    const mod = await load();
    await mod.openVantaViewer('C:\\proj\\alpha');

    expect(FakeWebviewWindow.created).toHaveLength(0);
    expect(existing.setFocus).toHaveBeenCalled();
  });

  it('restores a minimised viewer before focusing it', async () => {
    windowStubs.minimized = true;
    const existing = new FakeWebviewWindow('vanta-viewer', {});
    getByLabelImpl = () => existing;

    const mod = await load();
    await mod.openVantaViewer(null);

    expect(existing.unminimize).toHaveBeenCalled();
    expect(existing.setFocus).toHaveBeenCalled();
  });

  it('does nothing outside the Tauri runtime', async () => {
    delete (globalThis as Record<string, unknown>).window;
    const mod = await load();
    await expect(mod.openVantaViewer('C:\\proj\\alpha')).resolves.toBe(false);
    expect(FakeWebviewWindow.created).toHaveLength(0);
  });
});

describe('viewer project handoff', () => {
  it('queues the project until the viewer announces readiness', async () => {
    const mod = await load();
    await mod.emitProjectToVantaViewer('C:\\proj\\alpha');

    // Not ready yet: nothing is sent, and nothing is lost either.
    const projectSends = () =>
      emitTo.mock.calls.filter((call) => call[1] === 'vanta-viewer:project');
    expect(projectSends()).toHaveLength(0);

    mod.markVantaViewerReady();
    await Promise.resolve();
    await Promise.resolve();
    expect(projectSends()).toHaveLength(1);
    expect(projectSends()[0][2]).toBe('C:\\proj\\alpha');
  });

  it('sends immediately once the viewer is ready', async () => {
    const mod = await load();
    mod.markVantaViewerReady();
    await Promise.resolve();
    emitTo.mockClear();

    await mod.emitProjectToVantaViewer('C:\\proj\\beta');
    const projectSends = () =>
      emitTo.mock.calls.filter((call) => call[1] === 'vanta-viewer:project');
    expect(projectSends()).toHaveLength(1);
    expect(projectSends()[0][2]).toBe('C:\\proj\\beta');
  });

  it('keeps only the newest queued project', async () => {
    const mod = await load();
    await mod.emitProjectToVantaViewer('C:\\proj\\stale');
    await mod.emitProjectToVantaViewer('C:\\proj\\fresh');

    mod.markVantaViewerReady();
    await Promise.resolve();
    await Promise.resolve();

    const projectSends = emitTo.mock.calls.filter((call) => call[1] === 'vanta-viewer:project');
    expect(projectSends).toHaveLength(1);
    expect(projectSends[0][2]).toBe('C:\\proj\\fresh');
  });

  it('announces readiness to the main window exactly once', async () => {
    const mod = await load();
    mod.markVantaViewerReady();
    mod.markVantaViewerReady();
    await Promise.resolve();

    const ready = emitTo.mock.calls.filter((call) => call[1] === 'vanta-viewer:ready');
    expect(ready).toHaveLength(1);
  });

  it('drains a queued project when readiness arrives over the event', async () => {
    const mod = await load();
    await mod.emitProjectToVantaViewer('C:\\proj\\alpha');
    expect(emitTo.mock.calls.filter((c) => c[1] === 'vanta-viewer:project')).toHaveLength(0);

    // The main window learns about readiness from the same event the viewer sends.
    for (const cb of readyListeners) cb();
    expect(emitTo.mock.calls.filter((c) => c[1] === 'vanta-viewer:project')).toHaveLength(1);
  });

  it('refuses to send a null project rather than clearing the viewer', async () => {
    const mod = await load();
    mod.markVantaViewerReady();
    emitTo.mockClear();
    await mod.emitProjectToVantaViewer(null);
    expect(emitTo).not.toHaveBeenCalled();
  });
});