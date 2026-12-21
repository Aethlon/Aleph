/**
 * The daemon skeleton.
 *
 * The point of these tests is that the skeleton FAILS LOUDLY. Every method
 * without a connector must reject with a typed, catchable error in a
 * microtask, never hang, and never resolve to a plausible-looking default -
 * `sandboxRoot()` answering `null` because "no daemon, so no project" would
 * silently un-scope every `fs_*` command in the app.
 */
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  DAEMON_SANDBOX_ROOT_METHOD,
  DAEMON_URL_ENV,
  DAEMON_URL_STORAGE_KEY,
  createDaemonTransport,
  resolveDaemonEndpoint,
  type DaemonConnector,
  type DaemonEndpoint,
} from '../daemon';
import { TransportCapabilityError, TransportUnavailableError } from '../types';

const ENDPOINT: DaemonEndpoint = { url: 'unix:///run/haru/haru.sock', kind: 'unix' };

/** A connector that records calls instead of dialling anything. */
function fakeConnector(overrides: Partial<DaemonConnector> = {}): DaemonConnector {
  return {
    endpoint: ENDPOINT,
    call: vi.fn().mockResolvedValue(null),
    subscribe: vi.fn().mockResolvedValue(() => {}),
    ...overrides,
  };
}

/**
 * Fail fast if a promise ever settles to nothing. Without this a hanging
 * `listen()` would only surface as a 20 s suite timeout, which reads like a
 * machine problem rather than a broken contract.
 */
const HANG = Symbol('hung');
function notHung(p: Promise<unknown>): Promise<unknown | typeof HANG> {
  return Promise.race([p, new Promise((resolve) => setTimeout(() => resolve(HANG), 50))]);
}

afterEach(() => {
  vi.unstubAllEnvs();
  localStorage.clear();
});

describe('daemon transport: with no connector', () => {
  it('is unavailable and claims no window or plugin capability', () => {
    const t = createDaemonTransport({ endpoint: ENDPOINT });
    expect(t.id).toBe('daemon-ipc');
    expect(t.isAvailable()).toBe(false);
    expect(t.capabilities).toEqual({
      windowControl: false,
      windowCreation: false,
      dialog: false,
      pluginPassthrough: false,
    });
  });

  it('rejects invoke instead of hanging, and names the command and the endpoint', async () => {
    const t = createDaemonTransport({ endpoint: ENDPOINT });
    const outcome = await notHung(t.invoke('fs_read_text', { path: 'C:/p/a.ts' }).catch((e: unknown) => e));
    expect(outcome).toBeInstanceOf(TransportUnavailableError);
    expect((outcome as Error).message).toContain('fs_read_text');
    expect((outcome as Error).message).toContain(ENDPOINT.url);
  });

  it('rejects listen instead of hanging', async () => {
    const outcome = await notHung(createDaemonTransport({ endpoint: ENDPOINT }).listen('session.finish', () => {}).catch((e: unknown) => e));
    expect(outcome).toBeInstanceOf(TransportUnavailableError);
    expect((outcome as Error).message).toContain('session.finish');
  });

  it('rejects sandboxRoot instead of hanging, rather than answering null', async () => {
    // The failure that would matter: a silent `null` root means every scoped
    // `fs_*` command runs unscoped with only a log warning.
    const outcome = await notHung(createDaemonTransport({ endpoint: ENDPOINT }).sandboxRoot().catch((e: unknown) => e));
    expect(outcome).toBeInstanceOf(TransportUnavailableError);
    expect((outcome as Error).message).toContain(DAEMON_SANDBOX_ROOT_METHOD);
  });

  it('refuses emitTo, and refuses plugin commands by capability not by connection', async () => {
    const t = createDaemonTransport({ endpoint: ENDPOINT });
    const call = vi.fn();
    const withConnector = createDaemonTransport({ endpoint: ENDPOINT, connector: fakeConnector({ call }) });

    // Window-to-window routing does not exist over a socket.
    await expect(t.emitTo('haru-agent', 'xw.ready', {})).rejects.toBeInstanceOf(TransportCapabilityError);
    // `SlidePanelViewer.tsx:83,107` - the canary for pluginPassthrough.
    await expect(withConnector.invoke('plugin:opener|open_path', { path: 'C:/p/a.pdf' })).rejects.toBeInstanceOf(
      TransportCapabilityError,
    );
    // The connector is never even consulted, so the error names the real cause.
    expect(call).not.toHaveBeenCalled();
  });

  it('omits convertFileSrc entirely, so callers can detect the missing capability', () => {
    expect(createDaemonTransport({ endpoint: ENDPOINT }).convertFileSrc).toBeUndefined();
  });

  it('says so when no endpoint is configured either', async () => {
    const t = createDaemonTransport({ endpoint: null });
    const outcome = await notHung(t.invoke('x').catch((e: unknown) => e));
    expect((outcome as Error).message).toContain('<unresolved>');
  });
});

describe('daemon transport: with a connector', () => {
  it('is available', () => {
    expect(createDaemonTransport({ endpoint: ENDPOINT, connector: fakeConnector() }).isAvailable()).toBe(true);
  });

  it('asks the endpoint for the sandbox root rather than reading a client store', async () => {
    const call = vi.fn().mockResolvedValue('C:/project');
    const t = createDaemonTransport({ endpoint: ENDPOINT, connector: fakeConnector({ call }) });

    await expect(t.sandboxRoot()).resolves.toBe('C:/project');
    expect(call).toHaveBeenCalledWith(DAEMON_SANDBOX_ROOT_METHOD);
    // Server-authoritative means no `params` at all: the answer must not be a
    // function of anything the page could have influenced.
    expect(call.mock.calls[0]).toHaveLength(1);
  });

  it('normalises a blank or absent root to null, like the client-side rule', async () => {
    for (const answer of [null, '', '   ']) {
      const call = vi.fn().mockResolvedValue(answer);
      const t = createDaemonTransport({ endpoint: ENDPOINT, connector: fakeConnector({ call }) });
      await expect(t.sandboxRoot()).resolves.toBeNull();
    }
  });

  it('forwards an ordinary command unchanged', async () => {
    const call = vi.fn().mockResolvedValue({ nodes: [] });
    const t = createDaemonTransport({ endpoint: ENDPOINT, connector: fakeConnector({ call }) });

    await expect(t.invoke('list_directory', { path: 'C:/p' })).resolves.toEqual({ nodes: [] });
    expect(call).toHaveBeenCalledWith('list_directory', { path: 'C:/p' }, undefined);
  });

  it('subscribes with a DOTTED bus name - the payoff of mapping inside the transport', async () => {
    const subscribe = vi.fn().mockResolvedValue(() => {});
    const t = createDaemonTransport({ endpoint: ENDPOINT, connector: fakeConnector({ subscribe }) });

    await t.listen('session.tool.blocked', () => {});
    expect(subscribe).toHaveBeenCalledWith('session.tool.blocked', expect.any(Function));

    // And a legacy hyphenated call site still resolves to the same bus name.
    await t.listen('session-tool-blocked', () => {});
    expect(subscribe).toHaveBeenLastCalledWith('session.tool.blocked', expect.any(Function));
  });
});

describe('resolveDaemonEndpoint', () => {
  it('is null when nothing is configured - the normal case today', () => {
    expect(resolveDaemonEndpoint({}, storage())).toBeNull();
  });

  it('reads the build-time env var', () => {
    const resolved = resolveDaemonEndpoint({ [DAEMON_URL_ENV]: 'tcp://127.0.0.1:7777' }, storage());
    expect(resolved).toEqual({ url: 'tcp://127.0.0.1:7777', kind: 'tcp' });
  });

  it('falls back to localStorage, which is how the launcher points at a per-machine port', () => {
    const store = storage({ [DAEMON_URL_STORAGE_KEY]: 'ws://127.0.0.1:7788/stream' });
    expect(resolveDaemonEndpoint({}, store)).toEqual({ url: 'ws://127.0.0.1:7788/stream', kind: 'ws' });
  });

  it('prefers the env var over localStorage', () => {
    const store = storage({ [DAEMON_URL_STORAGE_KEY]: 'ws://127.0.0.1:1111' });
    expect(resolveDaemonEndpoint({ [DAEMON_URL_ENV]: 'ws://127.0.0.1:2222' }, store)?.url).toBe('ws://127.0.0.1:2222');
  });

  it('ignores a blank value in either source', () => {
    expect(resolveDaemonEndpoint({ [DAEMON_URL_ENV]: '   ' }, storage({ [DAEMON_URL_STORAGE_KEY]: '' }))).toBeNull();
  });

  it('classifies a bare socket path as a unix socket and a named pipe as a pipe', () => {
    expect(resolveDaemonEndpoint({ [DAEMON_URL_ENV]: '/run/haru/haru.sock' }, storage())?.kind).toBe('unix');
    expect(resolveDaemonEndpoint({ [DAEMON_URL_ENV]: String.raw`\\.\pipe\haru` }, storage())?.kind).toBe('pipe');
  });

  it('tolerates missing localStorage', () => {
    // A web build served in a context without storage access must still be
    // able to construct a transport rather than throwing at import time.
    expect(resolveDaemonEndpoint({}, undefined)).toBeNull();
  });

  it('defaults to the live env when nothing is passed', () => {
    vi.stubEnv(DAEMON_URL_ENV, 'tcp://127.0.0.1:9999');
    expect(resolveDaemonEndpoint()?.url).toBe('tcp://127.0.0.1:9999');
  });
});

function storage(entries: Record<string, string> = {}) {
  const map = new Map(Object.entries(entries));
  return { getItem: (k: string) => map.get(k) ?? null };
}
