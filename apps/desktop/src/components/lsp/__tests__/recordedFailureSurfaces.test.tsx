/**
 * One failure, three surfaces, one answer.
 *
 * The report this file is the regression test for, quoted:
 *
 *   the status strip says something like "unable to install"
 *   clicking it opens a window with nothing useful in it
 *
 * Both halves had the same cause. The footer chip
 * (`LspStatusIndicator` → `deriveIndicator`) and the window behind it
 * (`LspErrorPanel` → `LspServerLogView`) both derived from
 * `lspStore.serverStatuses`, which is keyed on **file extension** and only gains
 * an entry when *this session* attempted a start for that extension. So a
 * language whose server failed to install or failed to start, and which nobody had
 * opened a file of, produced no entry anywhere — the chip said something generic
 * and the window had nothing to print. Settings was the only surface that could
 * answer, and only because it fetched `lsp_list_servers` into local state the
 * other two could not read.
 *
 * These are surface tests, so they drive the real store: the list, the statuses
 * and the install lifecycle are set the way the backend would deliver them, and
 * the assertions are about what each surface *shows*.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, cleanup, waitFor } from '@testing-library/react';

vi.mock('monaco-editor', () => ({ editor: { getModels: () => [] } }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn().mockResolvedValue(null) }));
vi.mock('@tauri-apps/api/event', () => ({ listen: () => Promise.resolve(() => {}) }));

const listLspServers = vi.fn().mockResolvedValue([]);
vi.mock('../../../lib/api/lspAdmin', () => ({
  listLspServers: () => listLspServers(),
  lspInstallPrivate: vi.fn().mockResolvedValue(''),
  saveCustomLspServer: vi.fn().mockResolvedValue({ ok: true, name: '' }),
  removeCustomLspServer: vi.fn().mockResolvedValue({ ok: true, removed: true }),
  setLspEnabled: vi.fn().mockResolvedValue({ ok: true, name: '', enabled: true }),
  checkLspBinary: vi.fn().mockResolvedValue({ found: true, path: '' }),
  lspInstallRecipes: vi.fn().mockResolvedValue([]),
  lspInstallServer: vi.fn().mockResolvedValue('ok'),
  subscribeLspInstallProgress: vi.fn().mockResolvedValue(() => {}),
}));

import LspErrorPanel from '../LspErrorPanel';
import LspStatusIndicator, { deriveIndicator } from '../LspStatusIndicator';
import { recordedFailures } from '../../../lib/lsp/failures';
import { useLspStore } from '../../../lib/lsp/lspStore';
import { setLspClient, type LspClient } from '../../../lib/lsp/lspClient';
import { getLanguageRegistry } from '../../../lib/lsp/languages';
import LanguageServersTab from '../../settings/tabs/LanguageServersTab';
import type { LspServerInfo } from '../../../lib/api/lspAdmin';

const AT = 1_700_000_000_000;

/**
 * The failure from the report: a server that could not be spawned, for a language
 * whose file was never opened, on a backend that kept the reason after the server
 * entry was evicted.
 */
const REASON = "Failed to start LSP 'rust-analyzer': The system cannot find the file specified.";

function row(over: Partial<LspServerInfo> & { language_id: string }): LspServerInfo {
  return {
    name: over.language_id,
    command: `${over.language_id}-language-server`,
    args: [],
    file_extensions: ['x'],
    initialization_options: null,
    enabled: true,
    builtin: true,
    source: 'builtin',
    extension_id: null,
    running: false,
    server_id: null,
    last_error: null,
    last_error_at: null,
    ...over,
  };
}

const RUST_ROW = row({
  name: 'Rust',
  language_id: 'rust',
  command: 'rust-analyzer',
  args: [],
  file_extensions: ['rs'],
  last_error: REASON,
  last_error_at: AT,
});

const GO_ROW = row({ name: 'Go', language_id: 'go', command: 'gopls', file_extensions: ['go'] });

/** A client whose `startServer` records what it was asked for. */
function stubClient(): { startServer: ReturnType<typeof vi.fn> } {
  const startServer = vi.fn().mockResolvedValue('srv-1');
  setLspClient({ startServer, stopServer: vi.fn(), destroy: vi.fn() } as unknown as LspClient);
  return { startServer };
}

/** Register a language the way `LspClient.init` would, so a restart can address it. */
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

function setStore(servers: LspServerInfo[]): void {
  useLspStore.setState({
    servers,
    serversLoaded: true,
    serversError: null,
    serverStatuses: new Map(),
    installs: new Map(),
    initialized: true,
  });
}

beforeEach(() => {
  listLspServers.mockClear();
  listLspServers.mockResolvedValue([]);
  cleanup();
  setStore([]);
});

afterEach(() => cleanup());

describe('the window opens to the reason, for a language this session never started', () => {
  it('lists the failure with the backend\'s sentence, the server and the time', () => {
    setStore([RUST_ROW, GO_ROW]);

    render(<LspErrorPanel />);

    // One row, for the language that actually failed — not for the healthy one.
    const failures = screen.getAllByTestId('lsp-failure-row');
    expect(failures).toHaveLength(1);
    const rust = failures[0];
    expect(rust.getAttribute('data-language')).toBe('rust');

    // The language and the binary name, which is the command the user would type.
    expect(rust.textContent).toContain('rust');
    expect(rust.textContent).toContain('rust-analyzer');

    // The backend's own sentence, in full. A summary of it is the bug.
    expect(screen.getByTestId('lsp-failure-message').textContent).toBe(REASON);

    // When it happened. Absolute, because a relative "3 days ago" cannot be
    // compared against a log line the user is holding.
    expect(rust.textContent).toContain(new Date(AT).toLocaleString());
  });

  it('says which lifecycle the failure came from', () => {
    // A start, a crash and an install are three different problems with three
    // different fixes; a sentence without the word cannot be acted on.
    setStore([RUST_ROW]);
    render(<LspErrorPanel />);
    expect(screen.getByTestId('lsp-failure-row').getAttribute('data-origin')).toBe('start');

    cleanup();
    setStore([row({
      name: 'Rust',
      language_id: 'rust',
      command: 'rust-analyzer',
      file_extensions: ['rs'],
      last_error: 'the server exited (exit code: 101) after starting. Its output was:\nthread panicked',
      last_error_at: AT,
    })]);
    render(<LspErrorPanel />);
    expect(screen.getByTestId('lsp-failure-row').getAttribute('data-origin')).toBe('crash');
  });

  it('does not print a language the log view below already shows', () => {
    // One failure rendered twice is how this panel learned to count rows per
    // language in the first place.
    useLspStore.setState({
      servers: [RUST_ROW],
      serversLoaded: true,
      serversError: null,
      installs: new Map(),
      initialized: true,
      serverStatuses: new Map([
        ['rs', {
          serverId: '',
          languageId: 'rust',
          extension: 'rs',
          running: false,
          status: 'error' as const,
          error: 'rust-analyzer would serve .rs files but is not installed.',
        }],
      ]),
    });

    render(<LspErrorPanel />);

    expect(screen.queryByTestId('lsp-failure-row')).toBeNull();
    expect(screen.getByTestId('lsp-server-log').textContent).toContain('rust-analyzer');
  });

  it('says why it is empty rather than implying nothing is wrong', () => {
    setStore([GO_ROW]);

    render(<LspErrorPanel />);

    const empty = screen.getByTestId('lsp-error-empty');
    expect(empty.textContent).toContain('No language server has failed.');
    // Explicit about the window's own state: a recorded failure appears here the
    // moment there is one, including for a language with no file open.
    expect(empty.textContent).toContain('records why a server fails to start or install');
  });
});

describe('restart from the window, for a failure with no status entry', () => {
  it('starts the server the recorded failure belongs to', async () => {
    // The extension comes from the backend's row, because there is no
    // `serverStatuses` key to iterate: that map is keyed on extension and this
    // failure has no entry in it at all.
    setStore([RUST_ROW]);
    const { startServer } = stubClient();
    register('rust', ['rs'], 'rust-analyzer');

    render(<LspErrorPanel />);
    screen.getByLabelText('Start rust-analyzer again').click();

    await waitFor(() => expect(startServer).toHaveBeenCalled());
    expect(startServer.mock.calls[0][0]).toBe('rs');
  });

  it('restarts every restartable failure from the header too', async () => {
    setStore([
      RUST_ROW,
      row({
        name: 'YAML',
        language_id: 'yaml',
        command: 'yaml-language-server',
        file_extensions: ['yaml', 'yml'],
        last_error: 'no managed download for yaml-language-server',
        last_error_at: AT,
      }),
    ]);
    const { startServer } = stubClient();
    register('rust', ['rs'], 'rust-analyzer');
    register('yaml', ['yaml', 'yml'], 'yaml-language-server');

    render(<LspErrorPanel />);
    screen.getByLabelText('Restart the language servers that are not running').click();

    await waitFor(() => expect(startServer).toHaveBeenCalledTimes(2));
    expect(startServer.mock.calls.map((c) => c[0]).sort()).toEqual(['rs', 'yaml']);
  });

  it('says so plainly when a failure has nothing to restart', () => {
    // No extension on the row, and nothing in the registry either: there is no
    // address to start a server at. A button here would reject with "No LSP
    // config found for extension", so the row explains instead of offering one.
    setStore([row({
      name: 'Exotic',
      language_id: 'exotic',
      command: 'exotic-language-server',
      file_extensions: [],
      last_error: REASON,
      last_error_at: AT,
    })]);

    render(<LspErrorPanel />);

    expect(screen.queryByLabelText('Start exotic-language-server again')).toBeNull();
    expect(screen.getByTestId('lsp-failure-row').textContent).toContain(
      'Aleph has no server configuration to start exotic-language-server from here',
    );
    // …and the header does not offer a restart that would do nothing either.
    expect(screen.queryByLabelText('Restart the language servers that are not running')).toBeNull();
  });

  it('records a failed restart against the same list it is showing', async () => {
    // The window used to call the client directly, which threw the reason away:
    // the sentence the user just clicked on stayed on screen unchanged after a
    // restart failed. Routing through the store is what makes it move.
    setStore([RUST_ROW]);
    const { startServer } = stubClient();
    startServer.mockRejectedValue(new Error(REASON));
    register('rust', ['rs'], 'rust-analyzer');

    render(<LspErrorPanel />);
    screen.getByLabelText('Start rust-analyzer again').click();

    await waitFor(() => {
      const st = useLspStore.getState().serverStatuses.get('rs');
      expect(st?.status).toBe('error');
      expect(st?.error).toBe(REASON);
    });
  });
});

describe('the footer names the real failure', () => {
  const failures = () => recordedFailures([RUST_ROW]);

  it('and not a generic notice about a language it cannot otherwise see', () => {
    const indicator = deriveIndicator([], failures())!;
    expect(indicator.tone).toBe('error');
    expect(indicator.message).toContain('rust-analyzer');
    expect(indicator.message).toContain("Failed to start LSP 'rust-analyzer'");
    expect(indicator.message).not.toBe('Failed to run rust-analyzer. Click to show error.');
  });

  it('and stays silent when there is no server and no recorded failure', () => {
    // The rule the whole indicator exists for, on the new channel: a channel that
    // exists to say something must still be able to say nothing, or it becomes
    // the permanently grey chip this replaced.
    expect(deriveIndicator([], [])).toBeNull();
    expect(deriveIndicator([], recordedFailures([GO_ROW]))).toBeNull();
    const { container } = render(<LspStatusIndicator statuses={[]} failures={[]} />);
    expect(container.firstChild).toBeNull();
  });

  it('and renders a chip that opens the window', () => {
    const onShowError = vi.fn();
    render(<LspStatusIndicator statuses={[]} failures={failures()} onShowError={onShowError} />);
    const chip = screen.getByTestId('lsp-status-indicator');
    expect(chip).toHaveAttribute('data-lsp-tone', 'error');
    expect(chip.textContent).toBe('LSP 1');
    chip.click();
    expect(onShowError).toHaveBeenCalledTimes(1);
  });

  it('and does not announce a failure the live strip already reports', () => {
    // A language with a status entry is printed by the log view and by the live
    // chip already. Counting it again would be one failure, two chips' worth of
    // news.
    useLspStore.setState({
      servers: [RUST_ROW],
      serverStatuses: new Map([
        ['rs', {
          serverId: '',
          languageId: 'rust',
          extension: 'rs',
          running: false,
          status: 'error' as const,
          error: 'program not found: rust-analyzer',
        }],
      ]),
    });
    const all = recordedFailures([RUST_ROW], useLspStore.getState().serverStatuses.values());
    const indicator = deriveIndicator(useLspStore.getState().serverStatuses.values(), all)!;
    expect(indicator.label).toBe('LSP 1');
    expect(indicator.message).toBe('Failed to run rust-analyzer. Click to show error.');
  });
});

describe('a server that comes up stops being reported as failed', () => {
  it('drops the record the moment the row says it is running', () => {
    // `note_start_succeeded` clears the backend's record on a successful start, so
    // the row comes back `running: true` and the failure stops being a fact. A
    // chip that keeps reporting a crash the server recovered from is the nag this
    // status model exists to remove.
    const running = { ...RUST_ROW, running: true, server_id: 'rust-1' };
    expect(recordedFailures([running])).toEqual([]);

    const { container } = render(
      <LspStatusIndicator statuses={[]} failures={recordedFailures([running])} />,
    );
    expect(container.firstChild).toBeNull();
  });
});

describe('Settings reads the same list, and reads it once', () => {
  it('lists the servers and shows the recorded failure on the row', async () => {
    listLspServers.mockResolvedValue([RUST_ROW, GO_ROW]);

    render(<LanguageServersTab />);

    await waitFor(() => expect(screen.getAllByTestId('lsp-server-row')).toHaveLength(2));
    expect(screen.getByText('2 servers · 0 running · 1 failed')).toBeTruthy();
    expect(screen.getByTestId('lsp-server-failure').textContent).toBe(REASON);
    // The shared slice, not a private copy: what the tab renders is what the
    // window and the chip are reading.
    expect(useLspStore.getState().servers).toHaveLength(2);
  });

  it('does not fetch the list a second time for its own sake', async () => {
    listLspServers.mockResolvedValue([RUST_ROW]);

    render(<LanguageServersTab />);

    await waitFor(() => expect(screen.getAllByTestId('lsp-server-row')).toHaveLength(1));
    // One read per mount. The store collapses concurrent reads, so this is also
    // one read when `init` was already in flight.
    expect(listLspServers).toHaveBeenCalledTimes(1);
  });

  it('keeps the panel honest when the read fails', async () => {
    listLspServers.mockRejectedValue(new Error('backend gone'));
    // Seeded first: a failed read must not blank a list that was on screen.
    setStore([RUST_ROW]);

    render(<LanguageServersTab />);

    await waitFor(() => expect(screen.getByText('Language servers unavailable')).toBeTruthy());
    expect(useLspStore.getState().serversError).toBe('backend gone');
    expect(useLspStore.getState().servers).toHaveLength(1);
  });
});