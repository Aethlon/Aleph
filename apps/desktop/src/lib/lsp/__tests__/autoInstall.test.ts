/**
 * The auto-install decision, as a pure function.
 *
 * The rules being pinned here are the ones whose violation is silent. Nothing
 * crashes when HARU installs a package the user did not ask for, when it runs
 * an `npm -g` recipe on its own, when a toolchain gate is reported as "not
 * installed", or when a configured binary gets overwritten — each of those just
 * quietly does the wrong thing to somebody's machine. So each rule gets a test
 * that would fail if the rule were deleted:
 *
 *  1. a configured binary path wins over every other consideration;
 *  2. a managed server downloads itself, but only while the setting is on and
 *     only once per language;
 *  3. a global package-manager recipe is ONE CLICK, never automatic — including
 *     when the setting is on and the user clearly wants servers to just appear.
 *     A *private* npm recipe is a different kind and does auto: same installer,
 *     different prefix, and the prefix was the entire objection;
 *  4. a toolchain gate is its own answer, and never a "download failed";
 *  5. a spent latch is a *visible* state that says how to get back, which is
 *     the exact thing the reference implementation's process-wide `AtomicBool`
 *     cannot express;
 *  6. the one-click wire's `stage` strings mean what they say, so an install
 *     that finished can leave the "not installed" state it started in.
 */
import { describe, it, expect } from 'vitest';
import {
  autoInstallLatch,
  classifyServerKind,
  classifyInstallFailure,
  createAutoInstallLatch,
  decideTrigger,
  describeInstallFailure,
  indexNpmSources,
  installLatchKey,
  isExplicitBinaryPath,
  languagesForInstallEvent,
  MANAGED_LANGUAGE_IDS,
  npmSourceFor,
  stageToPhase,
  toolchainGateNotification,
  wirePhaseToPhase,
  type LspInstallState,
  type LspNpmIndex,
  type TriggerFacts,
} from '../autoInstall';

const NODE = { binary: 'node', detail: 'install Node.js first', blocking: false };
const GO = {
  binary: 'go',
  detail: 'the Go toolchain must be installed first - gopls is built from Go source (https://go.dev/dl/)',
  blocking: true,
};

function facts(over: Partial<TriggerFacts> = {}): TriggerFacts {
  return {
    languageId: 'python',
    serverName: 'pyright-langserver',
    serverKind: 'managed',
    autoInstallable: true,
    installCommand: ['npm', 'install', '-g', 'pyright'],
    installLine: 'npm install -g pyright',
    notes: null,
    prerequisites: [NODE],
    explicitBinaryPath: null,
    resolvedPath: null,
    downloading: false,
    autoInstallEnabled: true,
    alreadyAttempted: false,
    ...over,
  };
}

describe('isExplicitBinaryPath - the escape hatch detector', () => {
  it('accepts a bare binary name', () => {
    expect(isExplicitBinaryPath('pyright-langserver')).toBe(false);
    expect(isExplicitBinaryPath('clangd')).toBe(false);
    expect(isExplicitBinaryPath('  gopls ')).toBe(false);
  });

  it('accepts anything that names a file, on either separator', () => {
    expect(isExplicitBinaryPath('/opt/homebrew/bin/clangd')).toBe(true);
    expect(isExplicitBinaryPath('C:\\tools\\pyright-langserver.cmd')).toBe(true);
    expect(isExplicitBinaryPath('C:/tools/pyright.cmd')).toBe(true);
  });
});

describe('classifyServerKind', () => {
    it('puts a configured path first, ahead of the managed catalogue', () => {
        // A managed server with a pinned binary is the sharpest case: a naive
        // order would hand it to the downloader and overwrite the exact binary
        // the user named. The catalogue is injected so this asserts the
        // precedence rule, not whatever the current table happens to contain.
        expect(
            classifyServerKind({
                languageId: 'python',
                command: '/opt/pyright/bin/pyright-langserver',
                autoInstallable: true,
                installCommand: ['npm', 'install', '-g', 'pyright'],
                prerequisites: [],
                managedLanguageIds: new Set(['python']),
            }),
        ).toBe('configured-binary');
    });

    it('calls a managed server managed even when a toolchain is missing', () => {
        // A managed artifact brings its own runtime, so a missing toolchain
        // must not gate it. pyright is the case that matters: a user with no
        // npm still gets working completion, because HARU ships its own Node.
        expect(
            classifyServerKind({
                languageId: 'python',
                command: 'pyright-langserver',
                autoInstallable: true,
                installCommand: ['npm', 'install', '-g', 'pyright'],
                prerequisites: [{ binary: 'node', detail: '', blocking: true }],
                managedLanguageIds: new Set(['python']),
            }),
        ).toBe('managed');
    });

    it('honours the injected catalogue rather than the fallback', () => {
        // The whole point of injecting it: a language the backend does not
        // manage must not be claimed, however the module fallback is written.
        expect(
            classifyServerKind({
                languageId: 'rust',
                command: 'rust-analyzer',
                autoInstallable: true,
                installCommand: ['rustup', 'component', 'add', 'rust-analyzer'],
                prerequisites: [],
                managedLanguageIds: new Set(['python']),
            }),
        ).not.toBe('managed');
    });

  it('gates a package-manager recipe on its toolchain', () => {
    expect(
      classifyServerKind({
        languageId: 'go',
        command: 'gopls',
        autoInstallable: true,
        installCommand: ['go', 'install', 'golang.org/x/tools/gopls@latest'],
        prerequisites: [GO],
      }),
    ).toBe('toolchain');
  });

  it('calls an npm server a package-manager server', () => {
    expect(
      classifyServerKind({
        languageId: 'php',
        command: 'intelephense',
        autoInstallable: true,
        installCommand: ['npm', 'install', '-g', 'intelephense'],
        prerequisites: [NODE],
      }),
    ).toBe('package-manager');
  });

  it('calls an npm server with a private recipe private-npm, not package-manager', () => {
    expect(
      classifyServerKind({
        languageId: 'php',
        command: 'intelephense',
        autoInstallable: true,
        installCommand: ['npm', 'install', '-g', 'intelephense'],
        prerequisites: [NODE],
        privateNpm: { package: 'intelephense', entry: 'intelephense' },
      }),
    ).toBe('private-npm');
  });

  it('never calls a private npm server managed — it is not an artifact', () => {
    // The distinction that matters: `managed` means HARU downloads a release and
    // can checksum it. A private npm recipe is a package name and a directory.
    // Filing it as `managed` would claim a provenance check that cannot happen.
    expect(
      classifyServerKind({
        languageId: 'php',
        command: 'intelephense',
        autoInstallable: true,
        installCommand: ['npm', 'install', '-g', 'intelephense'],
        prerequisites: [NODE],
        managedLanguageIds: new Set<string>(),
        privateNpm: { package: 'intelephense', entry: 'intelephense' },
      }),
    ).not.toBe('managed');
  });

  it('prefers the managed catalogue over a private recipe', () => {
    expect(
      classifyServerKind({
        languageId: 'php',
        command: 'intelephense',
        autoInstallable: true,
        installCommand: ['npm', 'install', '-g', 'intelephense'],
        prerequisites: [NODE],
        managedLanguageIds: new Set(['php']),
        privateNpm: { package: 'intelephense', entry: 'intelephense' },
      }),
    ).toBe('managed');
  });

  it('reports a toolchain gate ahead of a private recipe, because the recipe cannot run', () => {
    expect(
      classifyServerKind({
        languageId: 'go',
        command: 'gopls',
        autoInstallable: true,
        installCommand: ['go', 'install', 'golang.org/x/tools/gopls@latest'],
        prerequisites: [GO],
        privateNpm: { package: 'gopls-npm', entry: 'gopls' },
      }),
    ).toBe('toolchain');
  });

  it('calls a server with no recipe manual', () => {
    expect(
      classifyServerKind({
        languageId: 'java',
        command: 'jdtls',
        autoInstallable: false,
        installCommand: [],
        prerequisites: [{ binary: 'java', detail: '', blocking: true }],
      }),
    ).toBe('manual');
  });
});

describe('decideTrigger - a configured binary path wins over everything', () => {
  it('never installs, even with the setting on and nothing spent', () => {
    const d = decideTrigger(
      facts({
        serverKind: 'configured-binary',
        explicitBinaryPath: '/opt/rust/bin/rust-analyzer',
        languageId: 'rust',
        serverName: 'rust-analyzer',
      }),
    );
    expect(d.action).toBe('nothing-to-do');
    expect(d.reason).toBe('configured-binary');
    expect(d.settled).toBe(true);
    expect(d.message).toContain('/opt/rust/bin/rust-analyzer');
    expect(d.message).toContain('never installs');
  });

  it('is not reachable by turning the setting on', () => {
    const off = decideTrigger(facts({ serverKind: 'configured-binary', autoInstallEnabled: false }));
    const on = decideTrigger(facts({ serverKind: 'configured-binary', autoInstallEnabled: true }));
    expect(off.action).toBe('nothing-to-do');
    expect(on.action).toBe('nothing-to-do');
  });
});

describe('decideTrigger - managed servers download themselves', () => {
  it('auto-installs when the setting is on and the attempt is unspent', () => {
    const d = decideTrigger(facts());
    expect(d.action).toBe('auto');
    expect(d.reason).toBe('managed-available');
    expect(d.message).toContain('pyright-langserver');
  });

  it('does nothing, and says so, when the setting is off', () => {
    const d = decideTrigger(facts({ autoInstallEnabled: false }));
    expect(d.action).toBe('nothing-to-do');
    expect(d.reason).toBe('auto-install-disabled');
    expect(d.settled).toBe(true);
    // A disabled setting is a decision, not a problem: no error tone, but the
    // message still names the command.
    expect(d.message).toContain('Settings ? Language Servers');
    expect(d.message).toContain('npm install -g pyright');
  });

  it('stops at a spent latch, in a state the user can retry from', () => {
    const d = decideTrigger(facts({ alreadyAttempted: true }));
    expect(d.action).toBe('nothing-to-do');
    expect(d.reason).toBe('already-attempted');
    expect(d.settled).toBe(false);
    expect(d.message).toContain('Retry');
  });

  it('leaves an already-usable path alone', () => {
    const d = decideTrigger(facts({ resolvedPath: '/home/u/.haru/lsp/python/1.1.414/pyright' }));
    expect(d.action).toBe('nothing-to-do');
    expect(d.reason).toBe('already-resolved');
    expect(d.settled).toBe(true);
    expect(d.message).toContain('.haru/lsp');
  });

  it('keeps watching a download the backend already started', () => {
    const d = decideTrigger(facts({ downloading: true, alreadyAttempted: true }));
    expect(d.action).toBe('auto');
    expect(d.reason).toBe('already-downloading');
  });
});

describe('decideTrigger - npm-distributed servers need ONE CLICK', () => {
  const php = facts({
    languageId: 'php',
    serverName: 'intelephense',
    serverKind: 'package-manager',
    installCommand: ['npm', 'install', '-g', 'intelephense'],
    installLine: 'npm install -g intelephense',
  });

  it('never auto-runs, even with the setting on', () => {
    const d = decideTrigger(php);
    expect(d.action).toBe('one-click');
    expect(d.reason).toBe('package-manager-recipe');
    // The reason it is not automatic is the whole point; the message has to
    // say what the user is being protected from.
    expect(d.message).toContain('global');
    expect(d.message).toContain('npm install -g intelephense');
  });

  it('stays one click when the language is in the managed catalogue', () => {
    // python is managed, so a re-ordering that only looked at MANAGED_LANGUAGE_IDS
    // would turn pyright into an automatic `npm -g`.
    expect(MANAGED_LANGUAGE_IDS.has('python')).toBe(true);
    const d = decideTrigger(
      facts({ serverKind: 'package-manager', serverName: 'pyright-langserver' }),
    );
    expect(d.action).toBe('one-click');
  });

  it('does not cover private-npm: the same language with a private recipe does auto', () => {
    // The assertion above is only about the *global* recipe, and this is the case
    // that makes it necessary. Same language, same package, same installer — only
    // the destination differs — and that difference is what moves the decision.
    const globalRecipe = decideTrigger(
      facts({
        languageId: 'php',
        serverName: 'intelephense',
        serverKind: 'package-manager',
        installCommand: ['npm', 'install', '-g', 'intelephense'],
        installLine: 'npm install -g intelephense',
      }),
    );
    const privateRecipe = decideTrigger(
      facts({
        languageId: 'php',
        serverName: 'intelephense',
        serverKind: 'private-npm',
        privateNpm: { package: 'intelephense', entry: 'intelephense' },
        installCommand: ['npm', 'install', '-g', 'intelephense'],
        installLine: 'npm install -g intelephense',
      }),
    );
    expect(globalRecipe.action).toBe('one-click');
    expect(privateRecipe.action).toBe('auto');
  });
});

describe('decideTrigger - a HARU-private npm prefix is automatic', () => {
  const php = facts({
    languageId: 'php',
    serverName: 'intelephense',
    serverKind: 'private-npm',
    privateNpm: { package: 'intelephense', entry: 'intelephense' },
    installCommand: ['npm', 'install', '-g', 'intelephense'],
    installLine: 'npm install -g intelephense',
  });

  it('auto-installs while the setting is on and the attempt is unspent', () => {
    const d = decideTrigger(php);
    expect(d.action).toBe('auto');
    expect(d.reason).toBe('private-npm-available');
    // It must not read as the global-npm warning: nothing global is being done.
    expect(d.message).not.toMatch(/global/);
  });

  it('does nothing, and says where to turn it on, when the setting is off', () => {
    const d = decideTrigger({ ...php, autoInstallEnabled: false });
    expect(d.action).toBe('nothing-to-do');
    expect(d.reason).toBe('auto-install-disabled');
    expect(d.settled).toBe(true);
    expect(d.message).toContain('Settings ? Language Servers');
  });

  it('stops at a spent latch like any other automatic path', () => {
    const d = decideTrigger({ ...php, alreadyAttempted: true });
    expect(d.action).toBe('nothing-to-do');
    expect(d.reason).toBe('already-attempted');
    expect(d.message).toContain('Retry');
  });

  it('is still unreachable when a usable path already exists', () => {
    const d = decideTrigger({ ...php, resolvedPath: '/home/u/.haru/lsp/php/intelephense' });
    expect(d.reason).toBe('already-resolved');
  });

  it('never fires while a toolchain gate is the honest answer', () => {
    // `classifyServerKind` reports `toolchain` for these, so the branch cannot be
    // reached — asserted here because the ordering is the whole argument: put
    // this after the private-npm branch and a missing Go becomes an install
    // attempt that cannot succeed.
    expect(decideTrigger({ ...php, serverKind: 'toolchain', prerequisites: [GO] }).reason).toBe(
      'prerequisite-missing',
    );
  });
});

describe('decideTrigger - a toolchain gate is its own answer', () => {
  const go = facts({
    languageId: 'go',
    serverName: 'gopls',
    serverKind: 'toolchain',
    installCommand: ['go', 'install', 'golang.org/x/tools/gopls@latest'],
    installLine: 'go install golang.org/x/tools/gopls@latest',
    prerequisites: [GO],
  });

  it('names the toolchain, not the server', () => {
    const d = decideTrigger(go);
    expect(d.action).toBe('nothing-to-do');
    expect(d.reason).toBe('prerequisite-missing');
    expect(d.message).toContain('go');
    expect(d.message).toContain('go.dev/dl/');
    // It must NOT read as "the download failed" - nothing was downloaded.
    expect(d.message).not.toMatch(/could not download/);
  });

  it('is not an error tone: a missing toolchain is a setup fact', () => {
    expect(decideTrigger(go).settled).toBe(false);
  });

  it('has its own one-shot notification sentence', () => {
    const text = toolchainGateNotification({
      languageId: 'java',
      label: 'Java',
      serverName: 'jdtls',
      prerequisiteBinary: 'java',
    });
    expect(text).toBe(
      'Could not install the Java language server jdtls, because java was not found.',
    );
  });
});

describe('decideTrigger - a server with no managed artifact says so', () => {
  it('names the server and repeats its own install note', () => {
    const d = decideTrigger(
      facts({
        languageId: 'cpp',
        serverName: 'clangd',
        serverKind: 'manual',
        autoInstallable: false,
        installCommand: [],
        installLine: '',
        notes: 'clangd ships with LLVM - install LLVM first.',
      }),
    );
    expect(d.action).toBe('nothing-to-do');
    expect(d.reason).toBe('no-managed-artifact');
    expect(d.message).toContain('no managed download for clangd');
    expect(d.message).toContain('clangd ships with LLVM');
  });
});

describe('the latch - one attempt per language, re-armable on purpose', () => {
  it('fires once per language and never again on its own', () => {
    const latch = createAutoInstallLatch();
    expect(latch.fire('python')).toBe(true);
    expect(latch.fire('python')).toBe(false);
    expect(latch.fire('python')).toBe(false);
    expect(latch.has('python')).toBe(true);
  });

  it('does not let one language spend another language\'s attempt', () => {
    // The reference implementation's `static AtomicBool` has no key at all: the
    // first language to be detected disables the feature for the entire
    // process. Two languages must be two independent attempts.
    const latch = createAutoInstallLatch();
    expect(latch.fire('python')).toBe(true);
    expect(latch.fire('rust')).toBe(true);
    expect(latch.fire('python')).toBe(false);
    expect(latch.has('rust')).toBe(true);
  });

  it('re-arms on a deliberate retry, and only for that language', () => {
    const latch = createAutoInstallLatch();
    latch.fire('python');
    latch.fire('rust');
    latch.rearm('python');
    expect(latch.has('python')).toBe(false);
    expect(latch.has('rust')).toBe(true);
    expect(latch.fire('python')).toBe(true);
  });

  it('ignores an empty language id rather than spending the latch on it', () => {
    const latch = createAutoInstallLatch();
    expect(latch.fire('')).toBe(false);
    expect(latch.fire('python')).toBe(true);
  });

  it('forgets everything on reset', () => {
    const latch = createAutoInstallLatch();
    latch.fire('python');
    latch.reset();
    expect(latch.has('python')).toBe(false);
  });

  it('exports a shared process-wide instance for the store', () => {
    // Not a test of the value - the store resets it on teardown - but of the
    // fact that the shared latch is a real latch with a re-arm, so the store
    // cannot reach for a process-wide boolean by accident.
    expect(typeof autoInstallLatch.fire).toBe('function');
    expect(typeof autoInstallLatch.rearm).toBe('function');
  });
});

/**
 * The one-click wire's vocabulary, bridged.
 *
 * `lsp-install-progress` emits `stage: 'start' | 'output' | 'done' | 'error'` and
 * `lsp-dl-status` emits phases. Nothing bridged them, so every one-click event
 * failed `reduceDownloadStatus`'s membership test and was dropped — and since
 * nothing re-ran detection either, a successful install left the row saying "not
 * installed" for the rest of the session. These four mappings are the whole fix.
 */
describe('stageToPhase - the one-click wire, translated', () => {
  it('maps every stage the contract defines', () => {
    expect(stageToPhase('start')).toBe('CheckingForUpdate');
    expect(stageToPhase('output')).toBe('Installing');
    expect(stageToPhase('done')).toBe('Ready');
    expect(stageToPhase('error')).toBe('Failed');
  });

  it('drops a stage the contract does not define rather than guessing', () => {
    // Guessing here is what leaves a chip spinning over an install that stopped
    // happening; the same rule `reduceDownloadStatus` applies to the managed wire.
    expect(stageToPhase('reify')).toBeNull();
    expect(stageToPhase('')).toBeNull();
    expect(stageToPhase(undefined)).toBeNull();
    expect(stageToPhase(7)).toBeNull();
  });

  it('tolerates casing and padding, because the string crosses a process boundary', () => {
    expect(stageToPhase(' DONE ')).toBe('Ready');
  });

  it('is not a superset of the managed wire\'s phases, and does not need to be', () => {
    expect(stageToPhase('Downloading')).toBeNull();
    expect(wirePhaseToPhase('output')).toBeNull();
    expect(wirePhaseToPhase('Downloading')).toBe('Downloading');
    expect(wirePhaseToPhase('Extracting')).toBeNull();
  });

  it('produces only phases the managed wire also understands', () => {
    // The bridge is only useful if both halves speak one language, and the
    // half that cannot be trusted is the wire string.
    for (const stage of ['start', 'output', 'done', 'error']) {
      expect(wirePhaseToPhase(stageToPhase(stage))).toBe(stageToPhase(stage));
    }
  });
});

describe('the private npm index - one package, many languages', () => {
  const MANIFEST = [
    { languageId: 'json', privateNpm: { package: 'vscode-langservers-extracted', entry: 'vscode-json-language-server' } },
    { languageId: 'html', privateNpm: { package: 'vscode-langservers-extracted', entry: 'vscode-html-language-server' } },
    { languageId: 'css', privateNpm: { package: 'vscode-langservers-extracted', entry: 'vscode-css-language-server' } },
    { languageId: 'eslint', privateNpm: { package: 'vscode-langservers-extracted', entry: 'vscode-eslint-language-server' } },
    { languageId: 'markdown', privateNpm: { package: 'vscode-langservers-extracted', entry: 'vscode-markdown-language-server' } },
    { languageId: 'yaml', privateNpm: { package: 'yaml-language-server', entry: 'yaml-language-server' } },
    { languageId: 'php', privateNpm: { package: 'intelephense', entry: 'intelephense' } },
    // No private recipe: the global-npm fallback, unchanged.
    { languageId: 'ruby', installCommand: ['gem', 'install', 'solargraph'] },
  ];

  const index: LspNpmIndex = indexNpmSources(MANIFEST);

  it('reads the camelCase column serde emits, and snake_case from a backend without it', () => {
    expect(npmSourceFor(index, 'json')).toEqual({
      package: 'vscode-langservers-extracted',
      entry: 'vscode-json-language-server',
    });
    const snake = indexNpmSources([{ language_id: 'php', private_npm: { package: 'intelephense', entry: 'intelephense' } }]);
    expect(npmSourceFor(snake, 'php')?.package).toBe('intelephense');
  });

  it('indexes the package every one of its languages is served by', () => {
    // Five languages, one package, one download — the reason the index exists.
    expect(index.byPackage.get('vscode-langservers-extracted')).toEqual([
      'json',
      'html',
      'css',
      'eslint',
      'markdown',
    ]);
    expect(index.byPackage.get('intelephense')).toEqual(['php']);
  });

  it('reports nothing for a language with no private recipe', () => {
    expect(npmSourceFor(index, 'ruby')).toBeNull();
    expect(npmSourceFor(null, 'json')).toBeNull();
  });

  it('discards a recipe with no package or no entry, rather than half-installing', () => {
    const broken = indexNpmSources([
      { languageId: 'a', privateNpm: { entry: 'a-server' } },
      { languageId: 'b', privateNpm: { package: 'b-pkg' } },
      { languageId: 'c', privateNpm: { package: '  ', entry: 'c' } },
      { languageId: 'd', privateNpm: null },
      { languageId: 'e', privateNpm: 'nope' },
      null,
      'x',
    ]);
    expect(broken.byLanguage.size).toBe(0);
  });

  it('is empty, not broken, for a payload that is not a manifest', () => {
    // The pre-load window and a build without the command both land here, and
    // both mean the same safe thing: no language claims a private recipe.
    expect(indexNpmSources([]).byLanguage.size).toBe(0);
    expect(indexNpmSources(null).byPackage.size).toBe(0);
    expect(indexNpmSources({ rows: [] }).byLanguage.size).toBe(0);
  });

  it('spends one latch for five languages that share a package', () => {
    // The whole point of keying by package: without it, five detections mean five
    // requests for one `npm install`.
    expect(installLatchKey(index, 'json')).toBe('vscode-langservers-extracted');
    expect(installLatchKey(index, 'markdown')).toBe('vscode-langservers-extracted');
    expect(installLatchKey(index, 'yaml')).toBe('yaml-language-server');
  });

  it('falls back to the language id when there is no recipe or no index at all', () => {
    expect(installLatchKey(index, 'ruby')).toBe('ruby');
    expect(installLatchKey(null, 'json')).toBe('json');
  });
});

describe('languagesForInstallEvent - who one event is about', () => {
  const index = indexNpmSources([
    { languageId: 'json', privateNpm: { package: 'shared-pkg', entry: 'json-server' } },
    { languageId: 'css', privateNpm: { package: 'shared-pkg', entry: 'css-server' } },
    { languageId: 'yaml', privateNpm: { package: 'other-pkg', entry: 'yaml-server' } },
  ]);

  function installs(...ids: string[]): ReadonlyMap<string, LspInstallState> {
    return new Map(
      ids.map((id) => [id, { id, phase: 'NotInstalled', version: null, error: null, requestId: 1, log: [] }]),
    );
  }

  it('covers the named language and every sibling that has state', () => {
    expect(languagesForInstallEvent(index, installs('json', 'css', 'yaml'), 'json')).toEqual([
      'json',
      'css',
    ]);
  });

  it('accepts a package as the id, because a package-keyed backend names one', () => {
    expect(languagesForInstallEvent(index, installs('json', 'css', 'yaml'), 'shared-pkg')).toEqual([
      'json',
      'css',
    ]);
  });

  it('never returns a package name, which is not a language', () => {
    // Every surface lists these rows per language, so an `installs` key taken
    // from the wire's id would render a row for a package HARU has a language for.
    const resolved = languagesForInstallEvent(index, installs('json', 'css'), 'shared-pkg');
    expect(resolved).not.toContain('shared-pkg');
    expect(resolved.every((id) => index.byLanguage.has(id))).toBe(true);
  });

  it('never invents state for a language HARU was not asked about', () => {
    // An install that settles a language the user has no file open for must not
    // put a row in Settings for it.
    expect(languagesForInstallEvent(index, installs('json'), 'json')).toEqual(['json']);
  });

  it('still names the language when there is no index at all', () => {
    expect(languagesForInstallEvent(null, installs('json'), 'json')).toEqual(['json']);
  });
});

describe('degrading honestly', () => {  it('separates a network wall from a blocked write from a missing toolchain', () => {
    expect(classifyInstallFailure('ENOTFOUND registry.npmjs.org')).toBe('network');
    expect(classifyInstallFailure('connect ETIMEDOUT 104.16.0.1:443')).toBe('network');
    expect(classifyInstallFailure('EACCES: permission denied, open ~/.haru/lsp')).toBe('permission');
    expect(classifyInstallFailure('The system cannot find the file specified')).toBe('toolchain');
    expect(classifyInstallFailure('')).toBe('unknown');
  });

  it('never invents a cause it was not given', () => {
    const d = describeInstallFailure('digest mismatch', { serverName: 'pyright-langserver' });
    expect(d).toContain('digest mismatch');
  });

  it('says which wall it hit, with the command as the way out', () => {
    const network = describeInstallFailure('ENOTFOUND', {
      serverName: 'pyright-langserver',
      installLine: 'npm install -g pyright',
    });
    expect(network).toContain('network');
    expect(network).toContain('npm install -g pyright');
    expect(network).toMatch(/retry/i);

    const denied = describeInstallFailure('EACCES', {
      serverName: 'pyright-langserver',
      installLine: 'npm install -g pyright',
    });
    expect(denied).toContain('permissions on ~/.haru');
    expect(denied).toContain('npm install -g pyright');
  });

  it('says something even with no error text at all', () => {
    expect(describeInstallFailure(null, { serverName: 'gopls' })).toContain('gopls');
  });
});
