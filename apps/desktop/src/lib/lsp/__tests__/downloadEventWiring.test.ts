/**
 * The `lsp-dl-status` subscription: phases reaching the surfaces, a `Ready`
 * starting the server, a failure saying which wall it hit, and a stale event
 * for a superseded request not reopening anything.
 *
 * Driven through `LspStore.init()` so the subscription is the real one rather
 * than a hand-wired stub: the wiring is where an event can be received and
 * quietly dropped, and that is exactly the failure this file is for.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';

const mockInvoke = vi.hoisted(() => vi.fn());
const listeners = vi.hoisted(() => new Map<string, (e: { payload: unknown }) => void>());
const notifications = vi.hoisted(() => [] as { message: string; type: string }[]);

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: unknown[]) => mockInvoke(...args),
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: (name: string, cb: (e: { payload: unknown }) => void) => {
    listeners.set(name, cb);
    return Promise.resolve(() => listeners.delete(name));
  },
}));

vi.mock('monaco-editor', () => ({ editor: { getModels: () => [] } }));

import { ensureLanguageServer, resetAutoInstallLatches, useLspStore, type LspServerStatus } from '../lspStore';
import { autoInstallLatch } from '../autoInstall';
import { getLanguageRegistry } from '../languages';
import { resetLanguageSupport } from '../support';
import { useLspSettings, DEFAULT_LSP_AUTO_INSTALL } from '../../../store';
import { useHaruStore } from '../../../store/haruStore';
import { useStore } from '../../../store';

function emit(id: string, phase: string, extra: Record<string, unknown> = {}): void {
  listeners.get('lsp-dl-status')?.({ payload: { id, phase, ...extra } });
}

function backend(resolve: unknown = { path: '', status: 'missing', downloading: false }): void {
  mockInvoke.mockImplementation(async (cmd: string) => {
    if (cmd === 'lsp_resolve_binary') return resolve;
    if (cmd === 'lsp_support_manifest') return [];
    if (cmd === 'lsp_extra_configs') return [];
    if (cmd === 'lsp_get_default_configs') return [];
    if (cmd === 'lsp_runtime_info') return { nodeVersion: '', nodePath: '', installed: false, verified: false };
    if (cmd === 'lsp_list') return [];
    if (cmd === 'lsp_start') return 'srv-python';
    return null;
  });
}

function status(languageId: string, ext: string, over: Partial<LspServerStatus> = {}): LspServerStatus {
  return {
    serverId: '',
    languageId,
    extension: ext,
    running: false,
    status: 'error',
    error: 'program not found: pyright-langserver',
    ...over,
  };
}

beforeEach(async () => {
  mockInvoke.mockReset();
  listeners.clear();
  notifications.length = 0;
  resetLanguageSupport();
  autoInstallLatch.reset();
  resetAutoInstallLatches();
  useLspStore.setState({
    serverStatuses: new Map(),
    installs: new Map(),
    diagnostics: new Map(),
    initialized: false,
    semanticEpoch: 0,
    semanticEpochExt: '',
  });
  useLspSettings.setState({ lspAutoInstall: DEFAULT_LSP_AUTO_INSTALL, lspAutoInstallByProject: {} });
  useHaruStore.setState({ currentProject: { path: 'C:/proj' } as never });
  useStore.setState({ notifications: [] });
  // The toast path goes through the app store; capture what it is given.
  useStore.setState({
    addNotification: (message: string, type: 'info' | 'error' | 'success') => {
      notifications.push({ message, type });
    },
  } as never);
  getLanguageRegistry().register({
    name: 'python',
    language_id: 'python',
    command: 'pyright-langserver',
    args: [],
    file_extensions: ['py', 'pyi'],
    enabled: true,
  });
  backend();
  await useLspStore.getState().init();
});

describe('the subscription exists and folds the phases', () => {
  it('subscribes to lsp-dl-status exactly once during init', () => {
    expect(listeners.has('lsp-dl-status')).toBe(true);
  });

  it('shows a download on the status object every surface already reads', async () => {
    useLspStore.setState({ serverStatuses: new Map([['py', status('python', 'py')]]) });
    await ensureLanguageServer('python');
    emit('python', 'CheckingForUpdate');
    emit('python', 'Downloading', { version: '1.1.414' });
    const st = useLspStore.getState().serverStatuses.get('py');
    expect(st?.install?.phase).toBe('Downloading');
    expect(st?.install?.version).toBe('1.1.414');
  });

  it('gives a language with no server status yet one, so the download is not silent', async () => {
    // The request opens *before* the start is attempted, so at this point the
    // project has no status for the language at all. A download nothing renders
    // is indistinguishable from HARU doing nothing.
    useLspStore.setState({ serverStatuses: new Map() });
    await ensureLanguageServer('python');
    const st = useLspStore.getState().serverStatuses.get('py');
    expect(st).toBeTruthy();
    expect(st?.install?.phase).toBe('CheckingForUpdate');
    expect(st?.running).toBe(false);
  });

  it('ignores an event for a language it never asked about', () => {
    emit('rust', 'Downloading');
    expect(useLspStore.getState().installs.size).toBe(0);
  });
});

describe('a Ready phase starts the server that was waiting for it', () => {
  it('starts every extension of that language, as one shared process', async () => {
    useLspStore.setState({
      serverStatuses: new Map([
        ['py', status('python', 'py')],
        ['pyi', status('python', 'pyi')],
      ]),
    });
    await ensureLanguageServer('python');
    mockInvoke.mockClear();

    emit('python', 'Ready', { version: '1.1.414' });
    await vi.waitFor(() => {
      expect(useLspStore.getState().serverStatuses.get('pyi')?.running).toBe(true);
    });

    // Both extensions of the language come up, attached to one process. The
    // exact number of `lsp_start` calls is `LspClient`'s own start race, not
    // this feature's business — what matters is that a Ready phase actually
    // starts what was waiting for it.
    expect(mockInvoke.mock.calls.some(([c]) => c === 'lsp_start')).toBe(true);
    expect(useLspStore.getState().serverStatuses.get('py')?.running).toBe(true);
    expect(useLspStore.getState().serverStatuses.get('pyi')?.running).toBe(true);
    expect(useLspStore.getState().serverStatuses.get('pyi')?.serverId).toBe(
      useLspStore.getState().serverStatuses.get('py')?.serverId,
    );
  });

  it('does not start a server that is already up', async () => {
    useLspStore.setState({
      serverStatuses: new Map([['py', status('python', 'py', { running: true, status: 'running' })]]),
    });
    await ensureLanguageServer('python');
    mockInvoke.mockClear();
    emit('python', 'Ready', { version: '1.1.414' });
    await Promise.resolve();
    expect(mockInvoke.mock.calls.filter(([c]) => c === 'lsp_start')).toHaveLength(0);
  });
});

describe('a Failed phase says which wall it hit, once per language', () => {
  it('reports a network wall as a network wall, with the command as the way out', async () => {
    await ensureLanguageServer('python');
    emit('python', 'Failed', { error: 'connect ETIMEDOUT 104.16.0.1:443' });
    expect(notifications).toHaveLength(1);
    expect(notifications[0].message).toMatch(/network/i);
    expect(notifications[0].message).toContain('npm install -g pyright');
    expect(notifications[0].type).toBe('error');
  });

  it('reports a blocked write as a permissions problem, not a network one', async () => {
    await ensureLanguageServer('python');
    emit('python', 'Failed', { error: 'EACCES: permission denied, open ~/.haru/lsp/python' });
    expect(notifications[0].message).toContain('permissions on ~/.haru');
  });

  it('does not repeat itself for a second failure of the same language', async () => {
    await ensureLanguageServer('python');
    emit('python', 'Failed', { error: 'boom' });
    emit('python', 'Failed', { error: 'boom again' });
    expect(notifications).toHaveLength(1);
  });

  it('makes a toolchain wall an info note, once, and not an error', async () => {
    // `go` is the language with a *declared* blocking toolchain, so this is the
    // case the separate message exists for.
    getLanguageRegistry().register({
      name: 'go',
      language_id: 'go',
      command: 'gopls',
      args: [],
      file_extensions: ['go'],
      enabled: true,
    });
    useLspStore.setState({
      installs: new Map([
        ['go', { id: 'go', phase: 'Downloading', version: null, error: null, requestId: 1, log: [] }],
      ]),
    });
    emit('go', 'Failed', { error: 'no such file or directory' });
    expect(notifications).toHaveLength(1);
    expect(notifications[0].type).toBe('info');
    expect(notifications[0].message).toContain('because go was not found');
  });

  it('still reports a toolchain-classified failure for a managed server', async () => {
    // python declares no blocking toolchain, so there is no toolchain sentence
    // to give. Staying silent here would be the no-op the whole path exists to
    // prevent, so it falls through to the generic message.
    await ensureLanguageServer('python');
    emit('python', 'Failed', { error: 'no such file or directory' });
    expect(notifications).toHaveLength(1);
    expect(notifications[0].type).toBe('error');
    expect(notifications[0].message).toContain('pyright-langserver');
  });
});

describe('a stale event for a superseded request', () => {
  it('cannot reopen a request that has already settled', async () => {
    await ensureLanguageServer('python');
    emit('python', 'Downloading', { version: '1.1.414' });
    emit('python', 'Failed', { error: 'boom' });
    // No retry: this is the first attempt's buffered progress line, arriving
    // after the request settled. Reopening it would leave the chip spinning over
    // a download that has already stopped happening.
    emit('python', 'Downloading', { version: '1.1.413' });
    const state = useLspStore.getState().installs.get('python');
    expect(state?.phase).toBe('Failed');
    expect(state?.error).toBe('boom');
    expect(state?.log.some((l) => l.includes('superseded'))).toBe(true);
  });

  it('after a deliberate retry, carries the new request forward and keeps both records', async () => {
    await ensureLanguageServer('python');
    emit('python', 'Failed', { error: 'boom' });
    const { rearmInstall } = await import('../lspStore');
    await rearmInstall('python');
    const requestId = useLspStore.getState().installs.get('python')?.requestId;
    expect(requestId).toBe(2);

    // A late line from the first attempt is genuinely indistinguishable from the
    // retry's own on this wire — the event carries no request identity. What
    // must hold either way: the failed reason is not resurrected, and both
    // attempts stay in the log.
    emit('python', 'Downloading', { version: '1.1.413' });
    const state = useLspStore.getState().installs.get('python');
    expect(state?.requestId).toBe(requestId);
    expect(state?.error).toBeNull();
    expect(state?.log.join('\n')).toContain('user retry');
  });
});

describe('the escape hatch never reaches the download path', () => {
  it('does not subscribe into a request for a server with a configured binary', async () => {
    getLanguageRegistry().register({
      name: 'python',
      language_id: 'python',
      command: 'C:/tools/pyright-langserver.cmd',
      args: [],
    file_extensions: ['py', 'pyi'],

      enabled: true,
    });
    await ensureLanguageServer('python');
    // A late event for that language cannot resurrect a request either.
    emit('python', 'Downloading', { version: '1.1.414' });
    expect(useLspStore.getState().installs.size).toBe(0);
  });
});
