/**
 * The manifest was loading and changing nothing.
 *
 * `LanguageSupport` in `backend/src/lsp_support.rs` is
 * `#[serde(rename_all = "camelCase")]`, so `lsp_support_manifest` emits
 * `languageId`, `fileExtensions`, `installCommand`, `installBinary`,
 * `autoInstallable`. The frontend's `RawLanguageSupport` declared those same
 * five fields in snake_case. `normalize()` therefore read `languageId` as
 * `undefined` from every row, every row failed its `if (!entry.languageId)
 * continue` guard, and all 24 were dropped.
 *
 * The command succeeded. `loadLanguageSupport()` returned `true`. Nothing
 * failed, nothing logged, and the static 13-row fallback stayed the whole
 * session — so `.json`, `.yml` and `.md` were reported as extensions HARU had
 * no configuration for, in a project where all three are configured with real
 * Microsoft and YAML servers.
 *
 * The test that should have caught it did not, because it fed snake_case in
 * (`missing.test.ts`): it asserted the frontend's own misreading back at itself.
 * So the rows here are the shape serde actually produces, and the assertions are
 * about the consequence - real lookups, a table that says it was loaded - rather
 * than about a field surviving normalisation.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';

const mockInvoke = vi.hoisted(() => vi.fn());

vi.mock('@tauri-apps/api/core', () => ({
  invoke: (...args: unknown[]) => mockInvoke(...args),
}));

import {
  applyLanguageSupportManifest,
  isLanguageSupportLoaded,
  loadLanguageSupport,
  resetLanguageSupport,
  supportForLanguage,
} from '../support';
import { explainMissingServer } from '../missing';

/** One row exactly as `serde(rename_all = "camelCase")` serialises it. */
function camelRow(languageId: string, exts: string[], command: string) {
  return {
    languageId,
    label: languageId.toUpperCase(),
    fileExtensions: exts,
    command,
    args: ['--stdio'],
    installCommand: ['npm', 'install', '-g', 'vscode-langservers-extracted'],
    installBinary: command,
    autoInstallable: true,
    prerequisites: [{ binary: 'node', detail: 'a Node.js program', blocking: false }],
    capabilities: {
      completion: true, hover: true, definition: false, references: false,
      documentSymbol: false, codeAction: false, diagnostics: true,
      formatting: true, rename: false, signatureHelp: false,
    },
    notes: null,
    builtin: true,
  };
}

beforeEach(() => {
  resetLanguageSupport();
  mockInvoke.mockReset();
});

afterEach(() => {
  mockInvoke.mockReset();
});

describe('the manifest wire shape', () => {
  it('keeps a camelCase row instead of dropping it', () => {
    const rows = applyLanguageSupportManifest([camelRow('json', ['json', 'jsonc'], 'vscode-json-language-server')]);
    expect(rows).toHaveLength(1);
    expect(rows[0].languageId).toBe('json');
    expect(rows[0].fileExtensions).toEqual(['json', 'jsonc']);
    expect(rows[0].installCommand).toEqual(['npm', 'install', '-g', 'vscode-langservers-extracted']);
    expect(rows[0].autoInstallable).toBe(true);
    expect(rows[0].prerequisites).toEqual([
      { binary: 'node', detail: 'a Node.js program', blocking: false },
    ]);
  });

  it('still reads a snake_case row, so a backend without the rename degrades instead of emptying', () => {
    const rows = applyLanguageSupportManifest([
      {
        language_id: 'json',
        label: 'JSON',
        file_extensions: ['json'],
        command: 'vscode-json-language-server',
        args: ['--stdio'],
        install_command: ['npm', 'install', '-g', 'vscode-json-language-server'],
        install_binary: 'vscode-json-language-server',
        auto_installable: true,
        prerequisites: [],
        capabilities: { completion: true },
        notes: null,
        builtin: true,
      },
    ]);
    expect(rows).toHaveLength(1);
    expect(rows[0].languageId).toBe('json');
  });

  it('drops a row with no language id rather than indexing it under undefined', () => {
    expect(applyLanguageSupportManifest([{ label: 'nameless' }, null, 'x', 7])).toEqual([]);
  });

  it('a whole 24-row manifest replaces the fallback rather than thinning it', async () => {
    // The shape of the bug: a full manifest applied to the table and left it
    // exactly as it was. Anything that changes nothing must not report success.
    const ids: [string, string[], string][] = [
      ['json', ['json', 'jsonc'], 'vscode-json-language-server'],
      ['yaml', ['yaml', 'yml'], 'yaml-language-server'],
      ['markdown', ['md', 'mdx'], 'vscode-markdown-language-server'],
      ['html', ['html', 'htm'], 'vscode-html-language-server'],
      ['css', ['css', 'scss', 'less'], 'vscode-css-language-server'],
      ['eslint', ['eslintrc', 'eslintignore'], 'vscode-eslint-language-server'],
      ['sql', ['sql'], 'sql-language-server'],
      ['csharp', ['cs'], 'OmniSharp'],
      ['dart', ['dart'], 'dart'],
      ['kotlin', ['kt', 'kts'], 'kotlin-language-server'],
      ['powershell', ['ps1', 'psm1', 'psd1'], 'pwsh'],
      ['typescript', ['ts', 'tsx'], 'typescript-language-server'],
    ];
    mockInvoke.mockResolvedValue(ids.map(([id, exts, cmd]) => camelRow(id, exts, cmd)));

    await expect(loadLanguageSupport()).resolves.toBe(true);
    expect(isLanguageSupportLoaded(), 'a manifest that applied rows is loaded').toBe(true);
    expect(supportForLanguage('json')?.command).toBe('vscode-json-language-server');
  });
});

describe('loaded is only true when the table is the backend\'s', () => {
  it('a payload with no usable row is not a loaded table', async () => {
    // The other half of the original failure. `invoke` resolved, `apply…`
    // returned [], and `loadLanguageSupport` answered `true` - so every
    // downstream caller believed a fallback-only table was authoritative and
    // went on to call a missing row a registry gap. A command returning is not
    // the same as the table having been read.
    mockInvoke.mockResolvedValue([{ label: 'a row with no language id' }, null, 'nope']);
    await expect(loadLanguageSupport()).resolves.toBe(false);
    expect(isLanguageSupportLoaded()).toBe(false);
  });

  it('a command that rejects is not a loaded table', async () => {
    mockInvoke.mockRejectedValue(new Error('command lsp_support_manifest not found'));
    await expect(loadLanguageSupport()).resolves.toBe(false);
    expect(isLanguageSupportLoaded()).toBe(false);
  });

  it('a non-array payload is not a loaded table', async () => {
    mockInvoke.mockResolvedValue({ rows: [] });
    await expect(loadLanguageSupport()).resolves.toBe(false);
    expect(isLanguageSupportLoaded()).toBe(false);
  });

  it('reset returns to unloaded', () => {
    expect(isLanguageSupportLoaded()).toBe(false);
  });
});

describe('what the user saw, and what it should say', () => {
  beforeEach(() => {
    mockInvoke.mockResolvedValue([
      camelRow('json', ['json', 'jsonc'], 'vscode-json-language-server'),
      camelRow('yaml', ['yaml', 'yml'], 'yaml-language-server'),
      camelRow('markdown', ['md', 'mdx'], 'vscode-markdown-language-server'),
    ]);
  });

  it('after the manifest loads, json / yml / md resolve to their real servers', async () => {
    await loadLanguageSupport();

    for (const [ext, id, command] of [
      ['.json', 'json', 'vscode-json-language-server'],
      ['.jsonc', 'json', 'vscode-json-language-server'],
      ['.yml', 'yaml', 'yaml-language-server'],
      ['.yaml', 'yaml', 'yaml-language-server'],
      ['.md', 'markdown', 'vscode-markdown-language-server'],
      ['.mdx', 'markdown', 'vscode-markdown-language-server'],
    ] as const) {
      const e = explainMissingServer(ext);
      expect(e.languageId, `${ext} resolves to ${id}`).toBe(id);
      expect(e.server, `${ext} is served by ${command}`).toBe(command);
      expect(e.reason, `${ext} is not a registry gap`).not.toBe('not-configured');
      expect(e.reason, `${ext} is a server that is simply not installed`).toBe('not-installed');
    }
  });

  it('and the explanation names the server rather than a registry hole', async () => {
    await loadLanguageSupport();
    const e = explainMissingServer('.yml');
    // The claim is now about an uninstalled package, which is the whole point of
    // the module: the server's name and the command that installs it.
    expect(e.headline).toBe('yaml-language-server is not installed, so .yml files get no language support.');
    expect(e.detail).toContain('npm install -g vscode-langservers-extracted');
    expect(e.languageId).toBe('yaml');
    for (const text of [e.headline, e.detail]) {
      expect(text, 'no registry claim').not.toContain('language registry');
      expect(text, 'no "Aleph has no configuration"').not.toContain('Aleph has no configuration');
    }
  });

  it('the data-file extensions produce no language-server claim at all', async () => {
    await loadLanguageSupport();
    for (const ext of ['diff', 'env', 'gitignore', 'example', 'lock', 'log', 'csv', 'patch']) {
      const e = explainMissingServer(`.${ext}`);
      expect(e.reason, `.${ext} is a data format, not a language`).toBe('not-applicable');
      expect(e.installLine, `.${ext} has no install to offer`).toBe('');
      expect(e.autoInstallable, `.${ext} is not installable`).toBe(false);
      expect(e.prerequisites, `.${ext} has no prerequisites`).toEqual([]);
    }
    // And with the table still unloaded, because the answer does not depend on it.
    resetLanguageSupport();
    for (const ext of ['diff', 'env', 'gitignore', 'example']) {
      expect(explainMissingServer(`.${ext}`).reason, `.${ext} unloaded`).toBe('not-applicable');
    }
  });

  it('a real gap is still reported honestly once the table is loaded', async () => {
    await loadLanguageSupport();
    // These are languages with real server ecosystems HARU does not ship. The
    // honest sentence is the point: the user was misled by false ones, not by
    // this one, and papering over a real gap would be the same failure again.
    // `.toml` was the original example and is no longer a gap — it is
    // configured for `taplo` — so it left this list rather than being asserted
    // as both a gap and a configured language.
    for (const ext of ['bat', 'properties', 'gradle']) {
      const e = explainMissingServer(`.${ext}`);
      expect(e.reason, `.${ext} is a genuine gap`).toBe('not-configured');
      expect(e.detail, `.${ext} is named`).toContain(`Aleph has no configuration for .${ext} files`);
      expect(e.detail, `.${ext} says what to do`).toContain('registered for this extension from Settings');
    }
  });

  it('a language HARU now configures is not reported as a gap', async () => {
    // The other half of the test above: closing a gap must actually close it.
    // `.toml` used to answer `not-configured` and would have kept doing so if
    // only the gap tests had been updated.
    await loadLanguageSupport();
    const e = explainMissingServer('.toml');
    expect(e.reason).toBe('not-installed');
    expect(e.server).toBe('taplo');
    expect(e.detail).not.toContain('Aleph has no configuration');
  });

  it('and a real gap is not a verdict before the table has been read', () => {
    // Same extension, opposite answer, and that difference is the bug: the
    // unloaded state has to be distinguishable from the checked one.
    const unloaded = explainMissingServer('.bat');
    expect(unloaded.reason).toBe('not-checked');
    expect(unloaded.detail).not.toContain('language registry');
  });
});
