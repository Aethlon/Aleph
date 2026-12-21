/**
 * Language support: what *would* serve a file, and what the user has to
 * install for it to actually run.
 *
 * The language registry (`languages.ts`) answers "which server handles .php".
 * It cannot answer "why is nothing happening", because that question is about
 * a binary on disk, not about a map in memory. A missing server is not a
 * failure - it is an uninstalled package - so it is described here in the terms
 * that fix it: the server's name, the exact install command, and the
 * toolchain that command itself depends on.
 *
 * Backed by the `lsp_support_manifest` command so the table lives next to the
 * configs it describes; a static fallback keeps the explanations working when
 * that command is unavailable (web preview, or a build without the command).
 */

import { invoke } from '@tauri-apps/api/core';
import type { LspCapabilities } from './languages';

export interface LspPrerequisite {
  /** Probed with `where`/`which`; a bare binary name, never a path. */
  binary: string;
  /** Plain sentence naming what is missing and where to get it. */
  detail: string;
  /**
   * True when the install command genuinely cannot proceed without this binary.
   *
   * Only blocking prerequisites earn the "could not install X, because Y was not
   * found" notification. `go` blocks `go install gopls@latest`; `node` does not
   * block anything, because npm already refuses to run without it and the
   * install line begins with `npm`. Treating both alike would claim HARU
   * attempted an install it never made.
   */
  blocking: boolean;
}

export interface LanguageSupport {
  /**
   * The key of this table. One row per value, from the backend's
   * `language_support_manifest` and from the static fallback below.
   *
   * Nothing in the wire shape can enforce that, so it is stated here and
   * asserted on both sides: `manifest_has_exactly_one_row_per_language` in
   * `backend/src/lsp_support.rs`, and `one row per language` in
   * `__tests__/serverRowDuplication.test.tsx`. A second row for a value is
   * never a second explanation to pick from — `byLanguageId` overwrites the
   * first — so it is a silent loss on the lookup side and a double-printed row
   * on the listing side.
   */
  languageId: string;
  label: string;
  fileExtensions: string[];
  /** The command HARU spawns. '' means HARU has no config for this language. */
  command: string;
  args: string[];
  /** Copy-pasteable as-is: ['npm', 'install', '-g', 'intelephense']. */
  installCommand: string[];
  /** The binary `installCommand` is expected to put on PATH. */
  installBinary: string;
  /** True when `lsp_install_server` can run the install for the user. */
  autoInstallable: boolean;
  prerequisites: LspPrerequisite[];
  capabilities: Required<LspCapabilities>;
  /** A caveat worth surfacing: deprecated invocation, heavier alternative. */
  notes: string | null;
  /** True when the config comes from the shipped `default_lsp_configs`. */
  builtin: boolean;
}

/**
 * Wire shape of the `lsp_support_manifest` command.
 *
 * **camelCase**, because `LanguageSupport` is `#[serde(rename_all = "camelCase")]`
 * (`backend/src/lsp_support.rs`). This interface once declared snake_case fields
 * that the command has never emitted, and every row therefore failed the
 * `if (!entry.languageId) continue` guard in `normalize` and was dropped — the
 * manifest command succeeded, returned its 24 rows, and changed nothing. The
 * static fallback was the only table in play for the whole session, which is how
 * a project with `vscode-json-language-server` configured got told "HARU has no
 * configuration for .json files … a gap in HARU's language registry".
 *
 * `snake_case` is still accepted (see `readField`) so a backend built without
 * the rename attribute degrades to "the table is thinner" rather than to "the
 * table is empty" — the exact failure this comment describes.
 */
interface RawLanguageSupport {
  languageId: string;
  label: string;
  fileExtensions: string[];
  command: string;
  args: string[];
  installCommand: string[];
  installBinary: string;
  autoInstallable: boolean;
  prerequisites: { binary: string; detail: string; blocking: boolean }[];
  capabilities: Partial<Required<LspCapabilities>>;
  notes: string | null;
  builtin: boolean;
}

/** The two casings a manifest field can arrive in, and nothing else. */
function readField(row: Record<string, unknown>, field: string): unknown {
  const camel = row[field];
  if (camel !== undefined) return camel;
  return row[field.replace(/[A-Z]/g, (c) => `_${c.toLowerCase()}`)];
}

function readString(row: Record<string, unknown>, field: string, fallback = ''): string {
  const value = readField(row, field);
  return typeof value === 'string' ? value : fallback;
}

function readStringArray(row: Record<string, unknown>, field: string): string[] {
  const value = readField(row, field);
  return Array.isArray(value) ? value.filter((v): v is string => typeof v === 'string') : [];
}

/** Advisory: npm refuses to run without Node itself, and every affected install
 *  line already begins with `npm`, so this never warrants its own notification. */
const NODE_PREREQ: LspPrerequisite = {
  binary: 'node',
  detail: 'this language server is a Node.js program - install Node.js 20 or newer first (https://nodejs.org)',
  blocking: false,
};

/** Blocking: `gem install solargraph` cannot run without Ruby. */
const RUBY_PREREQ: LspPrerequisite = {
  binary: 'ruby',
  detail: 'solargraph is a gem - install Ruby first (https://ruby-lang.org)',
  blocking: true,
};

/** Blocking: `go install gopls@latest` cannot run without Go. */
const GO_PREREQ: LspPrerequisite = {
  binary: 'go',
  detail: 'the Go toolchain must be installed first - gopls is built from Go source (https://go.dev/dl/)',
  blocking: true,
};

/** Blocking: `rustup component add rust-analyzer` needs an existing Rust. */
const RUST_PREREQ: LspPrerequisite = {
  binary: 'cargo',
  detail: 'only needed to build Rust projects, not to run rust-analyzer - Aleph installs a standalone managed copy under ~/.haru/lsp/ and needs no toolchain',
  blocking: false,
};

/** Blocking: eclipse.jdt.ls is a Java application and needs a JVM to launch. */
const JDK_PREREQ: LspPrerequisite = {
  binary: 'java',
  detail: 'eclipse.jdt.ls is a Java application - a JDK (17 or newer) must be on PATH first',
  blocking: true,
};

const FULL: Required<LspCapabilities> = {
  completion: true,
  hover: true,
  definition: true,
  references: true,
  documentSymbol: true,
  codeAction: true,
  diagnostics: true,
  formatting: true,
  rename: true,
  signatureHelp: true,
};

const NONE_CAPABILITIES: Required<LspCapabilities> = {
  completion: false,
  hover: false,
  definition: false,
  references: false,
  documentSymbol: false,
  codeAction: false,
  diagnostics: false,
  formatting: false,
  rename: false,
  signatureHelp: false,
};

/**
 * What the "does this file parse" servers actually do.
 *
 * vscode-json / -html / -css / -markdown and yaml-language-server validate,
 * complete, hover and format. They have no symbol tree, no references, no
 * cross-file definition and no code actions, and offering those would be menu
 * items that cannot work. Mirrors the backend's parse-only arm so the fallback
 * table and the manifest do not disagree about the same server.
 */
const PARSE_ONLY_CAPABILITIES: Required<LspCapabilities> = {
  completion: true,
  hover: true,
  definition: false,
  references: false,
  documentSymbol: false,
  codeAction: false,
  diagnostics: true,
  formatting: true,
  rename: false,
  signatureHelp: false,
};

/**
 * The languages `default_lsp_configs()` did not ship, kept in step with
 * `backend/src/lsp_support.rs`. This is the fallback path *and* the fixture the
 * manifest tests assert against, so a divergence shows up as a failing test
 * rather than as a silently missing language.
 *
 * Every command here was checked against that server's own documentation:
 *  — `intelephense --stdio` — official docs list `--stdio` as the transport.
 *  — `solargraph stdio` — transport is a positional subcommand, NOT `--stdio`;
 *    bare `solargraph` opens a TCP socket a stdio client cannot reach.
 *  — `vue-language-server --stdio` — package @vue/language-server, explicit.
 *  — `svelteserver --stdio` — the *package* is svelte-language-server, the
 *    executable it installs is `svelteserver`.
 *  — `bash-language-server start` — `start` selects stdio.
 */
export const EXTRA_LANGUAGE_SUPPORT: LanguageSupport[] = [
  {
    languageId: 'php',
    label: 'PHP',
    fileExtensions: ['php', 'phtml'],
    command: 'intelephense',
    args: ['--stdio'],
    installCommand: ['npm', 'install', '-g', 'intelephense'],
    installBinary: 'intelephense',
    autoInstallable: true,
    prerequisites: [NODE_PREREQ],
    capabilities: {
      completion: true,
      hover: true,
      definition: true,
      references: true,
      documentSymbol: true,
      codeAction: false,
      diagnostics: true,
      formatting: true,
      rename: false,
      signatureHelp: false,
    },
    notes:
      'intelephense implements neither textDocument/rename nor signature help, so those two stay unavailable for PHP instead of failing silently.',
    builtin: false,
  },
  {
    languageId: 'ruby',
    label: 'Ruby',
    fileExtensions: ['rb', 'rake', 'gemspec'],
    command: 'solargraph',
    args: ['stdio'],
    installCommand: ['gem', 'install', 'solargraph'],
    installBinary: 'solargraph',
    autoInstallable: true,
    prerequisites: [RUBY_PREREQ],
    capabilities: {
      completion: true,
      hover: true,
      definition: true,
      references: true,
      documentSymbol: true,
      codeAction: false,
      diagnostics: true,
      formatting: true,
      rename: false,
      signatureHelp: true,
    },
    notes:
      "Shopify's ruby-lsp is the newer server, but it composes its own gem bundle and needs Ruby 3+; solargraph installs with one gem and works on older projects. solargraph's own rename support is still experimental, so it is reported as unsupported.",
    builtin: false,
  },
  {
    languageId: 'vue',
    label: 'Vue',
    fileExtensions: ['vue'],
    command: 'vue-language-server',
    args: ['--stdio'],
    installCommand: ['npm', 'install', '-g', '@vue/language-server'],
    installBinary: 'vue-language-server',
    autoInstallable: true,
    prerequisites: [NODE_PREREQ],
    capabilities: { ...NONE_CAPABILITIES, completion: true, hover: true, definition: true, references: true, documentSymbol: true, codeAction: true, diagnostics: true, formatting: true, rename: true, signatureHelp: true },
    notes: null,
    builtin: false,
  },
  {
    languageId: 'svelte',
    label: 'Svelte',
    fileExtensions: ['svelte'],
    command: 'svelteserver',
    args: ['--stdio'],
    installCommand: ['npm', 'install', '-g', 'svelte-language-server'],
    installBinary: 'svelteserver',
    autoInstallable: true,
    prerequisites: [NODE_PREREQ],
    capabilities: { ...NONE_CAPABILITIES, completion: true, hover: true, definition: true, references: true, documentSymbol: true, codeAction: true, diagnostics: true, formatting: true, rename: true, signatureHelp: true },
    notes: 'The npm package is svelte-language-server; the executable it installs is svelteserver.',
    builtin: false,
  },
  {
    languageId: 'shellscript',
    label: 'Shell scripts',
    fileExtensions: ['sh', 'bash', 'zsh', 'ksh'],
    command: 'bash-language-server',
    args: ['start'],
    installCommand: ['npm', 'install', '-g', 'bash-language-server'],
    installBinary: 'bash-language-server',
    autoInstallable: true,
    prerequisites: [NODE_PREREQ],
    // Deliberately pessimistic: bash-language-server's diagnostics come from
    // shellcheck and its formatting from shfmt, neither of which is guaranteed
    // to be installed. Claiming them would be a promise the server cannot keep.
    capabilities: {
      completion: true,
      hover: true,
      definition: true,
      references: true,
      documentSymbol: true,
      codeAction: true,
      diagnostics: false,
      formatting: false,
      rename: true,
      signatureHelp: false,
    },
    notes:
      'Diagnostics come from shellcheck and formatting from shfmt - install those alongside the language server to get them. They are not reported as capabilities because Aleph cannot promise they are present.',
    builtin: false,
  },
];

/**
 * The shipped languages' install facts.
 *
 * This is the *fallback* — the table in play before `lsp_support_manifest`
 * resolves, and the whole table in a build without that command. It used to
 * carry only the eight compiled languages, so the pre-load window answered
 * "HARU has no configuration for .json files" about a language HARU does have
 * a Microsoft server configured for. Every extension in
 * `default_lsp_configs()` is now here, so the pre-load window is *correct*
 * rather than merely quiet.
 *
 * Two rules keep it from rotting into a second authority:
 *  — the `fileExtensions` of every entry are asserted against
 *    `backend/src/lsp/mod.rs` in `__tests__/catalogueDrift.test.ts`, so adding
 *    a server to `default_lsp_configs()` without adding it here fails a test;
 *  — the `command`/`args`/`installCommand` of every entry are the same strings
 *    `lsp_support.rs` emits, so the two tables produce identical sentences.
 *
 * The manifest is authoritative whenever it loads; this is what is known before
 * it does, and it is not a place to record preferences.
 */
const FALLBACK_BUILTIN: LanguageSupport[] = [
  {
    languageId: 'typescript',
    label: 'TypeScript',
    fileExtensions: ['ts', 'tsx'],
    command: 'typescript-language-server',
    args: ['--stdio'],
    installCommand: ['npm', 'install', '-g', 'typescript@5.9.3', 'typescript-language-server'],
    installBinary: 'typescript-language-server',
    autoInstallable: true,
    prerequisites: [NODE_PREREQ],
    capabilities: FULL,
    notes: 'typescript-language-server drives tsserver itself, but it does not bundle TypeScript. Aleph pins typescript@5.9.3 because the 7.x npm package no longer ships lib/tsserver.js.',
    builtin: true,
  },
  {
    languageId: 'javascript',
    label: 'JavaScript',
    fileExtensions: ['js', 'jsx', 'mjs', 'cjs'],
    command: 'typescript-language-server',
    args: ['--stdio'],
    installCommand: ['npm', 'install', '-g', 'typescript@5.9.3', 'typescript-language-server'],
    installBinary: 'typescript-language-server',
    autoInstallable: true,
    prerequisites: [NODE_PREREQ],
    capabilities: FULL,
    notes: 'typescript-language-server drives tsserver itself, but it does not bundle TypeScript. Aleph pins typescript@5.9.3 because the 7.x npm package no longer ships lib/tsserver.js.',
    builtin: true,
  },
  {
    languageId: 'python',
    label: 'Python',
    fileExtensions: ['py'],
    command: 'pyright-langserver',
    args: ['--stdio'],
    installCommand: ['npm', 'install', '-g', 'pyright'],
    installBinary: 'pyright-langserver',
    autoInstallable: true,
    prerequisites: [NODE_PREREQ],
    capabilities: FULL,
    notes:
      "pyright ships as an npm package and needs only Node.js - no Python virtualenv. For linting and formatting install ruff separately; ruff is a linter and formatter, not a language server, so Aleph does not spawn it as one.",
    builtin: true,
  },
  {
    languageId: 'go',
    label: 'Go',
    fileExtensions: ['go'],
    command: 'gopls',
    args: [],
    installCommand: ['go', 'install', 'golang.org/x/tools/gopls@latest'],
    installBinary: 'gopls',
    autoInstallable: true,
    prerequisites: [GO_PREREQ],

    capabilities: FULL,
    notes: null,
    builtin: true,
  },
  {
    languageId: 'rust',
    label: 'Rust',
    fileExtensions: ['rs'],
    command: 'rust-analyzer',
    args: [],
    installCommand: ['rustup', 'component', 'add', 'rust-analyzer'],
    installBinary: 'rust-analyzer',
    autoInstallable: true,
    prerequisites: [RUST_PREREQ],

    capabilities: FULL,
    notes: null,
    builtin: true,
  },
  {
    languageId: 'java',
    label: 'Java',
    fileExtensions: ['java'],
    command: 'jdtls',
    args: [],
    // jdtls has no package-manager install: it is a released tarball whose
    // bin/ goes on PATH. `autoInstallable: false` is the honest answer, and the
    // UI says so rather than showing a button that cannot work.
    installCommand: [],
    installBinary: 'jdtls',
    autoInstallable: false,
    prerequisites: [JDK_PREREQ],

    capabilities: FULL,
    notes: 'eclipse.jdt.ls has no package-manager install - download a release and put its bin/ on PATH (https://github.com/eclipse-jdtls/eclipse.jdt.ls/releases).',
    builtin: true,
  },
  {
    languageId: 'c',
    label: 'C',
    fileExtensions: ['c', 'h'],
    command: 'clangd',
    args: [],
    installCommand: [],
    installBinary: 'clangd',
    autoInstallable: false,
    prerequisites: [
      // Advisory, not blocking: clangd IS the server, so this is the install
      // itself, not a toolchain that blocks it.
      {
        binary: 'clangd',
        detail:
          'clangd ships with LLVM - Windows: winget install LLVM.LLVM, macOS: brew install llvm, Debian/Ubuntu: apt install clangd',
        blocking: false,
      },
    ],
    capabilities: { ...FULL, documentSymbol: false, codeAction: false },
    notes: 'clangd analyses a real compilation database, so a C toolchain and compile_commands.json are what make it useful.',
    builtin: true,
  },
  {
    languageId: 'cpp',
    label: 'C++',
    fileExtensions: ['cpp', 'hpp', 'cc', 'cxx'],
    command: 'clangd',
    args: [],
    installCommand: [],
    installBinary: 'clangd',
    autoInstallable: false,
    prerequisites: [
      // Advisory, not blocking: clangd IS the server, so this is the install
      // itself, not a toolchain that blocks it.
      {
        binary: 'clangd',
        detail:
          'clangd ships with LLVM - Windows: winget install LLVM.LLVM, macOS: brew install llvm, Debian/Ubuntu: apt install clangd',
        blocking: false,
      },
    ],
    capabilities: { ...FULL, documentSymbol: false, codeAction: false },
    notes: 'clangd analyses a real compilation database, so a C++ toolchain and compile_commands.json are what make it useful.',
    builtin: true,
  },

  // -- The data-format and config servers --------------------------------------
  //
  // All of these are `default_lsp_configs()` entries, so all of them belong
  // here. The install packages were each checked against the npm registry
  // rather than copied from a blog post; where the only publisher of a binary
  // is the umbrella package, the umbrella package is what the line says.

  {
    languageId: 'json',
    label: 'JSON (Microsoft)',
    fileExtensions: ['json', 'jsonc'],
    command: 'vscode-json-language-server',
    args: ['--stdio'],
    // The umbrella package, not `vscode-json-language-server`: that one does
    // exist and does install the matching binary, but it is not what
    // `lsp_install_server` runs, and a copy-paste line that differs from the
    // button above it is two sources of truth. See the note.
    installCommand: ['npm', 'install', '-g', 'vscode-langservers-extracted'],
    installBinary: 'vscode-json-language-server',
    autoInstallable: true,
    prerequisites: [NODE_PREREQ],
    capabilities: PARSE_ONLY_CAPABILITIES,
    notes:
      'vscode-json-language-server validates, completes, hovers and formats JSON; it has no symbol tree, no references and no cross-file go-to-definition, so those stay unavailable. The vscode-langservers-extracted package installs the same server as vscode-json-language-server (hyphenated), which is not the command Aleph spawns.',
    builtin: true,
  },
  {
    languageId: 'yaml',
    label: 'YAML',
    fileExtensions: ['yaml', 'yml'],
    command: 'yaml-language-server',
    args: ['--stdio'],
    installCommand: ['npm', 'install', '-g', 'yaml-language-server'],
    installBinary: 'yaml-language-server',
    autoInstallable: true,
    prerequisites: [NODE_PREREQ],
    capabilities: PARSE_ONLY_CAPABILITIES,
    notes:
      'The npm package and the executable it installs are both yaml-language-server. The server is schema-aware when a JSON schema is reachable, so completion improves in a project that declares one.',
    builtin: true,
  },
  {
    languageId: 'toml',
    label: 'TOML',
    fileExtensions: ['toml'],
    command: 'taplo',
    // Taplo's language server is not part of the npm build; its stdio
    // transport is the explicit `stdio` subcommand.
    args: ['lsp', 'stdio'],
    // `@taplo/cli` is the formatter only. Telling the user to install it would
    // reproduce the silent-exit failure this row used to cause.
    installCommand: [],
    installBinary: 'taplo',
    autoInstallable: false,
    prerequisites: [],
    capabilities: PARSE_ONLY_CAPABILITIES,
    notes:
      "Taplo's language server is not part of the npm build. Install the standalone taplo binary from https://github.com/tamasfe/taplo/releases and put it on PATH; Aleph runs it as taplo lsp stdio.",
    builtin: true,
  },
  {
    languageId: 'markdown',
    label: 'Markdown (Microsoft)',
    fileExtensions: ['md', 'mdx'],
    command: 'vscode-markdown-language-server',
    args: ['--stdio'],
    // `vscode-markdown-language-server` exists on npm but publishes no bin, so
    // installing it puts nothing on PATH. The umbrella package is the publisher
    // of the binary; see the note.
    installCommand: ['npm', 'install', '-g', 'vscode-langservers-extracted'],
    installBinary: 'vscode-markdown-language-server',
    autoInstallable: true,
    prerequisites: [NODE_PREREQ],
    capabilities: PARSE_ONLY_CAPABILITIES,
    notes:
      'The vscode-langservers-extracted package installs this server as vscode-markdown-language-server (hyphenated). Aleph spawns vscode-markdown-language-server, so on some installs the binary is present under a different name than the one Aleph looks for.',
    builtin: true,
  },
  {
    languageId: 'html',
    label: 'HTML (Microsoft)',
    fileExtensions: ['html', 'htm'],
    command: 'vscode-html-language-server',
    args: ['--stdio'],
    installCommand: ['npm', 'install', '-g', 'vscode-langservers-extracted'],
    installBinary: 'vscode-html-language-server',
    autoInstallable: true,
    prerequisites: [NODE_PREREQ],
    capabilities: PARSE_ONLY_CAPABILITIES,
    notes:
      'No package named vscode-html-language-server exists on npm; vscode-langservers-extracted is what publishes this server, as vscode-html-language-server. The same naming caveat as the Markdown server applies.',
    builtin: true,
  },
  {
    languageId: 'css',
    label: 'CSS (Microsoft)',
    fileExtensions: ['css', 'scss', 'less'],
    command: 'vscode-css-language-server',
    args: ['--stdio'],
    installCommand: ['npm', 'install', '-g', 'vscode-langservers-extracted'],
    installBinary: 'vscode-css-language-server',
    autoInstallable: true,
    prerequisites: [NODE_PREREQ],
    capabilities: PARSE_ONLY_CAPABILITIES,
    notes:
      'One server covers .css, .scss and .less. It ships as vscode-css-language-server inside vscode-langservers-extracted; there is no usable vscode-css-language-server package of its own.',
    builtin: true,
  },
  {
    languageId: 'eslint',
    label: 'ESLint (Microsoft)',
    fileExtensions: ['eslintrc', 'eslintignore'],
    command: 'vscode-eslint-language-server',
    args: ['--stdio'],
    installCommand: ['npm', 'install', '-g', 'vscode-langservers-extracted'],
    installBinary: 'vscode-eslint-language-server',
    autoInstallable: true,
    prerequisites: [NODE_PREREQ],
    capabilities: FULL,
    notes:
      'This server analyses ESLint configuration files, not JavaScript - plain .js and .ts are served by typescript-language-server. It needs eslint and the plugins a project declares to be resolvable from that project.',
    builtin: true,
  },
  {
    languageId: 'sql',
    label: 'SQL',
    fileExtensions: ['sql'],
    command: 'sql-language-server',
    args: ['up', '--method', 'stdio'],
    installCommand: ['npm', 'install', '-g', 'sql-language-server'],
    installBinary: 'sql-language-server',
    autoInstallable: true,
    prerequisites: [NODE_PREREQ],
    capabilities: FULL,
    notes:
      'Microsoft publishes sql-language-server as an npm package, so it installs from npm like the other JavaScript-delivered servers. It analyses SQL text only - Aleph does not connect it to a live database, so there is no schema-aware completion until the project provides one.',
    builtin: true,
  },

  // -- Servers that are their own language's toolchain ------------------------
  //
  // `autoInstallable: false` and no prerequisites, because there is no
  // prerequisite to name: the server IS the toolchain. Naming `dart` or
  // `OmniSharp` as a prerequisite would be reporting the server as its own
  // blocker, and the copy is in `notes` where it can be read once.

  {
    languageId: 'csharp',
    label: 'C#',
    fileExtensions: ['cs'],
    command: 'OmniSharp',
    args: ['-lsp'],
    installCommand: [],
    installBinary: 'OmniSharp',
    autoInstallable: false,
    prerequisites: [],
    capabilities: FULL,
    notes:
      'OmniSharp is a released binary, not a package - download omnisharp-win-x64 / omnisharp-linux-x64 / omnisharp-osx from https://github.com/OmniSharp/omnisharp-roslyn/releases and put OmniSharp on PATH. It needs the .NET SDK, or msbuild on Windows, to load a project.',
    builtin: true,
  },
  {
    languageId: 'dart',
    label: 'Dart/Flutter',
    fileExtensions: ['dart'],
    command: 'dart',
    args: ['language-server', '--protocol', 'stdio'],
    installCommand: [],
    installBinary: 'dart',
    autoInstallable: false,
    prerequisites: [],
    capabilities: FULL,
    notes:
      'The Dart SDK IS the language server - there is nothing separate to install, and `dart language-server` is a subcommand of the SDK binary. Get the SDK from https://dart.dev/get-dart (or install Flutter, which bundles it). Analysis needs a package_config.json, so it works on a project, not on a loose file.',
    builtin: true,
  },
  {
    languageId: 'kotlin',
    label: 'Kotlin',
    fileExtensions: ['kt', 'kts'],
    command: 'kotlin-language-server',
    args: [],
    installCommand: [],
    installBinary: 'kotlin-language-server',
    autoInstallable: false,
    prerequisites: [],
    capabilities: FULL,
    notes:
      'Download the kotlin-language-server release from https://github.com/fwcd/kotlin-language-server/releases and put the binary on PATH. It is a self-contained launcher and needs a JDK, but it is not a package-manager install, so Aleph cannot offer a button for it.',
    builtin: true,
  },
  {
    languageId: 'powershell',
    label: 'PowerShell (Microsoft)',
    fileExtensions: ['ps1', 'psm1', 'psd1'],
    command: 'pwsh',
    args: [
      '-NoLogo',
      '-NoProfile',
      '-NonInteractive',
      '-Command',
      'PowerShellEditorServices/Start-EditorServices.ps1 -Stdio',
    ],
    installCommand: [],
    installBinary: 'pwsh',
    autoInstallable: false,
    prerequisites: [
      // Blocking, and not an install: the server is a PowerShell *module*, so
      // there is no PowerShell 7 to speak of until pwsh itself is on PATH.
      {
        binary: 'pwsh',
        detail:
          'the PowerShell language server is a PowerShell module - install PowerShell 7 (https://aka.ms/powershell) and the PowerShellEditorServices module',
        blocking: true,
      },
    ],
    capabilities: FULL,
    notes:
      'Aleph runs PowerShellEditorServices inside pwsh, so it needs PowerShell 7 and that module. The easiest way to get both is the VS Code PowerShell extension (ms-vscode.PowerShell), which vendors the module, or Install-Module PowerShellEditorServices from the PowerShell Gallery.',
    builtin: true,
  },
];

function normalize(raw: RawLanguageSupport): LanguageSupport {
  const row = raw as unknown as Record<string, unknown>;
  const rawPrereqs = readField(row, 'prerequisites');
  return {
    languageId: readString(row, 'languageId'),
    label: readString(row, 'label'),
    fileExtensions: readStringArray(row, 'fileExtensions'),
    command: readString(row, 'command'),
    args: readStringArray(row, 'args'),
    installCommand: readStringArray(row, 'installCommand'),
    installBinary: readString(row, 'installBinary'),
    autoInstallable: readField(row, 'autoInstallable') === true,
    prerequisites: Array.isArray(rawPrereqs)
      ? rawPrereqs
          .filter((p): p is Record<string, unknown> => !!p && typeof p === 'object')
          .filter((p) => typeof readString(p, 'binary') === 'string' && readString(p, 'binary').length > 0)
          .map((p) => ({ binary: readString(p, 'binary'), detail: readString(p, 'detail'), blocking: p.blocking === true }))
      : [],
    capabilities: { ...NONE_CAPABILITIES, ...((readField(row, 'capabilities') as Partial<Required<LspCapabilities>>) ?? {}) },
    notes: typeof readField(row, 'notes') === 'string' ? (readField(row, 'notes') as string) : null,
    builtin: readField(row, 'builtin') === true,
  };
}

/**
 * Manifest ? lookup tables. Seeded with the static fallback so an explanation
 * is available before the command resolves and if it never does.
 */
const byLanguageId = new Map<string, LanguageSupport>();
const byExtension = new Map<string, LanguageSupport>();

/**
 * Whether the authoritative table has been consulted.
 *
 * `false` means the lookup tables are still only the static fallback, so "no row
 * for `.json`" is evidence about the *fallback*, not about HARU. `explainMissingServer`
 * reads this to refuse to call that a registry gap.
 *
 * Set by `loadLanguageSupport` on a load that actually applied rows, cleared by
 * `resetLanguageSupport`. A command that succeeds but yields nothing usable
 * leaves it `false` on purpose: the command returning is not the same as the
 * table having been read, and treating them as the same is what let a
 * manifest that contributed zero rows pass for a loaded one.
 */
let manifestLoaded = false;

function index(entry: LanguageSupport): void {
  byLanguageId.set(entry.languageId, entry);
  for (const ext of entry.fileExtensions) byExtension.set(ext.toLowerCase(), entry);
}

/** Resets to the built-in fallback table. Exported for tests. */
export function resetLanguageSupport(): void {
  manifestLoaded = false;
  byLanguageId.clear();
  byExtension.clear();
  for (const entry of [...FALLBACK_BUILTIN, ...EXTRA_LANGUAGE_SUPPORT]) index(entry);
}

resetLanguageSupport();

/**
 * True once the backend's `lsp_support_manifest` has been read into the tables.
 *
 * False during the pre-load window, in a web preview, and in any build without
 * the command. Callers that are about to make a claim about what HARU does or
 * does not support must check this first.
 */
export function isLanguageSupportLoaded(): boolean {
  return manifestLoaded;
}

/**
 * Merge a manifest from the backend into the tables (replacing by language id).
 *
 * A payload that yielded at least one usable row means the table is now the
 * backend's, so `isLanguageSupportLoaded` flips here rather than only in
 * `loadLanguageSupport` — "the manifest has been applied" is the fact, whichever
 * entry point applied it. A payload that yielded none leaves the flag alone: a
 * table nobody could read is not a consulted one.
 */
export function applyLanguageSupportManifest(rows: unknown): LanguageSupport[] {
  if (!Array.isArray(rows)) return [];
  const parsed: LanguageSupport[] = [];
  for (const raw of rows) {
    if (!raw || typeof raw !== 'object') continue;
    const entry = normalize(raw as RawLanguageSupport);
    if (!entry.languageId) continue;
    parsed.push(entry);
    index(entry);
  }
  if (parsed.length > 0) manifestLoaded = true;
  return parsed;
}

/**
 * Load the manifest. Resolves to `true` only when rows were actually applied.
 *
 * A caller can therefore treat `true` as "the table is the backend's" and
 * `false` as "the table is still the static fallback", which is the only
 * distinction that matters when the next question is "does HARU have a server
 * for this file?".
 */
export async function loadLanguageSupport(): Promise<boolean> {
  try {
    const rows = await invoke<unknown>('lsp_support_manifest');
    const applied = applyLanguageSupportManifest(rows);
    manifestLoaded = applied.length > 0;
    return manifestLoaded;
  } catch {
    // The fallback table is already indexed, so the UI still has rows to show; a
    // failed load degrades to "thinner explanations", never to silence, and
    // never to a confident claim that the language does not exist.
    manifestLoaded = false;
    return false;
  }
}

/** The extra `LspServerConfig`s the backend ships beyond `default_lsp_configs`. */
export async function fetchExtraLspConfigs(): Promise<
  { language_id: string; command: string; args: string[]; file_extensions: string[] }[] | null
> {
  try {
    const rows = await invoke<unknown>('lsp_extra_configs');
    return Array.isArray(rows) ? (rows as { language_id: string; command: string; args: string[]; file_extensions: string[] }[]) : null;
  } catch {
    return null;
  }
}

/** Support row for a language id, or undefined when HARU has no config for it. */
export function supportForLanguage(languageId: string): LanguageSupport | undefined {
  return byLanguageId.get(languageId);
}

/** Support row for a file extension, or undefined for a language HARU doesn't know. */
export function supportForExtension(ext: string): LanguageSupport | undefined {
  const clean = ext.replace(/^\./, '').toLowerCase();
  return byExtension.get(clean) || undefined;
}

/** Every known row, for the settings-style list. */
export function allLanguageSupport(): LanguageSupport[] {
  return [...byLanguageId.values()];
}

// -- Files that are not languages ---------------------------------------------
//
// A diff, a lockfile, a .env and a .gitignore have no language-server ecosystem.
// Completion and hovers are meaningless for them, and there is nothing a user
// could install that would change that. They used to be reported as gaps in
// HARU's language registry — eight lines of confident nonsense under one
// project's context strip, naming extensions HARU was never expected to serve.
//
// Deliberately narrow. `.toml`, `.bat`, `.properties` and `.gradle` are real
// languages with real server ecosystems (taplo, pylsp / powershell, a Java or
// .NET language server, gradle-language-server) that HARU simply does not ship,
// and a user who wants one deserves to be told so. Silence is for files, not
// for gaps.

const DATA_FILE_EXTENSIONS = new Set([
  // Patches and generated text.
  'diff', 'patch', 'log',
  // Lockfiles and machine-local config.
  'lock', 'env',
  // Tabular data, plain prose.
  'csv', 'tsv', 'txt', 'text',
  // Repo metadata, named by a leading dot and therefore reported as the
  // extension itself: `.gitignore` ? `gitignore`.
  'gitignore', 'gitattributes', 'gitmodules', 'gitkeep',
  'dockerignore', 'npmignore', 'prettierignore', 'editorconfig',
  // A suffix on a sample file rather than a format: `compose.example`.
  'example', 'sample', 'template',
]);

/** True for an extension whose files are data, not a language with a server. */
export function isDataFileExtension(ext: string): boolean {
  return DATA_FILE_EXTENSIONS.has(ext.replace(/^\./, '').toLowerCase());
}

// -- Prerequisite probing ---------------------------------------------------
//
// `prerequisites` is a *catalogue*: it records what each server would need, not
// what this machine has. Reading `blocking: true` as proof of absence is what
// made HARU tell a user with a working JDK 17 and a working rustup that `java`
// and `cargo` were not installed — and then send them to rustup.rs to install
// what they had already installed. So the claim is now checked against the real
// PATH, and a satisfied prerequisite is not reported at all.

/** One prerequisite's answer from `lsp_probe_binaries`. */
export interface PrerequisiteProbe {
  binary: string;
  found: boolean;
  path: string;
  /** What `--version` printed, when it cooperated. '' is honest, not missing. */
  version: string;
}

/** Wire shape of the `lsp_probe_binaries` rows (already camelCase). */
interface RawPrerequisiteProbe {
  binary?: unknown;
  found?: unknown;
  path?: unknown;
  version?: unknown;
}

const probeByBinary = new Map<string, PrerequisiteProbe>();

/**
 * What a bare command name is allowed to contain.
 *
 * Mirrors `valid_binary_token` (`lsp/registry.rs`) and `which`
 * (`lsp/managed/node.rs`): letters, digits and `._+-`, plus the path separators a
 * pinned binary may carry. A name with anything else in it is not a binary, it
 * is a shell expression shaped like one, so it is dropped here rather than
 * handed to `where.exe` only to come back `found: false` — and, more to the
 * point, rather than being remembered as a checked prerequisite.
 */
const PLAIN_BINARY_NAME = /^[A-Za-z0-9._+\-/\\:]+$/;

/** Every prerequisite binary the catalogue knows about, deduped and sorted. */
export function prerequisiteBinaries(): string[] {
  const names = new Set<string>();
  for (const entry of allLanguageSupport()) {
    for (const p of entry.prerequisites) {
      const name = typeof p.binary === 'string' ? p.binary.trim() : '';
      if (name) names.add(name);
    }
  }
  return [...names].sort();
}

/**
 * Merge a probe payload into the cache and return what was understood.
 *
 * Wire-shape tolerant on purpose, like `applyLanguageSupportManifest`: a row
 * without a binary name is dropped rather than stored under `undefined`, because
 * an entry nobody can key by is an entry the explanations cannot consult.
 */
export function applyPrerequisiteProbes(rows: unknown): PrerequisiteProbe[] {
  if (!Array.isArray(rows)) return [];
  const parsed: PrerequisiteProbe[] = [];
  for (const raw of rows) {
    if (!raw || typeof raw !== 'object') continue;
    const rec = raw as RawPrerequisiteProbe;
    const binary = typeof rec.binary === 'string' ? rec.binary.trim() : '';
    if (!binary) continue;
    const probe: PrerequisiteProbe = {
      binary,
      found: rec.found === true,
      path: typeof rec.path === 'string' ? rec.path : '',
      version: typeof rec.version === 'string' ? rec.version : '',
    };
    probeByBinary.set(binary, probe);
    parsed.push(probe);
  }
  return parsed;
}

/** One binary's last probe result, or undefined when it was never probed. */
export function prerequisiteProbe(binary: string): PrerequisiteProbe | undefined {
  return probeByBinary.get(binary);
}

/** The whole cache, for a surface that renders every prerequisite at once. */
export function prerequisiteProbes(): ReadonlyMap<string, PrerequisiteProbe> {
  return probeByBinary;
}

/**
 * Binaries a probe actually found on PATH.
 *
 * Empty when nothing has been probed, and an empty set means "no evidence" — not
 * "nothing is installed". Callers pass it to `explainMissingServer`, which
 * defaults to exactly this, so an unprobed catalogue keeps behaving the way it
 * always did rather than silently claiming everything is missing.
 */
export function satisfiedPrerequisites(): ReadonlySet<string> {
  const out = new Set<string>();
  for (const [binary, probe] of probeByBinary) {
    if (probe.found) out.add(binary);
  }
  return out;
}

/** Forget every probe. Only for teardown and tests. */
export function resetPrerequisiteProbes(): void {
  probeByBinary.clear();
}

/**
 * Probe the catalogue's prerequisite binaries against the real PATH.
 *
 * Never rejects and never returns fewer answers than it asked for on the success
 * path: an unavailable command, an empty catalogue, a name that is not a binary
 * name, and a malformed payload all resolve to whatever is already cached. The
 * refusal to throw is the same as everywhere else in this file — "could not ask"
 * and "nothing there" both leave the catalogue claims standing, which is
 * strictly less precise than a probe and never a new falsehood.
 */
export async function refreshPrerequisiteProbes(
  binaries?: readonly string[],
): Promise<ReadonlySet<string>> {
  const names = (binaries ?? prerequisiteBinaries())
    .map((b) => (typeof b === 'string' ? b.trim() : ''))
    .filter((b) => b.length > 0 && PLAIN_BINARY_NAME.test(b));
  if (names.length === 0) return satisfiedPrerequisites();
  try {
    applyPrerequisiteProbes(await invoke<unknown>('lsp_probe_binaries', { binaries: names }));
  } catch {
    // A build without the command, a web preview with no bridge, or a backend
    // that has not finished starting. The cache keeps whatever it already knew.
  }
  return satisfiedPrerequisites();
}

/**
 * Intersect the declared capabilities with what the server actually advertised
 * in its `initialize` reply.
 *
 * The declaration is a ceiling and the wire is the truth, so the answer is the
 * smaller of the two: a feature is offered only when HARU declared it *and* the
 * server confirmed it. Anything the server did not mention is not claimed.
 */
export function effectiveCapabilities(
  declared: Required<LspCapabilities> | undefined,
  advertised: Record<string, unknown> | undefined,
): Required<LspCapabilities> {
  const out = { ...(declared ?? NONE_CAPABILITIES) };
  if (!advertised) return out;
  const has = (key: string): boolean => {
    const v = advertised[key];
    return v !== undefined && v !== null && v !== false;
  };
  // LSP capability keys: the object form and the flat `true` form both appear.
  const td = (advertised.textDocument ?? {}) as Record<string, unknown>;
  const check = (field: keyof Required<LspCapabilities>, wireKey: string): void => {
    if (!out[field]) return;
    const wire = td[wireKey];
    if (wire === undefined) return; // absent = unsupported (LSP 3.17)
    out[field] = has(wireKey) || wire === true || typeof wire === 'object';
  };
  check('completion', 'completionProvider');
  check('hover', 'hoverProvider');
  check('definition', 'definitionProvider');
  check('references', 'referencesProvider');
  check('documentSymbol', 'documentSymbolProvider');
  check('codeAction', 'codeActionProvider');
  check('diagnostics', 'diagnosticProvider');
  check('rename', 'renameProvider');
  check('signatureHelp', 'signatureHelpProvider');
  // Formatting is the one provider LSP spells `textDocument.formatting`, and it
  // has no provider object at all - presence of the key is the signal.
  if (out.formatting && advertised.documentFormattingProvider === undefined) {
    out.formatting = false;
  }
  return out;
}

/** Names of the capabilities a language will not provide, for honest tooltips. */
export function unavailableCapabilities(caps: Required<LspCapabilities>): string[] {
  const names: [keyof Required<LspCapabilities>, string][] = [
    ['completion', 'completion'],
    ['hover', 'hover'],
    ['definition', 'go to definition'],
    ['references', 'find references'],
    ['documentSymbol', 'outline'],
    ['codeAction', 'quick fixes'],
    ['diagnostics', 'diagnostics'],
    ['formatting', 'format on save'],
    ['rename', 'rename'],
    ['signatureHelp', 'parameter hints'],
  ];
  return names.filter(([key]) => !caps[key]).map(([, label]) => label);
}
