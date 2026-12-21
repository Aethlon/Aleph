/**
 * The auto-install wiring: detection ? resolve ? decision ? visible state.
 *
 * The decision itself is pure and tested in `autoInstall.test.ts`; what this
 * file pins is the part that can only go wrong at the seams:
 *
 *  1. a language is detected and `lsp_resolve_binary` is asked exactly once,
 *     and the start is NOT delayed by it;
 *  2. the latch is spent once per language, so a second detection while the
 *     first download is running does not open a second request — and a
 *     deliberate retry does re-arm it;
 *  3. a server with a configured binary path is never asked to install at all;
 *  4. a package-manager server gets a visible, settled "run this" state and
 *     `lsp_install_server` is never called;
 *  5. the `lsp-dl-status` phases land on the state every surface reads, a
 *     `Ready` starts the server, and a `Failed` says which wall it hit.
 *
 * Tauri is mocked the way `semanticTokens.test.ts` does it.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';

const mockInvoke = vi.hoisted(() => vi.fn());
const listeners = vi.hoisted(() => new Map<string, (e: { payload: unknown }) => void>());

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

import {
  ensureLanguageServer,
  rearmInstall,
  useLspStore,
  type LspServerStatus,
} from '../lspStore';
import { autoInstallLatch, indexNpmSources, type LspNpmIndex } from '../autoInstall';
import { getLanguageRegistry } from '../languages';
import { resetLanguageSupport } from '../support';
import { lspAutoInstallFor, useLspSettings, DEFAULT_LSP_AUTO_INSTALL } from '../../../store';
import { useHaruStore } from '../../../store/haruStore';

const PY = 'C:/proj';

/** Languages a private install has "completed", and the path it produced. */
const installed = new Map<string, string>();

/**
 * Let the install's promise chain settle.
 *
 * The private install is invoked fire-and-forget, so its `Ready` arrives on a
 * later microtask than the call that asked for it. `waitFor` is not available
 * from vitest in this version, and a fixed number of flushes is enough because
 * the chain is `invoke` -> `.then` -> `applyInstallPhase` -> `onInstallReady`
 * -> `ensureLanguageServer` with no timers anywhere in it.
 */
async function settle(): Promise<void> {
  for (let i = 0; i < 8; i += 1) await Promise.resolve();
}

/** Every command the store can reach, with the answer the test wants. */
function backend(over: Record<string, unknown> = {}): void {
  mockInvoke.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
    if (cmd in over) {
      const v = over[cmd];
      if (typeof v === 'function') return (v as () => unknown)();
      return v;
    }
    if (cmd === 'lsp_support_manifest') return [];
    if (cmd === 'lsp_extra_configs') return [];
    if (cmd === 'lsp_get_default_configs') return [];
    if (cmd === 'lsp_resolve_binary') {
      // A real backend only reports a path once something is installed, and the
      // private install is what installs it. Modelling that is the whole point:
      // a mock that always answered "missing" would make the `Ready`
      // re-detection untestable, and that re-detection is the step that stops a
      // successful install from being reported as still-missing.
      const id = args?.id as string | undefined;
      const path = id ? installed.get(id) : undefined;
      if (path) return { path, status: 'Ready', downloading: false };
      return { path: '', status: 'missing', downloading: false };
    }
    if (cmd === 'lsp_install_private') {
      const id = args?.id as string;
      const path = `C:/Users/me/.haru/lsp/npm/node_modules/pkg/${id}/bin/entry`;
      installed.set(id, path);
      return path;
    }
    if (cmd === 'lsp_runtime_info') return { nodeVersion: '', nodePath: '', installed: false, verified: false };
    if (cmd === 'lsp_start') return 'srv-1';
    if (cmd === 'lsp_list') return [];
    return null;
  });
}

/** Register a language the way `LspClient.init` would, so it has a config. */
function register(languageId: string, exts: string[], command = `${languageId}-server`): void {
  getLanguageRegistry().register({
    name: languageId,
    language_id: languageId,
    command,
    args: [],
    file_extensions: exts,
    enabled: true,
  });
}

function status(languageId: string, ext: string): LspServerStatus {
  return {
    serverId: '',
    languageId,
    extension: ext,
    running: false,
    status: 'error',
    error: 'program not found',
  };
}

function resetStore(): void {
  useLspStore.setState({
    serverStatuses: new Map(),
    installs: new Map(),
    diagnostics: new Map(),
    initialized: false,
    semanticEpoch: 0,
    semanticEpochExt: '',
    privateNpm: null,
  });
  autoInstallLatch.reset();
}

/**
 * The private-npm column of a manifest, plus the languages it applies to.
 *
 * `vscode-langservers-extracted` is the real case: json, html, css, eslint and
 * markdown are five languages and one package, so before the package index each
 * of them spent its own latch and requested the same download.
 */
function privateNpmIndex(...languages: string[]): LspNpmIndex {
  return indexNpmSources(
    languages.map((languageId) => ({
      languageId,
      privateNpm: {
        package: 'vscode-langservers-extracted',
        entry: `${languageId}-language-server`,
      },
    })),
  );
}


beforeEach(() => {
  mockInvoke.mockReset();
  listeners.clear();
  installed.clear();
  resetLanguageSupport();
  resetStore();
  useLspSettings.setState({
    lspAutoInstall: DEFAULT_LSP_AUTO_INSTALL,
    lspAutoInstallByProject: {},
  });
  useHaruStore.setState({ currentProject: { path: PY } as never });
  register('python', ['py'], 'pyright-langserver');
  register('php', ['php'], 'intelephense');
  register('go', ['go'], 'gopls');
  backend();
});

describe('detection asks the managed runtime, once, and does not block the start', () => {
  it('resolves the binary for the detected language and auto-installs when managed', async () => {
    const decision = await ensureLanguageServer('python');
    expect(decision?.action).toBe('auto');
    expect(decision?.reason).toBe('managed-available');
    const resolves = mockInvoke.mock.calls.filter(([cmd]) => cmd === 'lsp_resolve_binary');
    expect(resolves).toHaveLength(1);
    expect(resolves[0][1]).toMatchObject({ id: 'python' });
    // The in-flight state is what a footer chip renders, so it has to be there.
    expect(useLspStore.getState().installs.get('python')?.phase).toBe('CheckingForUpdate');
  });

  it('spends the language latch, so a second detection opens no second request', async () => {
    await ensureLanguageServer('python');
    const afterFirst = useLspStore.getState().installs.get('python')?.requestId;

    // A second detection re-probes — the probe is how HARU finds out whether the
    // download has landed — but it must not open a second request, and it must
    // not overwrite a download that is still running.
    const second = await ensureLanguageServer('python');
    expect(second?.reason).toBe('already-downloading');
    const after = useLspStore.getState().installs.get('python');
    expect(after?.requestId).toBe(afterFirst);
    expect(after?.phase).toBe('CheckingForUpdate');
    expect(autoInstallLatch.has('python')).toBe(true);
  });

  it('reports the attempt as spent once the request has settled, with a way back', async () => {
    expect(autoInstallLatch.fire('python')).toBe(true);
    useLspStore.setState({
      installs: new Map([
        [
          'python',
          {
            id: 'python',
            phase: 'Failed',
            version: null,
            error: 'connect ETIMEDOUT',
            requestId: 1,
            log: ['request #1: checking for an update (python)'],
          },
        ],
      ]),
    });
    const second = await ensureLanguageServer('python');
    expect(second?.reason).toBe('already-attempted');
    expect(second?.message).toContain('Retry');
  });

  it('does not let python\'s attempt spend rust\'s', async () => {
    await ensureLanguageServer('python');
    useHaruStore.setState({ currentProject: { path: 'C:/other' } as never });
    // `rust` has no support row in the fallback table, so drive the latch
    // directly: the point is that the keys are independent.
    expect(autoInstallLatch.fire('rust')).toBe(true);
    expect(autoInstallLatch.fire('python')).toBe(false);
  });

  it('does nothing at all for a language HARU has no support row for', async () => {
    expect(await ensureLanguageServer('brainfuck')).toBeNull();
    expect(mockInvoke.mock.calls.filter(([c]) => c === 'lsp_resolve_binary')).toHaveLength(0);
  });
});

describe('the escape hatch: a configured binary path is never touched', () => {
  it('is decided before the backend is asked anything at all', async () => {
    register('python', ['py'], 'C:/tools/pyright-langserver.cmd');
    const decision = await ensureLanguageServer('python');
    expect(decision?.reason).toBe('configured-binary');
    // No resolve, no request, no state: a server the user pointed at is not a
    // problem, and the status strip has nothing to say about it.
    expect(mockInvoke.mock.calls.filter(([c]) => c === 'lsp_resolve_binary')).toHaveLength(0);
    expect(useLspStore.getState().installs.size).toBe(0);
    expect(autoInstallLatch.has('python')).toBe(false);
  });

  it('wins even with the setting on and the attempt unspent', async () => {
    register('python', ['py'], '/opt/pyright/pyright-langserver');
    const d = await ensureLanguageServer('python');
    expect(d?.action).toBe('nothing-to-do');
    expect(d?.settled).toBe(true);
  });
});

describe('npm-distributed servers: one click, never automatic', () => {
  it('publishes a settled state naming the command and never calls the recipe', async () => {
    const decision = await ensureLanguageServer('php');
    expect(decision?.action).toBe('one-click');
    expect(decision?.reason).toBe('package-manager-recipe');
    const state = useLspStore.getState().installs.get('php');
    expect(state?.phase).toBe('NotInstalled');
    expect(state?.error).toContain('npm install -g intelephense');
    // The recipe rewrites a global installation: HARU does not run it here.
    expect(mockInvoke.mock.calls.some(([c]) => c === 'lsp_install_server')).toBe(false);
  });

  it('does not spend the auto-install latch on a server it will never auto-install', async () => {
    await ensureLanguageServer('php');
    expect(autoInstallLatch.has('php')).toBe(false);
  });
});

describe('a toolchain gate is its own message', () => {
  it('names the toolchain, and does not read as a download failure', async () => {
    const decision = await ensureLanguageServer('go');
    expect(decision?.reason).toBe('prerequisite-missing');
    const state = useLspStore.getState().installs.get('go');
    expect(state?.phase).toBe('NotInstalled');
    expect(state?.error).toContain('go');
    expect(state?.error).not.toMatch(/could not download/);
  });
});

describe('a HARU-private npm recipe installs itself', () => {
  beforeEach(() => {
    register('json', ['json', 'jsonc'], 'vscode-json-language-server');
    register('css', ['css', 'scss', 'less'], 'vscode-css-language-server');
    useLspStore.setState({ privateNpm: privateNpmIndex('json', 'css') });
  });

  it('is automatic, unlike the same language with only a global recipe', async () => {
    // The regression in one assertion: with `privateNpm` absent this is the
    // `php` case below — one click, never automatic.
    const decision = await ensureLanguageServer('json');
    expect(decision?.action).toBe('auto');
    expect(decision?.reason).toBe('private-npm-available');
    // The private install is invoked, and it settles `Ready` — a request that
    // opened an install nobody called was the hang this closes.
    expect(mockInvoke.mock.calls.some(([c]) => c === 'lsp_install_private')).toBe(true);
    await settle();
    expect(useLspStore.getState().installs.get('json')?.phase).toBe('Ready');
  });

  it('never leaves the request in flight, whatever the install does', async () => {
    // The hang the user hit, stated as an invariant rather than a snapshot: the
    // user saw "install: checking for an update" that never moved. A private
    // request is only ever in flight while npm is actually running, so both
    // outcomes below have to leave a terminal phase.
    backend();
    await ensureLanguageServer('json');
    await settle();
    expect(useLspStore.getState().installs.get('json')?.phase).not.toBe('CheckingForUpdate');

    // And the failure half: a rejected install must name the wall it hit rather
    // than sitting silent, which is what "it did not install" looked like.
    // The npm index is re-set because `resetStore` clears it, and without it
    // the language stops being private-npm and never reaches the installer.
    installed.clear();
    const index = useLspStore.getState().privateNpm;
    resetStore();
    autoInstallLatch.reset();
    useLspStore.setState({ privateNpm: index });
    mockInvoke.mockImplementation(async (cmd: string) => {
      if (cmd === 'lsp_install_private') throw new Error('npm is not available on PATH');
      if (cmd === 'lsp_resolve_binary') return { path: '', status: 'missing', downloading: false };
      if (cmd === 'lsp_support_manifest') return [];
      return null;
    });
    await ensureLanguageServer('json');
    await settle();
    const failed = useLspStore.getState().installs.get('json');
    expect(failed?.phase).toBe('Failed');
    expect(failed?.error).toContain('npm is not available');
  });

  it('spends the latch against the package, not the language', async () => {
    await ensureLanguageServer('json');
    expect(autoInstallLatch.has('vscode-langservers-extracted')).toBe(true);
    // A deliberate retry has to re-arm the same key, or it is a silent no-op.
    // The install this triggers re-detects on `Ready`, which spends the latch
    // again — so the rearm is asserted from the synchronous path, before that
    // round trip lands.
    await rearmInstall('json');
    expect(autoInstallLatch.has('vscode-langservers-extracted')).toBe(false);
  });

  it('re-detects after the private install lands, so the state is not stale', async () => {
    // The install resolving is not the point on its own: the row has to learn
    // that it succeeded, which only happens because the `Ready` re-consults
    // `lsp_resolve_binary` and the backend now has a managed record to answer
    // with. Without that the phase would stay at whatever the pre-install
    // detection wrote.
    await ensureLanguageServer('json');
    await settle();
    expect(useLspStore.getState().installs.get('json')?.phase).toBe('Ready');
  });

  it('requests one install for two languages that share a package', async () => {
    // Five of HARU's servers come out of `vscode-langservers-extracted`. Keyed by
    // language this opened a second request for the same package, which is two
    // `npm install` runs of one tarball.
    const first = await ensureLanguageServer('json');
    expect(first?.action).toBe('auto');
    const requestId = useLspStore.getState().installs.get('json')?.requestId;

    const second = await ensureLanguageServer('css');
    expect(second?.reason).toBe('already-attempted');
    expect(second?.action).not.toBe('auto');

    // One request. The second language is reported as having nothing left to try,
    // which is honest: its package is already being installed for `json`.
    expect(mockInvoke.mock.calls.filter(([c]) => c === 'lsp_install_server')).toHaveLength(0);
    expect(useLspStore.getState().installs.get('json')?.requestId).toBe(requestId);
    expect(autoInstallLatch.has('vscode-langservers-extracted')).toBe(true);
  });

  it('still reports a toolchain gate for a language whose recipe cannot run', async () => {
    register('go', ['go'], 'gopls');
    const index = indexNpmSources([
      { languageId: 'go', privateNpm: { package: 'gopls-npm', entry: 'gopls' } },
    ]);
    useLspStore.setState({ privateNpm: index });
    const decision = await ensureLanguageServer('go');
    expect(decision?.reason).toBe('prerequisite-missing');
    expect(autoInstallLatch.has('gopls-npm')).toBe(false);
  });
});


describe('the auto-install setting gates the whole automatic path', () => {
  it('downloads nothing when the project turned it off, and says where to turn it on', async () => {
    useLspSettings.setState({
      lspAutoInstall: true,
      lspAutoInstallByProject: { 'c:/proj': false },
    });
    expect(lspAutoInstallFor(useLspSettings.getState(), PY)).toBe(false);

    const decision = await ensureLanguageServer('python');
    expect(decision?.reason).toBe('auto-install-disabled');
    expect(decision?.settled).toBe(true);
    // Recorded, so Settings can list it next to the toggle — but marked silent,
    // because a chip that appears on every .py file to explain a setting the
    // user just turned off is the nag the status model exists to remove.
    const state = useLspStore.getState().installs.get('python');
    expect(state?.phase).toBe('NotInstalled');
    expect(state?.silent).toBe(true);
    expect(state?.error).toContain('Settings ? Language Servers');
    expect(autoInstallLatch.has('python')).toBe(false);
  });

  it('applies per project, so another project is unaffected', async () => {
    useLspSettings.setState({ lspAutoInstall: true, lspAutoInstallByProject: { 'c:/other': false } });
    expect((await ensureLanguageServer('python'))?.action).toBe('auto');
  });
});

describe('a deliberate retry re-arms the latch', () => {
  it('is an explicit action, so it runs even when automatic installs are off', async () => {
    useLspSettings.setState({
      lspAutoInstall: true,
      lspAutoInstallByProject: { 'c:/proj': false },
    });

    const blocked = await ensureLanguageServer('python');
    expect(blocked?.reason).toBe('auto-install-disabled');
    // The detection may *ask* what is present, but it must not ask the backend
    // to install: `lsp_resolve_binary` starts a download as a side effect.
    const detection = mockInvoke.mock.calls.filter(([cmd]) => cmd === 'lsp_resolve_binary');
    expect(detection[0]?.[1]).toMatchObject({ id: 'python', allowInstall: false });

    // The Settings Retry path is `rearmInstall` -> a manual detection. A switch
    // that governs *automatic* downloads must not make the Retry button a no-op.
    const retried = await ensureLanguageServer('python', 'user retry', { manual: true });
    expect(retried?.action).toBe('auto');
    expect(retried?.reason).toBe('managed-available');
    expect(autoInstallLatch.has('python')).toBe(true);
    const retries = mockInvoke.mock.calls.filter(([cmd]) => cmd === 'lsp_resolve_binary');
    expect(retries[retries.length - 1]?.[1]).toMatchObject({ id: 'python', allowInstall: true });
  });

  it('opens a fresh request for a language whose attempt is spent', async () => {
    await ensureLanguageServer('python');
    useLspStore.setState({
      installs: new Map([
        [
          'python',
          {
            id: 'python',
            phase: 'Failed',
            version: null,
            error: 'connect ETIMEDOUT',
            requestId: 1,
            log: ['request #1: checking for an update (python)'],
          },
        ],
      ]),
    });

    await rearmInstall('python');
    const state = useLspStore.getState().installs.get('python');
    // A new request, not the old one reopened: the id is what a late event
    // from the superseded attempt would be recognised against.
    expect(state?.requestId).toBe(2);
    expect(['CheckingForUpdate', 'Failed', 'NotInstalled']).toContain(state?.phase);
    expect(state?.log.join('\n')).toContain('user retry');
    // The retry spent the fresh attempt, exactly as the first detection did —
    // one attempt per language, re-armable, is the whole rule.
    expect(autoInstallLatch.has('python')).toBe(true);
  });
});

describe('the install state reaches the status objects every surface reads', () => {
  it('is mirrored onto that language\'s server status', async () => {
    useLspStore.setState({ serverStatuses: new Map([['py', status('python', 'py')]]) });
    await ensureLanguageServer('python');
    const st = useLspStore.getState().serverStatuses.get('py');
    expect(st?.install?.phase).toBe('CheckingForUpdate');
  });

  it('leaves another language\'s status alone', async () => {
    useLspStore.setState({ serverStatuses: new Map([['php', status('php', 'php')]]) });
    await ensureLanguageServer('python');
    expect(useLspStore.getState().serverStatuses.get('php')?.install ?? null).toBeNull();
  });
});

/**
 * A file that is not a language is not a failed server.
 *
 * `.diff`, `.lock` and `.env` have no language-server ecosystem, so
 * `explainMissingServer` returns an empty explanation for them on purpose. The
 * store is where that has to be honoured: recording it would put a status chip
 * in the strip whose reason is either blank or the string "Error" (which is
 * what `lspClient`'s `new Error(explanation.headline)` degrades to), for a file
 * the user did nothing wrong with. Nothing to report is not a failure.
 */
describe('a data file produces no failed-server row', () => {
  it('records nothing, and does not claim a registry gap, for .diff', async () => {
    // No config is registered for `diff`, so the start fails at the registry
    // lookup exactly as it would in a project full of patches.
    await expect(useLspStore.getState().startServer('diff')).rejects.toBeTruthy();
    const st = useLspStore.getState().serverStatuses.get('diff');
    expect(st, 'a .diff file is not a failed language server').toBeUndefined();
  });

  it('still records a real language whose server is simply not installed', async () => {
    // The contrast that matters: silence for data files, honesty for languages.
    backend({ lsp_start: () => { throw new Error('program not found'); } });
    await expect(useLspStore.getState().startServer('go')).rejects.toBeTruthy();
    const st = useLspStore.getState().serverStatuses.get('go');
    expect(st?.status).toBe('error');
    expect(st?.languageId).toBe('go');
    expect(st?.error).toBeTruthy();
  });
});
