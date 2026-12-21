/**
 * One row per server, on every surface that lists servers.
 *
 * The report this file reproduces, verbatim from a running build:
 *
 *     7 language servers reported a problem
 *
 *     yaml-language-server (yaml)
 *       yaml-language-server would serve .yaml files but is not installed. Run: …
 *       requires node: found at C:\Program Files\nodejs\node.exe (v24.11.0)
 *       installed: not installed
 *     yaml-language-server (yaml)          ? the same block again
 *     …
 *     toml (toml)
 *
 * Three languages failed and one was unconfigured, so the honest count is 4.
 * The 7 is 3×2+1 because `lspStore.serverStatuses` is keyed on **file
 * extension**: `yaml`/`yml`, `json`/`jsonc` and `md`/`mdx` are one server each
 * and therefore two entries each, and a surface that prints a row per entry
 * prints the same server twice with the same header line, because the header
 * names the *language*.
 *
 * The keying is correct where it is — `stopServer(ext)`, `appendServerLog` and
 * `publishInstall` all address a server by the extension of the file it serves
 * — so the collapse belongs in the model, next to the statuses, and not in the
 * rendering. The two callers that print rows live in `components/lsp/`.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';

vi.mock('monaco-editor', () => ({ editor: { getModels: () => [] } }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn().mockResolvedValue(null) }));
vi.mock('@tauri-apps/api/event', () => ({ listen: () => Promise.resolve(() => {}) }));

const listLspServers = vi.fn();
vi.mock('../../api/lspAdmin', () => ({
  listLspServers: () => listLspServers(),
  saveCustomLspServer: vi.fn().mockResolvedValue({ ok: true, name: '' }),
  removeCustomLspServer: vi.fn().mockResolvedValue({ ok: true, removed: true }),
  setLspEnabled: vi.fn().mockResolvedValue({ ok: true, name: '', enabled: true }),
  checkLspBinary: vi.fn().mockResolvedValue({ found: true, path: '' }),
  lspInstallRecipes: vi.fn().mockResolvedValue([]),
  lspInstallServer: vi.fn().mockResolvedValue('ok'),
  subscribeLspInstallProgress: vi.fn().mockResolvedValue(() => {}),
}));

import LanguageServersTab from '../../../components/settings/tabs/LanguageServersTab';
import { ProjectContextSection } from '../../../components/panels/ProjectContextPanel';
import type { ProjectContextState } from '../../../hooks/useProjectContext';
import { oneStatusPerLanguage, type LspServerStatusLike } from '../statusModel';
import {
  allLanguageSupport,
  applyLanguageSupportManifest,
  resetLanguageSupport,
  resetPrerequisiteProbes,
  type LanguageSupport,
} from '../support';

// -- the fixture from the report ----------------------------------------------

function status(over: Partial<LspServerStatusLike> & { extension: string }): LspServerStatusLike {
  return {
    serverId: '',
    languageId: '',
    running: false,
    status: 'error',
    error: 'program not found',
    ...over,
  };
}

/** One failed start per file extension, exactly as `lspStore` holds them. */
const REPORTED_STATUSES: LspServerStatusLike[] = [
  status({ languageId: 'yaml', extension: 'yaml', error: 'yaml-language-server would serve .yaml files but is not installed.' }),
  status({ languageId: 'yaml', extension: 'yml', error: 'yaml-language-server would serve .yml files but is not installed.' }),
  status({ languageId: 'json', extension: 'json', error: 'vscode-json-language-server would serve .json files but is not installed.' }),
  status({ languageId: 'json', extension: 'jsonc', error: 'vscode-json-language-server would serve .jsonc files but is not installed.' }),
  status({ languageId: 'markdown', extension: 'md', error: 'vscode-markdown-language-server would serve .md files but is not installed.' }),
  status({ languageId: 'markdown', extension: 'mdx', error: 'vscode-markdown-language-server would serve .mdx files but is not installed.' }),
  // No config for .toml at all, so `languageId` is empty and the extension is
  // the only thing it can be recognised by.
  status({ languageId: '', extension: 'toml', error: 'No language server is configured for .toml files.' }),
];

beforeEach(() => {
  resetLanguageSupport();
  resetPrerequisiteProbes();
  listLspServers.mockReset();
  cleanup();
});

afterEach(() => cleanup());

describe('a server list is keyed on the language, not on the file extension', () => {
  it('collapses the 7 reported rows to the 4 languages involved', () => {
    // The count in the report. If this drops, the fixture stopped being the
    // report; if the assertion below is what fails, the duplication is back.
    expect(REPORTED_STATUSES).toHaveLength(7);

    const rows = oneStatusPerLanguage(REPORTED_STATUSES);
    expect(rows).toHaveLength(4);
    expect(rows.map((r) => r.languageId || r.extension)).toEqual(['yaml', 'json', 'markdown', 'toml']);
  });

  it('keeps one entry per language even when every entry is identical', () => {
    // The verbatim-repeat case: two entries that differ only in their
    // `extension`, which the header line never prints.
    const duplicated = [
      status({ languageId: 'yaml', extension: 'yaml' }),
      status({ languageId: 'yaml', extension: 'yaml' }),
    ];
    const rows = oneStatusPerLanguage(duplicated);
    expect(rows).toHaveLength(1);
  });

  it('keeps the entry that has something to report', () => {
    // `publishInstall` synthesises a placeholder per extension before a
    // download is even attempted. Collapsing must not throw away the failure in
    // favour of a quiet sibling, or the report loses the only line that matters.
    const rows = oneStatusPerLanguage([
      status({ languageId: 'yaml', extension: 'yaml', status: 'starting', error: null }),
      status({ languageId: 'yaml', extension: 'yml', status: 'error', error: 'not installed' }),
    ]);
    expect(rows).toHaveLength(1);
    expect(rows[0].error).toBe('not installed');
  });

  it('is order-stable, so rows do not jump around as extensions come and go', () => {
    const forward = oneStatusPerLanguage(REPORTED_STATUSES);
    const reversed = oneStatusPerLanguage([...REPORTED_STATUSES].reverse());
    expect(new Set(reversed.map((r) => r.languageId || r.extension))).toEqual(
      new Set(forward.map((r) => r.languageId || r.extension)),
    );
  });

  it('leaves single-extension languages exactly as they were', () => {
    const single = [status({ languageId: 'rust', extension: 'rs' })];
    expect(oneStatusPerLanguage(single)).toEqual(single);
  });
});

/** A manifest row, in the wire casing `lsp_support_manifest` emits. */
function manifestRow(languageId: string, over: Partial<Record<string, unknown>> = {}) {
  return {
    languageId,
    label: languageId,
    fileExtensions: ['x'],
    command: `${languageId}-language-server`,
    args: ['--stdio'],
    installCommand: ['npm', 'install', '-g', languageId],
    installBinary: `${languageId}-language-server`,
    autoInstallable: true,
    prerequisites: [],
    capabilities: {},
    notes: null,
    builtin: true,
    ...over,
  };
}

describe('the manifest is one row per language, on this side of the wire too', () => {
  /**
   * The frontend half of `manifest_has_exactly_one_row_per_language`.
   *
   * The lookup tables are `Map`s keyed on `languageId`, so a duplicated row
   * cannot produce a duplicated *lookup* — it produces a silently overwritten
   * one. The assertion that matters is therefore on the row count, which is what
   * every "list the servers" surface iterates.
   */
  it('indexes one row per language even when the payload repeats a language', () => {
    const applied = applyLanguageSupportManifest([
      manifestRow('json'),
      manifestRow('yaml'),
      // The same language twice, which a merged pair of config tables can emit.
      manifestRow('json', { label: 'JSON (again)' }),
      manifestRow('markdown'),
      manifestRow('yaml'),
    ]);
    expect(applied).toHaveLength(5);

    const all = allLanguageSupport() as LanguageSupport[];
    const ids = all.map((r) => r.languageId);
    expect(new Set(ids).size).toBe(ids.length);
    expect(ids.filter((id) => id === 'json')).toHaveLength(1);
    expect(ids.filter((id) => id === 'yaml')).toHaveLength(1);
    expect(ids).toContain('markdown');
  });
});

describe('the language servers tab renders one row per server', () => {
  it('renders every server it is given, and no duplicates of one language', async () => {
    // What `lsp_list_servers` sends: `registry::all_configs()` keys the merge on
    // `name`, so a custom server registered for an already-shipped language
    // would arrive as a second row. The tab is a renderer, not a filter, so the
    // invariant asserted here is the contract it is handed.
    listLspServers.mockResolvedValue([
      { name: 'YAML', language_id: 'yaml', command: 'yaml-language-server', args: ['--stdio'], file_extensions: ['yaml', 'yml'], initialization_options: null, enabled: true, builtin: true, running: false, server_id: null, last_error: null, last_error_at: null },
      { name: 'JSON (Microsoft)', language_id: 'json', command: 'vscode-json-language-server', args: ['--stdio'], file_extensions: ['json', 'jsonc'], initialization_options: null, enabled: true, builtin: true, running: false, server_id: null, last_error: null, last_error_at: null },
      { name: 'Markdown (Microsoft)', language_id: 'markdown', command: 'vscode-markdown-language-server', args: ['--stdio'], file_extensions: ['md', 'mdx'], initialization_options: null, enabled: true, builtin: true, running: false, server_id: null, last_error: null, last_error_at: null },
    ]);

    render(<LanguageServersTab />);

    await waitFor(() => expect(screen.getAllByTestId('lsp-server-row')).toHaveLength(3));

    const languages = screen.getAllByTestId('lsp-server-row').map((row) => row.getAttribute('data-language'));
    expect(languages).toEqual(['yaml', 'json', 'markdown']);
    // The multi-extension servers are the ones that would double: `.yaml`+`.yml`
    // and `.json`+`.jsonc` and `.md`+`.mdx` are one server each.
    expect(new Set(languages).size).toBe(languages.length);

    // And the header count is the number of rows, not the number of extensions.
    expect(screen.getByText('3 servers · 0 running')).toBeTruthy();
  });
});

/**
 * The gap: the list could tell you a server was not running and nothing else.
 *
 * `lsp_list_servers` had no field for *why*, so a server whose binary is missing,
 * a rustup proxy that exited before answering `initialize`, and a language
 * nobody has ever opened a file of all rendered as the same idle grey dot. The
 * backend now records the reason (`last_error`) and keeps it after the server
 * entry is evicted — which is why these rows arrive with `running: false` and no
 * `server_id`, exactly the state a crashed server is left in.
 */
describe('a server that failed is visibly failed, with its reason', () => {
  const REASON = "Failed to start LSP 'rust-analyzer': The system cannot find the file specified.";

  beforeEach(() => {
    listLspServers.mockResolvedValue([
      {
        name: 'Rust',
        language_id: 'rust',
        command: 'rust-analyzer',
        args: [],
        file_extensions: ['rs'],
        initialization_options: null,
        enabled: true,
        builtin: true,
        running: false,
        server_id: null,
        last_error: REASON,
        last_error_at: 1_700_000_000_000,
      },
      { name: 'Go', language_id: 'go', command: 'gopls', args: [], file_extensions: ['go'], initialization_options: null, enabled: true, builtin: true, running: false, server_id: null, last_error: null, last_error_at: null },
    ]);
  });

  it('shows the reason on the row that failed, and nowhere else', async () => {
    render(<LanguageServersTab />);
    await waitFor(() => expect(screen.getAllByTestId('lsp-server-row')).toHaveLength(2));

    const rows = screen.getAllByTestId('lsp-server-row');
    const rust = rows.find((row) => row.getAttribute('data-language') === 'rust');
    const go = rows.find((row) => row.getAttribute('data-language') === 'go');

    // The failed server says so in its own state, not just in a colour.
    expect(rust?.getAttribute('data-state')).toBe('failed');
    expect(go?.getAttribute('data-state')).toBe('idle');

    // The reason is on the row, in full — a truncated one is not an explanation.
    expect(screen.getByTestId('lsp-server-failure').textContent).toBe(REASON);
    expect(go?.querySelector('[data-testid="lsp-server-failure"]')).toBeNull();
  });

  it('counts the failures in the header, so the list is not read as healthy', async () => {
    render(<LanguageServersTab />);
    await waitFor(() => expect(screen.getAllByTestId('lsp-server-row')).toHaveLength(2));
    expect(screen.getByText('2 servers · 0 running · 1 failed')).toBeTruthy();
  });

  /**
   * A running server is not reported as broken. `last_error` is a *last* failure
   * and is only cleared when a start succeeds, so a server that came back up after
   * a crash can still have one on record — painting that red would put a live
   * server in the same visual state as one that has never worked.
   */
  it('does not call a running server failed, whatever it did before', async () => {
    listLspServers.mockResolvedValue([
      {
        name: 'Rust',
        language_id: 'rust',
        command: 'rust-analyzer',
        args: [],
        file_extensions: ['rs'],
        initialization_options: null,
        enabled: true,
        builtin: true,
        running: true,
        server_id: 'rust-abc123',
        last_error: REASON,
        last_error_at: 1_700_000_000_000,
      },
    ]);
    render(<LanguageServersTab />);
    await waitFor(() => expect(screen.getAllByTestId('lsp-server-row')).toHaveLength(1));

    const row = screen.getByTestId('lsp-server-row');
    expect(row.getAttribute('data-state')).toBe('running');
    expect(screen.queryByTestId('lsp-server-failure')).toBeNull();
    expect(screen.getByText('1 server · 1 running')).toBeTruthy();
  });
});

/**
 * The fourth Install button, and the last surface that was still keyed on the
 * extension.
 *
 * `useProjectContext` discovers a project's languages by walking the index and
 * keeping one entry per *extension* (`hooks/useProjectContext.ts:80-87`), then
 * starts a server per entry. So a project with `a.yaml` and `b.yml` produces two
 * `unavailable` entries for one server, and a strip that renders a row per entry
 * rendered `yaml-language-server is not installed, so .yaml files…` and then the
 * same sentence about `.yml` — two rows and two Install buttons for one language.
 * Worse, the strip spends its four-row budget (`slice(0, 4)`) on extensions, so a
 * `.ts`/`.tsx` pair could push a genuinely different language out of the list.
 *
 * This is the same extension-vs-language collapse `oneStatusPerLanguage` performs
 * for the status map; the strip has no status map, so it keys off the
 * explanation's own language id.
 */
describe('the project context strip lists one row per language, not per extension', () => {
  function context(servers: ProjectContextState['servers']): ProjectContextState {
    return {
      projectPath: 'C:/proj',
      phase: 'ready',
      error: null,
      indexing: false,
      indexPhase: '',
      files: 42,
      symbols: 10,
      repoContext: 'ready',
      repoError: null,
      servers,
      retry: () => {},
    };
  }

  it('collapses .yaml and .yml to the single yaml server they are', () => {
    render(
      <ProjectContextSection
        context={context([
          { ext: 'yaml', state: 'unavailable' },
          { ext: 'yml', state: 'unavailable' },
        ])}
      />,
    );

    fireEvent.click(screen.getByTitle('Project context'));

    const rows = screen.getAllByTestId('lsp-missing-row');
    expect(rows).toHaveLength(1);
    expect(rows[0].getAttribute('data-ext')).toBe('yaml');
    expect(screen.getAllByText('Install')).toHaveLength(1);
  });

  it('keeps a genuinely different language, however many extensions it has', () => {
    render(
      <ProjectContextSection
        context={context([
          { ext: 'ts', state: 'unavailable' },
          { ext: 'tsx', state: 'unavailable' },
          { ext: 'json', state: 'unavailable' },
          { ext: 'jsonc', state: 'unavailable' },
        ])}
      />,
    );

    fireEvent.click(screen.getByTitle('Project context'));

    const exts = screen.getAllByTestId('lsp-missing-row').map((r) => r.getAttribute('data-ext'));
    expect(exts).toEqual(['ts', 'json']);
  });
});
