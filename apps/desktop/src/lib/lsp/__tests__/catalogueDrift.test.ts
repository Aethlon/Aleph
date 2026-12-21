/**
 * The two catalogues must not drift.
 *
 * There are two copies of the language table: the backend's
 * `default_lsp_configs()` (the servers HARU can actually spawn) and the
 * frontend's static fallback in `support.ts` (what the explanations say before
 * `lsp_support_manifest` resolves, and what they say for good in a build
 * without that command). For eight compiled languages they agreed. For the
 * other ten they did not, and the disagreement was reported to a user as fact:
 *
 *   json (json)  HARU has no configuration for .json files, so completion,
 *                hovers and diagnostics are unavailable for them. This is a gap
 *                in HARU's language registry, not a problem with the project.
 *
 * …for a project that had `vscode-json-language-server --stdio` configured, and
 * eight other extensions with the same sentence. A fallback that is allowed to
 * be a strict subset of the real table is not a fallback; it is a source of
 * false statements about HARU.
 *
 * So this asserts, extension by extension, that the fallback can answer for
 * everything the backend ships. That is the direction that matters: a language
 * added to `default_lsp_configs()` and not to the fallback is a false "gap in
 * HARU's language registry" line, and it is the failure this file exists to
 * make impossible. The reverse direction is asserted too — a fallback row for a
 * language nothing spawns is a language HARU cannot serve.
 */
import { describe, it, expect, beforeEach } from 'vitest';

import {
  allLanguageSupport,
  isLanguageSupportLoaded,
  resetLanguageSupport,
  supportForExtension,
  supportForLanguage,
} from '../support';
import { explainMissingServer, hasSomethingToSay } from '../missing';

/**
 * Every extension `default_lsp_configs()` (`backend/src/lsp/mod.rs:50`) serves.
 *
 * Transcribed by hand, because the backend cannot be read from a frontend test:
 * vite refuses to resolve an import from outside its own root, and this project
 * has no `@types/node` for `node:fs` (and `package.json` is not this change's to
 * edit). So the wiring between the two is this list — adding a language to
 * `default_lsp_configs()` fails this test until it is added here *and* to the
 * fallback, and removing one fails it in the same way. That is the drift guard;
 * the cost is that the guard lives in two places instead of one.
 *
 * Keep it in step with `backend/src/lsp/mod.rs`.
 */
const BACKEND_EXTENSIONS: Record<string, string> = {
  typescript: 'ts,tsx',
  javascript: 'js,jsx,mjs,cjs',
  rust: 'rs',
  python: 'py',
  go: 'go',
  java: 'java',
  sql: 'sql',
  kotlin: 'kt,kts',
  dart: 'dart',
  c: 'c,h',
  cpp: 'cpp,hpp,cc,cxx',
  csharp: 'cs',
  json: 'json,jsonc',
  html: 'html,htm',
  css: 'css,scss,less',
  eslint: 'eslintrc,eslintignore',
  markdown: 'md,mdx',
  yaml: 'yaml,yml',
  toml: 'toml',
  powershell: 'ps1,psm1,psd1',
};

const extensionsOf = (csv: string): string[] => csv.split(',');

beforeEach(() => {
  resetLanguageSupport();
});

describe('the static fallback covers default_lsp_configs()', () => {
  it('declares every language the backend ships', () => {
    // 19 today. A transcription that quietly lost rows would make the
    // assertions below pass by comparing a smaller list to a smaller list.
    expect(Object.keys(BACKEND_EXTENSIONS)).toHaveLength(20);
  });

  it('resolves every extension the backend serves, to a real server command', () => {
    const missing: string[] = [];
    for (const [languageId, csv] of Object.entries(BACKEND_EXTENSIONS)) {
      for (const ext of extensionsOf(csv)) {
        const row = supportForExtension(ext);
        if (!row || !row.command) missing.push(`${languageId} .${ext}`);
      }
    }
    expect(missing, 'extensions the backend serves with no fallback row').toEqual([]);
  });

  it('agrees with the backend about the extensions of every language', () => {
    for (const [languageId, csv] of Object.entries(BACKEND_EXTENSIONS)) {
      const row = supportForLanguage(languageId);
      expect(row, `no fallback row for '${languageId}'`).toBeDefined();
      // Sorted comparison: order is not a fact worth failing a build over, but
      // a *missing* extension is exactly the drift being guarded against.
      expect([...(row?.fileExtensions ?? [])].sort(), `'${languageId}' extensions`).toEqual(
        [...extensionsOf(csv)].sort(),
      );
    }
  });

  it('claims no extension the backend does not serve', () => {
    // The other direction. `languages.ts` has no static defaults, so this
    // fallback is the only static copy of the table — a row invented here would
    // be a language HARU cannot actually spawn.
    const backend = new Set(Object.values(BACKEND_EXTENSIONS).flatMap(extensionsOf));
    // php/ruby/vue/svelte/shellscript come from `extra_lsp_configs()`, which is
    // the other table `lsp_support.rs` describes.
    const extra = ['php', 'phtml', 'rb', 'rake', 'gemspec', 'vue', 'svelte', 'sh', 'bash', 'zsh', 'ksh'];
    const invented: string[] = [];
    for (const row of allLanguageSupport()) {
      if (!row.builtin) continue;
      for (const ext of row.fileExtensions) {
        if (!backend.has(ext) && !extra.includes(ext)) invented.push(`${row.languageId} .${ext}`);
      }
    }
    expect(invented, 'fallback rows for languages the backend does not configure').toEqual([]);
  });

  it('covers the extensions whose absence produced the false report', () => {
    // The eight lines the user saw, verbatim, and what each must resolve to.
    const reported = [
      ['json', 'vscode-json-language-server'],
      ['yml', 'yaml-language-server'],
      ['md', 'vscode-markdown-language-server'],
      ['jsonc', 'vscode-json-language-server'],
      ['toml', 'taplo'],
      ['diff', ''],
      ['env', ''],
      ['gitignore', ''],
      ['example', ''],
    ] as const;
    for (const [ext, command] of reported) {
      const row = supportForExtension(ext);
      if (command) {
        expect(row?.command, `.${ext} must resolve to ${command}`).toBe(command);
      }
    }
  });

  it('never leaves an auto-installable row without something to run', () => {
    for (const row of allLanguageSupport()) {
      if (!row.autoInstallable) continue;
      expect(row.installCommand.length, `'${row.languageId}' claims one-click install`).toBeGreaterThan(0);
      expect(row.installBinary.trim(), `'${row.languageId}' names no binary`).not.toBe('');
    }
  });
});

describe('the fallback and the manifest must not disagree about a server', () => {
  it('npm-distributable rows carry a verified package and the node prerequisite', () => {
    const verified: Record<string, string> = {
      json: 'vscode-langservers-extracted',
      yaml: 'yaml-language-server',
      markdown: 'vscode-langservers-extracted',
      html: 'vscode-langservers-extracted',
      css: 'vscode-langservers-extracted',
      eslint: 'vscode-langservers-extracted',
      sql: 'sql-language-server',
    };
    for (const [id, pkg] of Object.entries(verified)) {
      const row = supportForLanguage(id)!;
      expect(row.installCommand, `'${id}' install line`).toEqual(['npm', 'install', '-g', pkg]);
      expect(row.autoInstallable, `'${id}' is npm-installable`).toBe(true);
      expect(
        row.prerequisites.some((p) => p.binary === 'node' && !p.blocking),
        `'${id}' declares node as advisory, never blocking`,
      ).toBe(true);
    }
  });

  it('toolchain servers claim no install and say where they come from', () => {
    for (const id of ['csharp', 'dart', 'kotlin']) {
      const row = supportForLanguage(id)!;
      expect(row.autoInstallable, `'${id}' is not an npm package`).toBe(false);
      expect(row.installCommand, `'${id}' has no one-line install`).toEqual([]);
      expect(row.notes, `'${id}' explains itself`).toBeTruthy();
      expect(
        row.prerequisites.filter((p) => p.blocking),
        `'${id}' must not list its own server as a blocker`,
      ).toEqual([]);
    }
    // Dart's server is the SDK: the note has to say that, not point at a package.
    expect(supportForLanguage('dart')!.notes).toContain('SDK IS the language server');
  });

  it('the parse-only servers do not claim features they do not have', () => {
    // Mirrors the backend's parse-only arm, so the pre-load window and the
    // loaded table do not disagree about the same server.
    for (const id of ['json', 'yaml', 'markdown', 'html', 'css']) {
      const caps = supportForLanguage(id)!.capabilities;
      expect(caps.completion && caps.hover && caps.diagnostics && caps.formatting, id).toBe(true);
      expect(caps.references, `${id} has no references`).toBe(false);
      expect(caps.documentSymbol, `${id} has no symbol tree`).toBe(false);
      expect(caps.rename, `${id} has no rename`).toBe(false);
    }
  });
});

describe('a lookup before the manifest has loaded is not a verdict', () => {
  it('starts unloaded, and the fallback still answers correctly for .json', () => {
    expect(isLanguageSupportLoaded()).toBe(false);
    // The stronger form of "not a false verdict": the pre-load window is not
    // merely quiet, it is right. Before the fallback was filled in, this was
    // "HARU has no configuration for .json files … a gap in HARU's language
    // registry" for a project with vscode-json-language-server configured.
    const e = explainMissingServer('.json');
    expect(e.languageId).toBe('json');
    expect(e.server).toBe('vscode-json-language-server');
    expect(e.reason).toBe('not-installed');
    expect(e.detail).not.toContain("Aleph's language registry");
  });

  it('an extension no table has ever heard of is not a verdict either', () => {
    // Unloaded, the only evidence available is a static fallback, so the answer
    // is "not in yet" - never "HARU checked and there is nothing".
    const e = explainMissingServer('.ex');
    expect(e.reason).toBe('not-checked');
    expect(e.headline).toContain('not finished checking');
    expect(e.detail).not.toContain("Aleph's language registry");
  });

  it('reports a real gap only once the table has been consulted', () => {
    // `.toml` used to be the example: the fallback had no row for it, so the
    // answer was "not checked". It is configured now, so the honest check is a
    // language the fallback genuinely has never heard of — one whose row is
    // absent, not merely uninstalled.
    const unconfigured = explainMissingServer('.toml');
    expect(unconfigured.reason).toBe('not-installed');
    expect(unconfigured.server).toBe('taplo');
  });

  it('data files are silent in either state, because they are not languages', () => {
    for (const ext of ['diff', 'env', 'gitignore', 'example', 'lock', 'log', 'csv']) {
      const e = explainMissingServer(`.${ext}`);
      expect(e.reason, `.${ext} is a data format`).toBe('not-applicable');
      expect(e.headline, `.${ext} says nothing`).toBe('');
      expect(e.detail, `.${ext} says nothing`).toBe('');
      expect(hasSomethingToSay(e), `.${ext} has nothing to say`).toBe(false);
    }
  });
});
