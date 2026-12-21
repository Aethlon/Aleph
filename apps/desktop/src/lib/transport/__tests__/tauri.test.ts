/**
 * The Tauri transport: does it hand the backend exactly what it handed it
 * before the seam existed?
 *
 * `@tauri-apps/api/event` is mocked locally because the global setup stub
 * covers only `listen` and `emit` - `emitTo` is asserted on here, and a global
 * stub would shadow it. `__TAURI_INTERNALS__` is installed and removed per test
 * because it is the one probe the whole runtime hinges on.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const { tauriListen, tauriEmitTo } = vi.hoisted(() => ({
  tauriListen: vi.fn(),
  tauriEmitTo: vi.fn(),
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: tauriListen,
  emitTo: tauriEmitTo,
  emit: vi.fn().mockResolvedValue(null),
}));

import { createTauriTransport } from '../tauri';
import { TransportTimeoutError, TransportUnavailableError } from '../types';

const internalsInvoke = vi.fn();
const internalsConvert = vi.fn();

function installTauri(): void {
  (window as unknown as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {
    invoke: internalsInvoke,
    convertFileSrc: internalsConvert,
  };
}

function removeTauri(): void {
  delete (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
}

beforeEach(() => {
  vi.clearAllMocks();
  internalsInvoke.mockResolvedValue('ok');
  tauriListen.mockResolvedValue(() => {});
  tauriEmitTo.mockResolvedValue(undefined);
});

afterEach(() => {
  removeTauri();
});

describe('tauri transport: identity and availability', () => {
  it('identifies itself and claims every capability', () => {
    const t = createTauriTransport();
    expect(t.id).toBe('tauri-inproc');
    expect(t.capabilities).toEqual({
      windowControl: true,
      windowCreation: true,
      dialog: true,
      pluginPassthrough: true,
    });
  });

  it('is available with a working __TAURI_INTERNALS__', () => {
    installTauri();
    expect(createTauriTransport().isAvailable()).toBe(true);
  });

  it('is not available without one', () => {
    removeTauri();
    expect(createTauriTransport().isAvailable()).toBe(false);
  });

  it('is not available when the internals object cannot invoke', () => {
    // The three pre-existing `inTauri()` probes test `'__TAURI_INTERNALS__' in
    // window` only, so this is deliberately stricter: an object that cannot
    // invoke is not a usable runtime, and reporting otherwise turns every
    // later call into a TypeError.
    (window as unknown as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {};
    expect(createTauriTransport().isAvailable()).toBe(false);
  });
});

describe('tauri transport: invoke', () => {
  it('delegates with the exact cmd and args', async () => {
    installTauri();
    internalsInvoke.mockResolvedValue({ epoch: 7 });

    const result = await createTauriTransport().invoke<{ epoch: number }>('list_directory', {
      path: 'C:/p',
      expanded: ['src'],
      epoch: 7,
    });

    expect(result).toEqual({ epoch: 7 });
    expect(internalsInvoke).toHaveBeenCalledTimes(1);
    expect(internalsInvoke).toHaveBeenCalledWith(
      'list_directory',
      { path: 'C:/p', expanded: ['src'], epoch: 7 },
      undefined,
    );
  });

  it('defaults args to {}, exactly as @tauri-apps/api/core does', async () => {
    installTauri();
    await createTauriTransport().invoke('config_load');
    expect(internalsInvoke).toHaveBeenCalledWith('config_load', {}, undefined);
  });

  it('passes a plugin command through untouched', async () => {
    // `components/SlidePanelViewer.tsx:83,107` invoke this raw string instead
    // of going through the plugin module. A transport that filtered or
    // namespaced `plugin:*` would break both buttons with a silent no-op.
    installTauri();
    await createTauriTransport().invoke('plugin:opener|open_path', { path: 'C:/p/deck.pdf' });
    expect(internalsInvoke).toHaveBeenCalledWith('plugin:opener|open_path', { path: 'C:/p/deck.pdf' }, undefined);
  });

  it('forwards headers when given, and nothing when not', async () => {
    installTauri();
    const t = createTauriTransport();

    await t.invoke('lsp_request', { id: 1 }, { headers: { 'X-Lsp-Id': '1' } });
    expect(internalsInvoke).toHaveBeenLastCalledWith('lsp_request', { id: 1 }, { headers: { 'X-Lsp-Id': '1' } });

    // Tauri's Rust `InvokeOptions` has a required `headers` field, so
    // forwarding `{ headers: undefined }` would be a deserialisation failure.
    await t.invoke('lsp_request', { id: 2 }, {});
    expect(internalsInvoke).toHaveBeenLastCalledWith('lsp_request', { id: 2 }, undefined);
  });

  it('rejects with a typed, catchable error outside Tauri', async () => {
    removeTauri();
    const err = await createTauriTransport()
      .invoke('anything')
      .catch((e: unknown) => e);
    expect(err).toBeInstanceOf(TransportUnavailableError);
    expect((err as Error).message).toContain('tauri-inproc');
    expect((err as Error).message).toContain('__TAURI_INTERNALS__');
  });

  it('rejects with TransportTimeoutError when the deadline passes', async () => {
    vi.useFakeTimers();
    try {
      installTauri();
      internalsInvoke.mockReturnValue(new Promise(() => {}));
      const pending = createTauriTransport()
        .invoke('slow_command', {}, { timeoutMs: 50 })
        .catch((e: unknown) => e);
      await vi.advanceTimersByTimeAsync(51);
      const err = await pending;
      expect(err).toBeInstanceOf(TransportTimeoutError);
      expect((err as Error).message).toContain('slow_command');
    } finally {
      vi.useRealTimers();
    }
  });

  it('resolves before the deadline without leaking the timer', async () => {
    vi.useFakeTimers();
    try {
      installTauri();
      internalsInvoke.mockResolvedValue('fast');
      await expect(createTauriTransport().invoke('quick', {}, { timeoutMs: 1000 })).resolves.toBe('fast');
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe('tauri transport: listen', () => {
  it('normalises a dotted bus name to the tauri wire name and unwraps the payload', async () => {
    installTauri();
    let handler: ((e: { payload: unknown }) => void) | undefined;
    const unlisten = () => {};
    tauriListen.mockImplementation(async (name: string, cb: (e: { payload: unknown }) => void) => {
      expect(name).toBe('session-tool-blocked');
      handler = cb;
      return unlisten;
    });

    const received: unknown[] = [];
    const returned = await createTauriTransport().listen<{ tool: string }>('session.tool.blocked', (p) =>
      received.push(p),
    );

    expect(returned).toBe(unlisten);
    handler?.({ payload: { tool: 'fs_write_file' } });
    // The payload, not Tauri's `{ event, id, payload }` envelope.
    expect(received).toEqual([{ tool: 'fs_write_file' }]);
  });

  it('accepts an already-hyphenated name unchanged', async () => {
    installTauri();
    tauriListen.mockResolvedValue(() => {});
    await createTauriTransport().listen('haru:search-hits', () => {});
    expect(tauriListen).toHaveBeenCalledWith('haru:search-hits', expect.any(Function));
  });

  it('preserves the colon in a mixed colon-and-dot name', async () => {
    installTauri();
    tauriListen.mockResolvedValue(() => {});
    await createTauriTransport().listen('haru:search.hits', () => {});
    expect(tauriListen).toHaveBeenCalledWith('haru:search-hits', expect.any(Function));
  });

  it('rejects outside Tauri rather than throwing a TypeError from deep inside', async () => {
    removeTauri();
    await expect(createTauriTransport().listen('session.finish', () => {})).rejects.toBeInstanceOf(
      TransportUnavailableError,
    );
  });
});

describe('tauri transport: emitTo and convertFileSrc', () => {
  it('addresses the label and leaves a dot-free name alone', async () => {
    installTauri();
    // The real `XW_EVENTS` names: colon and hyphen, no dots. Unchanged, so
    // the colon survives - the same rule as `listen`.
    await createTauriTransport().emitTo('haru-agent', 'haru-xw:session-started', { dir: 'C:/p' });
    expect(tauriEmitTo).toHaveBeenCalledWith('haru-agent', 'haru-xw:session-started', { dir: 'C:/p' });
  });

  it('normalises a dotted bus name, which emitTo would otherwise drop', async () => {
    // Tauri rejects a dot in an emitted event name, so a `emitTo` given the
    // canonical bus name fails at the IPC layer. Normalising here is what lets
    // window-to-window traffic move to the seam without a rename.
    installTauri();
    await createTauriTransport().emitTo('haru-agent', 'xw.session.started', { dir: 'C:/p' });
    expect(tauriEmitTo).toHaveBeenCalledWith('haru-agent', 'xw-session-started', { dir: 'C:/p' });
  });

  it('delegates convertFileSrc to the runtime', () => {
    installTauri();
    internalsConvert.mockReturnValue('http://asset.localhost/C%3A/p/a.png');
    expect(createTauriTransport().convertFileSrc?.('C:/p/a.png')).toBe('http://asset.localhost/C%3A/p/a.png');
    expect(internalsConvert).toHaveBeenCalledWith('C:/p/a.png', 'asset');
  });

  it('falls back to the raw path when there is no asset protocol', () => {
    removeTauri();
    expect(createTauriTransport().convertFileSrc?.('C:/p/a.png')).toBe('C:/p/a.png');
  });
});
