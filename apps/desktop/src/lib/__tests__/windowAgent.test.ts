import { describe, expect, it, vi, beforeEach, afterEach } from 'vitest';

const mocks = vi.hoisted(() => ({
  webviewGetByLabel: vi.fn(),
  constructorSpy: vi.fn(),
  emitTo: vi.fn().mockResolvedValue(undefined),
  listen: vi.fn().mockResolvedValue(() => {}),
}));

vi.mock('@tauri-apps/api/window', () => ({
  Window: { getByLabel: vi.fn() },
}));

vi.mock('@tauri-apps/api/webviewWindow', () => {
  class WebviewWindow {
    static getByLabel = mocks.webviewGetByLabel;

    constructor(label: string, options: unknown) {
      mocks.constructorSpy(label, options);
    }

    once(event: string, cb: (event: unknown) => void) {
      if (event === 'tauri://created') queueMicrotask(() => cb({}));
    }
  }

  return { WebviewWindow };
});

vi.mock('@tauri-apps/api/event', () => ({
  emitTo: mocks.emitTo,
  listen: mocks.listen,
}));

type WindowModule = typeof import('../windowAgent');

let mod: WindowModule;

function fakeWindow(overrides: Record<string, unknown> = {}) {
  return {
    isMinimized: vi.fn().mockResolvedValue(false),
    unminimize: vi.fn().mockResolvedValue(undefined),
    isVisible: vi.fn().mockResolvedValue(true),
    show: vi.fn().mockResolvedValue(undefined),
    setFocus: vi.fn().mockResolvedValue(undefined),
    ...overrides,
  };
}

beforeEach(async () => {
  mocks.webviewGetByLabel.mockReset();
  mocks.constructorSpy.mockReset();
  mocks.emitTo.mockReset().mockResolvedValue(undefined);
  mocks.listen.mockReset().mockResolvedValue(() => {});
  localStorage.clear();
  window.history.replaceState({}, '', '/');
  Object.defineProperty(window, '__TAURI_INTERNALS__', {
    value: {},
    configurable: true,
  });
  vi.resetModules();
  mod = await import('../windowAgent');
});

afterEach(() => {
  window.history.replaceState({}, '', '/');
  delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
});

describe('windowAgent separate windows', () => {
  it('raises the existing IDE window instead of creating another', async () => {
    const ide = fakeWindow({ isMinimized: vi.fn().mockResolvedValue(true) });
    mocks.webviewGetByLabel.mockResolvedValue(ide);

    await expect(mod.openMainWindow()).resolves.toBe(true);

    expect(mocks.webviewGetByLabel).toHaveBeenCalledWith('main');
    expect(mocks.constructorSpy).not.toHaveBeenCalled();
    expect(ide.unminimize).toHaveBeenCalledTimes(1);
    expect(ide.setFocus).toHaveBeenCalledTimes(1);
  });

  it('creates the IDE window on index.html when it is not open', async () => {
    const ide = fakeWindow();
    mocks.webviewGetByLabel.mockResolvedValueOnce(null).mockResolvedValue(ide);

    await expect(mod.openMainWindow()).resolves.toBe(true);

    expect(mocks.constructorSpy).toHaveBeenCalledTimes(1);
    const [label, options] = mocks.constructorSpy.mock.calls[0];
    expect(label).toBe('main');
    expect((options as { url: string }).url).toBe('index.html');
    expect(ide.setFocus).toHaveBeenCalledTimes(1);
  });

  it('creates the agent window on agent.html when it is not open', async () => {
    const agent = fakeWindow();
    mocks.webviewGetByLabel.mockResolvedValueOnce(null).mockResolvedValue(agent);

    await expect(mod.openAgentWindow()).resolves.toBe(true);

    expect(mocks.constructorSpy).toHaveBeenCalledTimes(1);
    const [label, options] = mocks.constructorSpy.mock.calls[0];
    expect(label).toBe('agent');
    expect((options as { url: string }).url).toBe('agent.html');
    expect(agent.setFocus).toHaveBeenCalledTimes(1);
  });

  it('hands a project to the IDE through the shared key and event', async () => {
    const ide = fakeWindow();
    mocks.webviewGetByLabel.mockResolvedValue(ide);
    const payload = { dir: 'C:/work/haru', path: 'C:/work/haru/src/app.ts' };

    await expect(mod.openProjectInMainWindow(payload)).resolves.toBe(true);

    expect(localStorage.getItem(mod.PENDING_OPEN_PROJECT_KEY)).toBe(JSON.stringify(payload));
    expect(mocks.emitTo).toHaveBeenCalledWith('main', mod.XW_EVENTS.openProject, payload);
    expect(ide.setFocus).toHaveBeenCalledTimes(1);
  });

  it('keeps only the project handoff key - there is no pending-surface key', () => {
    expect(mod).not.toHaveProperty('PENDING_SURFACE_KEY');
    expect(mod).not.toHaveProperty('consumePendingSurface');
    expect(mod).not.toHaveProperty('switchHaruSurface');
    expect(mod).not.toHaveProperty('registerSurfaceHost');
    expect(mod.XW_EVENTS).not.toHaveProperty('surfaceSwitch');
  });

  it('applies an ifEmpty handoff only while the IDE has no project', () => {
    expect(mod.shouldApplyOpenProject({ dir: 'C:/work/haru', ifEmpty: true }, null)).toBe(true);
    expect(mod.shouldApplyOpenProject({ dir: 'C:/work/haru', ifEmpty: true }, 'C:/other')).toBe(false);
    // Explicit opens (files, review links) still replace the workspace.
    expect(mod.shouldApplyOpenProject({ dir: 'C:/work/haru' }, 'C:/other')).toBe(true);
  });
});
