/**
 * Transport selection, and the free functions bound to it.
 *
 * `selection.ts` is reachable from the `@tauri-apps/api/core` alias target,
 * which 68 files import, so "no import-time side effects" is a correctness
 * property and not a style preference - these tests pin the observable half of
 * it: construction happens on first use, an unknown env value degrades to
 * Tauri instead of throwing, and every switch is reversible.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';

// `test/setup.ts` mocks `@tauri-apps/api/core` globally so app modules stop at
// the shim in jsdom. These tests are about the seam *below* the shim - the free
// functions dispatching to whatever transport is selected - so the real shim
// has to run here. `index.ts` re-exports its `invoke`, which is why unmocking
// the specifier is what restores the delegation under test.
vi.unmock('@tauri-apps/api/core');
import {
  TRANSPORT_ENV_VAR,
  createTransport,
  getTransport,
  resolveTransportId,
  setTransport,
  type MockTransport,
} from '../selection';
import { capabilities, convertFileSrc, emitTo, invoke, listen, sandboxRoot } from '../index';
import type { HaruTransport } from '../types';

afterEach(() => {
  setTransport(null);
  vi.unstubAllEnvs();
});

describe('resolveTransportId', () => {
  it('defaults to tauri-inproc when the var is unset', () => {
    expect(resolveTransportId({})).toBe('tauri-inproc');
    expect(resolveTransportId({})).toBe(resolveTransportId());
  });

  it('selects the daemon for VITE_HARU_TRANSPORT=daemon', () => {
    expect(resolveTransportId({ [TRANSPORT_ENV_VAR]: 'daemon' })).toBe('daemon-ipc');
    expect(resolveTransportId({ [TRANSPORT_ENV_VAR]: 'daemon-ipc' })).toBe('daemon-ipc');
  });

  it('tolerates case and stray whitespace, because .env is hand-edited', () => {
    expect(resolveTransportId({ [TRANSPORT_ENV_VAR]: '  DAEMON  ' })).toBe('daemon-ipc');
  });

  it('falls back to tauri for an unknown or empty value rather than throwing', () => {
    // A typo in a .env must not take the app down at boot, and Tauri is the
    // only transport that works in a desktop build regardless.
    expect(resolveTransportId({ [TRANSPORT_ENV_VAR]: 'daemonn' })).toBe('tauri-inproc');
    expect(resolveTransportId({ [TRANSPORT_ENV_VAR]: '' })).toBe('tauri-inproc');
    expect(resolveTransportId({ [TRANSPORT_ENV_VAR]: 42 })).toBe('tauri-inproc');
  });

  it('reads the real import.meta.env by default, stubbed to simulate a build', () => {
    vi.stubEnv(TRANSPORT_ENV_VAR, 'daemon');
    expect(resolveTransportId()).toBe('daemon-ipc');
  });
});

describe('getTransport / setTransport', () => {
  it('defaults to the tauri transport and caches it', () => {
    const first = getTransport();
    expect(first.id).toBe('tauri-inproc');
    expect(getTransport()).toBe(first);
  });

  it('follows VITE_HARU_TRANSPORT=daemon on first use', () => {
    vi.stubEnv(TRANSPORT_ENV_VAR, 'daemon');
    setTransport(null);
    expect(getTransport().id).toBe('daemon-ipc');
    expect(getTransport().isAvailable()).toBe(false);
  });

  it('setTransport overrides the env by id', () => {
    setTransport('mock');
    expect(getTransport().id).toBe('mock');
  });

  it('setTransport accepts an instance and returns that exact object', () => {
    const custom = createTransport('daemon-ipc');
    setTransport(custom);
    expect(getTransport()).toBe(custom);
  });

  it('setTransport(null) restores env-driven selection', () => {
    vi.stubEnv(TRANSPORT_ENV_VAR, 'daemon');
    setTransport('mock');
    expect(getTransport().id).toBe('mock');
    setTransport(null);
    expect(getTransport().id).toBe('daemon-ipc');
  });

  it('never returns null and never throws, even with no Tauri runtime', () => {
    setTransport(null);
    const t = getTransport();
    expect(t).toBeTruthy();
    expect(t.isAvailable()).toBe(false);
  });
});

describe('the seam free functions', () => {
  it('dispatch through the selected transport', async () => {
    const transport: HaruTransport = {
      id: 'mock',
      capabilities: { windowControl: false, windowCreation: false, dialog: false, pluginPassthrough: false },
      isAvailable: () => true,
      invoke: vi.fn().mockResolvedValue('from-transport'),
      listen: vi.fn().mockResolvedValue(() => {}),
      emitTo: vi.fn().mockResolvedValue(undefined),
      convertFileSrc: () => 'asset://x',
      sandboxRoot: vi.fn().mockResolvedValue('C:/p'),
    };
    setTransport(transport);

    await expect(invoke('read_file', { path: 'a' })).resolves.toBe('from-transport');
    expect(transport.invoke).toHaveBeenCalledWith('read_file', { path: 'a' }, undefined);

    await expect(listen('session.finish', () => {})).resolves.toBeTypeOf('function');
    expect(transport.listen).toHaveBeenCalledWith('session.finish', expect.any(Function));

    await expect(emitTo('haru-agent', 'xw.ready', { a: 1 })).resolves.toBeUndefined();
    expect(transport.emitTo).toHaveBeenCalledWith('haru-agent', 'xw.ready', { a: 1 });

    await expect(sandboxRoot()).resolves.toBe('C:/p');
    expect(transport.sandboxRoot).toHaveBeenCalled();

    expect(convertFileSrc('C:/p/a.png')).toBe('asset://x');
    expect(capabilities()).toBe(transport.capabilities);
  });

  it('convertFileSrc falls back to the path when the transport cannot serve assets', () => {
    const transport = createTransport('daemon-ipc');
    setTransport(transport);
    expect(convertFileSrc('C:/p/a.png')).toBe('C:/p/a.png');
  });
});

describe('the mock transport', () => {
  it('records commands instead of answering them', async () => {
    const mock = createTransport('mock') as MockTransport;
    setTransport(mock);

    await expect(invoke('list_directory', { path: 'C:/p' })).resolves.toBeNull();
    await invoke('config_load');
    expect(mock.calls.map((c) => c.cmd)).toEqual(['list_directory', 'config_load']);
  });
});
