/**
 * The one-click install wire, `lsp-install-progress`.
 *
 * This is the user's bug, in the order it happened:
 *
 *   The user clicked Install for the TypeScript language server. The install
 *   succeeded on disk. The UI kept saying "not installed", indefinitely.
 *
 * Two frontend facts produced that, and both are asserted here:
 *
 *  1. **Nothing listened.** The wire speaks `stage: 'start' | 'output' | 'done'
 *     | 'error'`; `reduceDownloadStatus` accepts only phases, so every event
 *     failed its membership test and was dropped. `stageToPhase` is the adapter
 *     that was missing.
 *  2. **Nothing re-detected.** `lsp_resolve_binary` is the only thing that
 *     learns the binary exists, and for a language outside the backend's
 *     managed catalogue it answers "nothing there" forever — so even a folded
 *     `done` would have been overwritten by the next detection. The re-detection
 *     on `Ready` is what closes that, and the `Ready` guard in
 *     `ensureLanguageServer` is what stops it being closed backwards.
 *
 * Driven through `LspStore.init()` so the subscription is the real one. A
 * hand-wired stub would pass whether or not the wiring exists, which is the
 * failure this file is for.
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

import { ensureLanguageServer, resetAutoInstallLatches, useLspStore } from '../lspStore';
import { autoInstallLatch } from '../autoInstall';
import { getLanguageRegistry } from '../languages';
import { resetLanguageSupport } from '../support';
import { useLspSettings, DEFAULT_LSP_AUTO_INSTALL, useStore } from '../../../store';
import { useHaruStore } from '../../../store/haruStore';

type Stage = 'start' | 'output' | 'done' | 'error';

function emit(id: string, stage: Stage, message = ''): void {
  listeners.get('lsp-install-progress')?.({ payload: { id, stage, message } });
}

/** A manifest row carrying the private-npm column, as serde emits it. */
function row(languageId: string, command: string, pkg: string | null) {
  return {
    languageId,
    label: languageId,
    fileExtensions: [languageId],
    command,
    args: ['--stdio'],
    installCommand: ['npm', 'install', '-g', pkg ?? command],
    installBinary: command,
    autoInstallable: true,
    prerequisites: [{ binary: 'node', detail: 'a Node.js program', blocking: false }],
    capabilities: {},
    notes: null,
    builtin: true,
    ...(pkg ? { privateNpm: { package: pkg, entry: command } } : {}),
  };
}

/**
 * `resolved` is a mutable cell because the point of the re-detection is what
 * happens to the state when the answer changes — and, in the worst case, when it
 * does not.
 */
function backend(manifest: unknown[], resolved: { path: string } = { path: '' }): void {
  mockInvoke.mockImplementation(async (cmd: string) => {
    if (cmd === 'lsp_support_manifest') return manifest;
    if (cmd === 'lsp_resolve_binary') return { path: resolved.path, status: resolved.path ? 'ready' : 'missing', downloading: false };
    if (cmd === 'lsp_extra_configs') return [];
    if (cmd === 'lsp_get_default_configs') return [];
    if (cmd === 'lsp_runtime_info') return { nodeVersion: '', nodePath: '', installed: false, verified: false };
    if (cmd === 'lsp_managed_catalog') return [];
    if (cmd === 'lsp_list') return [];
    if (cmd === 'lsp_start') return `srv-${cmd}`;
    return null;
  });
}

function register(languageId: string, exts: string[], command: string): void {
  getLanguageRegistry().register({
    name: languageId,
    language_id: languageId,
    command,
    args: ['--stdio'],
    file_extensions: exts,
    enabled: true,
  });
}

const TYPESCRIPT_MANIFEST = [row('typescript', 'typescript-language-server', 'typescript-language-server')];
/** json, html, css, eslint and markdown are five languages in one package. */
const SHARED_MANIFEST = [
  row('json', 'vscode-json-language-server', 'vscode-langservers-extracted'),
  row('css', 'vscode-css-language-server', 'vscode-langservers-extracted'),
];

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
    managedLanguageIds: null,
    privateNpm: null,
  });
  useLspSettings.setState({ lspAutoInstall: DEFAULT_LSP_AUTO_INSTALL, lspAutoInstallByProject: {} });
  useHaruStore.setState({ currentProject: { path: 'C:/proj' } as never });
  useStore.setState({
    notifications: [],
    addNotification: (message: string, type: 'info' | 'error' | 'success') => {
      notifications.push({ message, type });
    },
  } as never);
  getLanguageRegistry().unregister('typescript');
  getLanguageRegistry().unregister('json');
  getLanguageRegistry().unregister('css');
  register('typescript', ['ts', 'tsx'], 'typescript-language-server');
  register('json', ['json', 'jsonc'], 'vscode-json-language-server');
  register('css', ['css', 'scss', 'less'], 'vscode-css-language-server');
});

describe('the one-click wire is wired at all', () => {
  it('subscribes to lsp-install-progress during init', async () => {
    backend(TYPESCRIPT_MANIFEST);
    await useLspStore.getState().init();
    expect(listeners.has('lsp-install-progress')).toBe(true);
    expect(useLspStore.getState().privateNpm?.byLanguage.has('typescript')).toBe(true);
  });

  it('leaves every npm server one-click when the manifest declares no private recipe', async () => {
    backend([row('typescript', 'typescript-language-server', null)]);
    await useLspStore.getState().init();
    const decision = await ensureLanguageServer('typescript');
    expect(decision?.action).toBe('one-click');
    expect(decision?.reason).toBe('package-manager-recipe');
  });
});

/**
 * The regression. A language the user installed by hand, or that HARU installed
 * and then failed to hear about, must not still be claiming to be missing.
 */
describe('a successful install does not leave the row saying "not installed"', () => {
  it('reaches Ready, and is not NotInstalled, for a language HARU was told to install', async () => {
    // No detection first: this is the Settings tab's Install button on a language
    // HARU has never seen a file of, which is why the state did not even exist.
    backend(TYPESCRIPT_MANIFEST);
    await useLspStore.getState().init();

    emit('typescript', 'start', 'installing typescript-language-server@4.0.0');
    emit('typescript', 'output', 'added 3 packages');
    expect(useLspStore.getState().installs.get('typescript')?.phase).toBe('Installing');

    emit('typescript', 'done', 'done');
    const state = useLspStore.getState().installs.get('typescript');
    expect(state?.phase).toBe('Ready');
    expect(state?.phase).not.toBe('NotInstalled');
    expect(state?.error).toBeNull();
    // The installer log is kept, not just the phase.
    expect(state?.log.join('\n')).toContain('added 3 packages');
  });

  it('clears a stale NotInstalled written before the install started', async () => {
    // No private recipe yet, so the language is one-click and the detection
    // publishes exactly the sentence the user was staring at. This is the state
    // the bug left behind, and it is the state the install has to clear.
    backend([row('typescript', 'typescript-language-server', null)]);
    await useLspStore.getState().init();
    expect((await ensureLanguageServer('typescript'))?.action).toBe('one-click');
    const stale = useLspStore.getState().installs.get('typescript');
    expect(stale?.phase).toBe('NotInstalled');
    expect(stale?.error).toContain('npm install -g');

    emit('typescript', 'start');
    emit('typescript', 'done');
    expect(useLspStore.getState().installs.get('typescript')?.phase).toBe('Ready');
  });

  it('survives the detection that follows the install', async () => {
    // The deep form. `lsp_resolve_binary` answers "nothing there" for every
    // language outside the backend's managed catalogue, so the re-detection on
    // `Ready` re-decides with no resolved path — and used to write "not installed"
    // straight back over the successful install.
    backend(TYPESCRIPT_MANIFEST, { path: '' });
    await useLspStore.getState().init();
    await ensureLanguageServer('typescript');
    emit('typescript', 'done');

    await ensureLanguageServer('typescript');
    expect(useLspStore.getState().installs.get('typescript')?.phase).toBe('Ready');
  });

  it('asks the backend for the binary again once the install has landed', async () => {
    // The re-detection is the whole mechanism: without it nothing would ever
    // learn the path, and the `Ready` would be the last word on the matter.
    const resolved = { path: '' };
    backend(TYPESCRIPT_MANIFEST, resolved);
    await useLspStore.getState().init();
    await ensureLanguageServer('typescript');
    const before = mockInvoke.mock.calls.filter(([c]) => c === 'lsp_resolve_binary').length;

    resolved.path = 'C:/Users/u/.haru/lsp/typescript/bin/typescript-language-server';
    emit('typescript', 'done');
    await vi.waitFor(() => {
      expect(mockInvoke.mock.calls.filter(([c]) => c === 'lsp_resolve_binary').length).toBeGreaterThan(before);
    });

    // And the answer is what settles it: a language that resolves is not pending.
    await vi.waitFor(() => {
      const installs = useLspStore.getState().installs;
      expect([...installs.values()].some((s) => s.phase === 'NotInstalled')).toBe(false);
    });
  });

  it('starts the server that was waiting for the install', async () => {
    backend(TYPESCRIPT_MANIFEST);
    await useLspStore.getState().init();
    useLspStore.setState({
      serverStatuses: new Map([
        ['ts', { serverId: '', languageId: 'typescript', extension: 'ts', running: false, status: 'error', error: 'program not found' }],
        ['tsx', { serverId: '', languageId: 'typescript', extension: 'tsx', running: false, status: 'error', error: 'program not found' }],
      ]),
    });

    emit('typescript', 'done');
    await vi.waitFor(() => {
      expect(useLspStore.getState().serverStatuses.get('ts')?.running).toBe(true);
    });
    // Both extensions, one shared process — the same mirror as the managed path.
    expect(useLspStore.getState().serverStatuses.get('tsx')?.running).toBe(true);
  });
});

describe('a failed install says which wall it hit', () => {
  it('reports the reason once, with the command as the way out', async () => {
    backend(TYPESCRIPT_MANIFEST);
    await useLspStore.getState().init();

    emit('typescript', 'start');
    emit('typescript', 'error', 'connect ETIMEDOUT 104.16.0.1:443');
    expect(useLspStore.getState().installs.get('typescript')?.phase).toBe('Failed');
    expect(notifications).toHaveLength(1);
    expect(notifications[0].type).toBe('error');
    expect(notifications[0].message).toMatch(/network/i);

    emit('typescript', 'error', 'ENOTFOUND again');
    expect(notifications, 'a second failure of the same language is not new information').toHaveLength(1);
  });
});

describe('one package is one install', () => {
  it('two languages on one package produce one request, and one done settles both', async () => {
    backend(SHARED_MANIFEST);
    await useLspStore.getState().init();

    // Both detected: the first spends the shared latch and opens a request, the
    // second finds the package already being installed.
    await ensureLanguageServer('json');
    await ensureLanguageServer('css');
    expect(autoInstallLatch.has('vscode-langservers-extracted')).toBe(true);

    emit('json', 'start');
    // The `output` lines carry the whole installer log, so five languages' worth
    // of them arrive here for one package.
    emit('json', 'output', 'added 210 packages');
    emit('json', 'done');

    const installs = useLspStore.getState().installs;
    expect(installs.get('json')?.phase).toBe('Ready');
    expect(installs.get('css')?.phase).toBe('Ready');
    // Not "not installed" either: this is the sentence the user was stuck on.
    expect(installs.get('css')?.phase).not.toBe('NotInstalled');
  });

  it('never invents state for a language that has none', async () => {
    backend(SHARED_MANIFEST);
    await useLspStore.getState().init();
    await ensureLanguageServer('json');
    expect(useLspStore.getState().installs.has('css')).toBe(false);

    emit('json', 'done');
    // `html` is served by the same package and is nowhere in the store. An
    // install HARU was not asked about must not put a Settings row for it.
    expect(useLspStore.getState().installs.has('css')).toBe(false);
  });

  it('accepts a package as the event id, because a package-keyed backend sends one', async () => {
    backend(SHARED_MANIFEST);
    await useLspStore.getState().init();
    await ensureLanguageServer('json');
    await ensureLanguageServer('css');

    emit('vscode-langservers-extracted', 'done');
    const installs = useLspStore.getState().installs;
    expect(installs.get('json')?.phase).toBe('Ready');
    expect(installs.get('css')?.phase).toBe('Ready');
    // …and the package name never becomes an `installs` key: every surface lists
    // these rows per language, so this would render a Settings row for a package.
    expect(installs.has('vscode-langservers-extracted')).toBe(false);
  });
});

describe('the managed wire still refuses an event it never asked for', () => {
  it('drops lsp-dl-status for a language with no request', async () => {
    backend(TYPESCRIPT_MANIFEST);
    await useLspStore.getState().init();
    listeners.get('lsp-dl-status')?.({ payload: { id: 'typescript', phase: 'Downloading' } });
    expect(useLspStore.getState().installs.size).toBe(0);
  });

  it('drops a stage the contract does not define', async () => {
    backend(TYPESCRIPT_MANIFEST);
    await useLspStore.getState().init();
    listeners.get('lsp-install-progress')?.({ payload: { id: 'typescript', stage: 'reify', message: '' } });
    expect(useLspStore.getState().installs.size).toBe(0);
  });
});
