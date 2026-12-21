// The missing-server explanation: install commands, prerequisites, and the
// one-shot latch.

import { describe, it, expect, beforeEach } from 'vitest';
import {
  createOneShotLatch,
  explainMissingServer,
  renderInstallCommand,
  toolchainNotificationFor,
} from '../missing';
import {
  applyLanguageSupportManifest,
  EXTRA_LANGUAGE_SUPPORT,
  resetLanguageSupport,
  supportForLanguage,
} from '../support';

beforeEach(() => {
  resetLanguageSupport();
});

/**
 * Put the catalogue in the state the app reaches once `lsp_support_manifest`
 * lands. `not-configured` means "HARU checked and there is genuinely no server
 * for this", and these tests are about that sentence, so the table has to be in
 * the checked state for the assertion to mean anything. The unloaded state has
 * its own answer - `not-checked` - and `manifestWireShape.test.ts` covers it.
 *
 * The row is a real one from the manifest, for a language nothing else in this
 * file asserts on.
 */
function consultManifest(): void {
  applyLanguageSupportManifest([
    {
      languageId: 'yaml',
      label: 'YAML',
      fileExtensions: ['yaml', 'yml'],
      command: 'yaml-language-server',
      args: ['--stdio'],
      installCommand: ['npm', 'install', '-g', 'yaml-language-server'],
      installBinary: 'yaml-language-server',
      autoInstallable: true,
      prerequisites: [{ binary: 'node', detail: 'a Node.js program', blocking: false }],
      capabilities: { completion: true, hover: true, diagnostics: true, formatting: true },
      notes: null,
      builtin: true,
    },
  ]);
}

describe('renderInstallCommand', () => {
  it('joins the argv with spaces', () => {
    expect(renderInstallCommand(['npm', 'install', '-g', 'pyright'])).toBe('npm install -g pyright');
  });

  it('drops empty parts rather than emitting a double space', () => {
    expect(renderInstallCommand(['gem', '', 'install'])).toBe('gem install');
  });

  it('is empty for an empty command, not a stray space', () => {
    expect(renderInstallCommand([])).toBe('');
  });
});

describe('explainMissingServer - languages HARU does not know', () => {
  beforeEach(() => {
    consultManifest();
  });

  it('reports not-configured and says so plainly', () => {
    const e = explainMissingServer('.ex');
    expect(e.reason).toBe('not-configured');
    expect(e.languageId).toBe('');
    expect(e.server).toBe('');
    expect(e.installCommand).toEqual([]);
    expect(e.headline).toContain('.ex');
    expect(e.autoInstallable).toBe(false);
  });

  it('points at Settings for the remedy', () => {
    expect(explainMissingServer('.ex').detail).toContain('Settings');
  });

  it('does not blame the project', () => {
    expect(explainMissingServer('.ex').detail).toContain('not a problem with the project');
  });

  /**
   * The same extension, before the table has been read. `not-configured` here
   * would be HARU reporting on a table it has not consulted - which is how a
   * project with `vscode-json-language-server` configured was told it had a
   * registry gap for `.json`.
   */
  it('is not a verdict at all before the manifest has been consulted', () => {
    resetLanguageSupport();
    const e = explainMissingServer('.ex');
    expect(e.reason).toBe('not-checked');
    expect(e.detail).not.toContain('language registry');
    expect(e.detail).not.toContain('Settings');
  });

  it('and a file that is not a language gets no claim in either state', () => {
    for (const ext of ['.diff', '.env', '.gitignore', '.example', '.lock']) {
      expect(explainMissingServer(ext).reason, ext).toBe('not-applicable');
      expect(explainMissingServer(ext).headline, ext).toBe('');
    }
    resetLanguageSupport();
    for (const ext of ['.diff', '.env', '.gitignore', '.example', '.lock']) {
      expect(explainMissingServer(ext).reason, `${ext} unloaded`).toBe('not-applicable');
    }
  });
});

describe('explainMissingServer - a known language with no server installed', () => {
  it('names the server and gives the exact install command for Python', () => {
    const e = explainMissingServer('.py');
    expect(e.reason).toBe('not-installed');
    expect(e.languageId).toBe('python');
    expect(e.label).toBe('Python');
    expect(e.server).toBe('pyright-langserver');
    expect(e.installLine).toBe('npm install -g pyright');
    expect(e.autoInstallable).toBe(true);
  });

  it('accepts a bare file name as well as an extension', () => {
    expect(explainMissingServer('main.py').languageId).toBe('python');
    expect(explainMissingServer('py').languageId).toBe('python');
    expect(explainMissingServer('main.py').reason).toBe('not-installed');
  });

  it('puts the command in the detail sentence', () => {
    expect(explainMissingServer('.py').detail).toContain('npm install -g pyright');
  });

  it('does not call an uninstalled server a failure', () => {
    expect(explainMissingServer('.py').reason).not.toBe('failed');
  });

  it('does not blame Python itself - pyright is an npm package', () => {
    const e = explainMissingServer('.py');
    // node is named as advice, which is why this is a plain missing install and
    // not a toolchain dead end.
    expect(supportForLanguage('python')!.prerequisites.some((p) => p.binary === 'node')).toBe(true);
    expect(e.reason).toBe('not-installed');
    expect(e.prerequisiteBinary).toBe('');
    expect(supportForLanguage('python')?.notes).toContain('ruff is a linter and formatter');
  });
});

describe('explainMissingServer - the toolchain cases', () => {
  it('leads with the toolchain for Go, in Zed\'s shape', () => {
    const e = explainMissingServer('.go');
    expect(e.reason).toBe('prerequisite-missing');
    expect(e.headline).toContain('because go was not found');
    expect(e.headline).toContain('Go');
  });

    it('never blames cargo for rust-analyzer, because no toolchain is needed', () => {
      // Was `names cargo for Rust, not rust-analyzer`. That assertion was the
      // bug: cargo is not a blocking prerequisite, because HARU installs
      // rust-analyzer as a standalone managed binary. It is now asserted in the
      // direction that is actually true.
      const e = explainMissingServer('.rs');
      expect(e.reason).not.toBe('prerequisite-missing');
      expect(e.prerequisiteBinary).toBe('');
      expect(e.headline).not.toContain('cargo was not found');
    });

  it('names java for jdtls and offers no one-line install', () => {
    const e = explainMissingServer('.java');
    expect(e.reason).toBe('prerequisite-missing');
    expect(e.installLine).toBe('');
    expect(e.autoInstallable).toBe(false);
  });

  it('has no toolchain prerequisite for clangd, so it is a plain missing install', () => {
    // clangd's prerequisite IS clangd, i.e. the server itself - that is an
    // install, not a missing toolchain, so the sentence must be the runnable one.
    const e = explainMissingServer('.cpp');
    expect(e.server).toBe('clangd');
    expect(e.reason).toBe('not-installed');
  });

  /// The regression this whole branch exists for: node is a prerequisite of
  /// every npm-delivered server, and treating it as blocking turned "pyright is
  /// not installed" into "could not install pyright because node was not found" —
  /// a toolchain dead-end for a server that is simply absent.
  it('is a plain missing install for an npm-delivered server', () => {
    for (const ext of ['.py', '.ts', '.php', '.vue', '.svelte', '.sh']) {
      const e = explainMissingServer(ext);
      expect(e.reason, ext).toBe('not-installed');
      expect(e.prerequisiteBinary, ext).toBe('');
      expect(e.installLine, ext).not.toBe('');
      expect(e.autoInstallable, ext).toBe(true);
    }
  });

  it('does not offer to auto-install a language with no recipe', () => {
    expect(explainMissingServer('.java').autoInstallable).toBe(false);
    expect(explainMissingServer('.cpp').autoInstallable).toBe(false);
  });
});

describe('explainMissingServer - a real failure', () => {
  it('reports failed and quotes the reason', () => {
    const e = explainMissingServer('.py', 'initialize timed out after 15s');
    expect(e.reason).toBe('failed');
    expect(e.headline).toContain('failed to start');
    expect(e.detail).toContain('initialize timed out after 15s');
    expect(e.detail).toContain('pyright-langserver --stdio');
  });

  it('still lists the prerequisites when a start actually failed', () => {
    const e = explainMissingServer('.go', 'exit status 1');
    expect(e.prerequisites.length).toBeGreaterThan(0);
  });

  it('is not auto-installable - a crash is not an uninstall', () => {
    expect(explainMissingServer('.py', 'boom').autoInstallable).toBe(false);
  });
});

describe('the extra languages', () => {
  it('binds PHP to intelephense --stdio', () => {
    const e = explainMissingServer('.php');
    expect(e.server).toBe('intelephense');
    expect(supportForLanguage('php')?.args).toEqual(['--stdio']);
    expect(e.installLine).toBe('npm install -g intelephense');
  });

  /// solargraph takes the transport as a positional subcommand. `solargraph
  /// --stdio` is a common and total mistake: bare `solargraph` opens a TCP
  /// socket, which a stdio client can never talk to.
  it('binds Ruby to `solargraph stdio`, not `--stdio`', () => {
    const support = supportForLanguage('ruby');
    expect(support?.command).toBe('solargraph');
    expect(support?.args).toEqual(['stdio']);
    expect(support?.installCommand).toEqual(['gem', 'install', 'solargraph']);
    expect(explainMissingServer('.rb').prerequisites.some((p) => p.includes('Ruby'))).toBe(true);
  });

  it('binds Vue to vue-language-server --stdio', () => {
    const support = supportForLanguage('vue');
    expect(support?.command).toBe('vue-language-server');
    expect(support?.args).toEqual(['--stdio']);
    expect(support?.installCommand).toEqual(['npm', 'install', '-g', '@vue/language-server']);
  });

  /// The package is `svelte-language-server`; the executable is `svelteserver`.
  it('binds Svelte to the svelteserver executable, not the package name', () => {
    const support = supportForLanguage('svelte');
    expect(support?.command).toBe('svelteserver');
    expect(support?.installBinary).toBe('svelteserver');
    expect(support?.installCommand).toEqual(['npm', 'install', '-g', 'svelte-language-server']);
  });

  /// `start` selects stdio - there is no `--stdio` flag.
  it('binds shell scripts to `bash-language-server start`', () => {
    const support = supportForLanguage('shellscript');
    expect(support?.command).toBe('bash-language-server');
    expect(support?.args).toEqual(['start']);
    expect(support?.fileExtensions).toEqual(['sh', 'bash', 'zsh', 'ksh']);
  });

  it('gives every added language an install command', () => {
    for (const entry of EXTRA_LANGUAGE_SUPPORT) {
      expect(entry.installCommand.length, entry.languageId).toBeGreaterThan(0);
      expect(entry.autoInstallable, entry.languageId).toBe(true);
      expect(entry.prerequisites.length, entry.languageId).toBeGreaterThan(0);
    }
  });

  /// Only `gem install solargraph` genuinely cannot proceed without Ruby. The
  /// npm-delivered servers all name node, but npm already refuses to run
  /// without it - marking those blocking would produce a "could not install"
  /// notification for an install HARU never attempted.
  it('marks only the gem-delivered server as blocked by its runtime', () => {
    const blocking = EXTRA_LANGUAGE_SUPPORT.filter((e) => e.prerequisites.some((p) => p.blocking));
    expect(blocking.map((e) => e.languageId)).toEqual(['ruby']);
  });

  it('gives every added language a real, non-empty server command', () => {
    for (const entry of EXTRA_LANGUAGE_SUPPORT) {
      expect(entry.command.trim(), entry.languageId).not.toBe('');
      expect(entry.args.length, entry.languageId).toBeGreaterThan(0);
    }
  });

  it('gives every added language at least one file extension', () => {
    for (const entry of EXTRA_LANGUAGE_SUPPORT) {
      expect(entry.fileExtensions.length, entry.languageId).toBeGreaterThan(0);
    }
  });
});

describe('honest capability declarations', () => {
  it('does not claim rename for a server without it', () => {
    expect(supportForLanguage('php')?.capabilities.rename).toBe(false);
    expect(supportForLanguage('ruby')?.capabilities.rename).toBe(false);
  });

  it('does not claim shell diagnostics that need shellcheck', () => {
    const shell = supportForLanguage('shellscript')!;
    expect(shell.capabilities.diagnostics).toBe(false);
    expect(shell.capabilities.formatting).toBe(false);
    expect(shell.notes).toContain('shellcheck');
  });

  it('declares a parse-only server as such', () => {
    // vscode-json-language-server validates and formats; it has no references
    // and no symbol tree. Asserted against the real row, which the static
    // fallback now carries — it used to be missing from it, and that absence is
    // what produced the false "no configuration for .json files" report.
    const json = supportForLanguage('json');
    expect(json).toBeDefined();
    expect(json!.command).toBe('vscode-json-language-server');
    expect(json!.fileExtensions).toEqual(['json', 'jsonc']);
    expect(json!.capabilities.references).toBe(false);
    expect(json!.capabilities.formatting).toBe(true);
    expect(json!.capabilities.completion).toBe(true);
    expect(json!.capabilities.diagnostics).toBe(true);
    // The alias extensions resolve to the same server, which is the half of the
    // report that named `.yml` and `.md` too.
    expect(supportForLanguage('markdown')?.command).toBe('vscode-markdown-language-server');
    expect(explainMissingServer('.json').reason).toBe('not-installed');
  });

  it('reads a manifest row in the camelCase shape the command actually emits', () => {
    // `LanguageSupport` is `#[serde(rename_all = "camelCase")]`. Reading these
    // rows with snake_case field names dropped every one of them, which is the
    // whole bug; see `manifestWireShape.test.ts`.
    const [row] = applyLanguageSupportManifest([
      {
        languageId: 'json',
        label: 'JSON',
        fileExtensions: ['json', 'jsonc'],
        command: 'vscode-json-language-server',
        args: ['--stdio'],
        installCommand: ['npm', 'install', '-g', 'vscode-langservers-extracted'],
        installBinary: 'vscode-json-language-server',
        autoInstallable: true,
        prerequisites: [{ binary: 'node', detail: 'a Node.js program', blocking: false }],
        capabilities: {
          completion: true, hover: true, definition: false, references: false,
          documentSymbol: false, codeAction: false, diagnostics: true,
          formatting: true, rename: false, signatureHelp: false,
        },
        notes: null,
        builtin: true,
      },
    ]);
    expect(row.languageId).toBe('json');
    expect(row.capabilities.references).toBe(false);
    expect(row.capabilities.formatting).toBe(true);
    expect(explainMissingServer('.json').reason).toBe('not-installed');
  });
});

describe('the one-shot latch', () => {
  it('fires exactly once per key', () => {
    const latch = createOneShotLatch();
    expect(latch.fire('python')).toBe(true);
    expect(latch.fire('python')).toBe(false);
    expect(latch.fire('python')).toBe(false);
  });

  it('is per key, so a second language still gets its own notification', () => {
    const latch = createOneShotLatch();
    expect(latch.fire('go')).toBe(true);
    expect(latch.fire('java')).toBe(true);
    expect(latch.fire('go')).toBe(false);
  });

  it('survives many calls, which is what a project with 40 .py files does', () => {
    const latch = createOneShotLatch();
    const results = Array.from({ length: 40 }, () => latch.fire('python'));
    expect(results.filter(Boolean)).toHaveLength(1);
  });

  it('reports what it has fired and can be reset', () => {
    const latch = createOneShotLatch();
    latch.fire('python');
    expect(latch.has('python')).toBe(true);
    latch.reset();
    expect(latch.has('python')).toBe(false);
    expect(latch.fire('python')).toBe(true);
  });

  it('is not shared between instances, so tests cannot leak into each other', () => {
    expect(createOneShotLatch().fire('python')).toBe(true);
    expect(createOneShotLatch().fire('python')).toBe(true);
  });
});

describe('toolchainNotificationFor', () => {
  /// Zed's exact sentence: `go.rs:78-79`.
  it("mirrors Zed's Go wording", () => {
    const message = toolchainNotificationFor(explainMissingServer('.go'));
    expect(message).toBe('Could not install the Go language server gopls, because go was not found.');
  });

    it('never notifies about a toolchain for a managed standalone server', () => {
      // Was `names cargo for Rust`. rust-analyzer is delivered standalone, so
      // there is no toolchain to nag about and a toast here would be a lie.
      expect(toolchainNotificationFor(explainMissingServer('.rs'))).toBeNull();
    });

  it('returns null when the toolchain is fine and only the server is missing', () => {
    expect(toolchainNotificationFor(explainMissingServer('.py'))).toBeNull();
  });

  it('returns null for a language HARU does not know', () => {
    expect(toolchainNotificationFor(explainMissingServer('.ex'))).toBeNull();
  });

  it('returns null for a real failure - that goes in the status strip', () => {
    expect(toolchainNotificationFor(explainMissingServer('.py', 'boom'))).toBeNull();
  });
});
