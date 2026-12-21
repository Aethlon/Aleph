/**
 * The shared rule: a language is a problem when the backend has a reason on record
 * for it and no server is running for it right now.
 *
 * The bug this file is the regression test for, stated as it was reported: the
 * footer said something like "unable to install" and the language server window
 * opened to nothing. Both surfaces derived from `lspStore.serverStatuses`, which
 * is keyed on **file extension** and only gains an entry when *this session*
 * attempted a start for that extension — so a language whose server failed before
 * anyone opened a file of it had no entry anywhere except Settings, which fetched
 * `lsp_list_servers` into local state no other surface could read.
 *
 * So the assertions here are about the join, not about any one component:
 *  * a recorded failure for a language with no live entry is a failure (it is
 *    rendered by `components/lsp`, which is asserted there);
 *  * a language whose server is *running* is not, however recent the crash was —
 *    otherwise a recovered server is painted red next to one that never worked;
 *  * a failure is reported once, even when two configs serve the language;
 *  * where the failure came from is structural (the install lifecycle, the store's
 *    own `failureOrigin`), with exactly one documented fallback that has to
 *    recognise the backend's crash sentence;
 *  * and the strip stays silent when nothing is on record. That last one is the
 *    rule the whole indicator was written for, and a new "the backend remembers
 *    something" channel is exactly where a permanently grey chip would sneak back
 *    in.
 */
import { describe, it, expect, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: () => Promise.resolve(() => {}) }));
vi.mock('monaco-editor', () => ({ editor: { getModels: () => [] } }));

import {
  failureTimeLabel,
  failuresWithoutStatus,
  indicatorForFailures,
  recordedFailureFor,
  recordedFailures,
  type LspRecordedFailure,
} from '../failures';
import { failureHeadline } from '../statusModel';
import type { LspServerInfo } from '../../api/lspAdmin';
import type { LspServerStatus } from '../lspStore';
import type { LspInstallState } from '../autoInstall';

function row(over: Partial<LspServerInfo> & { language_id: string }): LspServerInfo {
  return {
    name: over.language_id,
    command: `${over.language_id}-language-server`,
    args: ['--stdio'],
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

function status(over: Partial<LspServerStatus> & { languageId?: string }): LspServerStatus {
  return {
    serverId: '',
    languageId: 'python',
    extension: 'x',
    running: false,
    status: 'error',
    error: 'program not found',
    ...over,
  };
}

function install(over: Partial<LspInstallState> = {}): LspInstallState {
  return { id: 'python', phase: 'Failed', version: null, error: 'connect ETIMEDOUT', requestId: 1, log: [], ...over };
}

/** Verbatim, multi-line, exactly as the backend writes it. */
const SPAWN_FAILURE =
  "Failed to start LSP 'rust-analyzer': The system cannot find the file specified.";
const HANDSHAKE_FAILURE =
  'LSP request timed out — the server exited with exit code: 1 before answering initialize. Its output was:\n' +
  "error: component 'rust-analyzer' is not installed";
const CRASH_FAILURE =
  'the server exited (exit code: 101) after starting. Its output was:\nthread panicked at src/main.rs';

describe('a recorded failure is a failure even when this session never started it', () => {
  it('reports a language with no live status entry at all', () => {
    // The reported case: an empty `serverStatuses` is not a reason for silence.
    const failures = recordedFailures([
      row({ language_id: 'rust', command: 'rust-analyzer', file_extensions: ['rs'], last_error: SPAWN_FAILURE, last_error_at: 1_700_000_000_000 }),
    ]);

    expect(failures).toHaveLength(1);
    expect(failures[0]).toMatchObject({
      languageId: 'rust',
      serverName: 'rust-analyzer',
      message: SPAWN_FAILURE,
      at: 1_700_000_000_000,
      restartExtension: 'rs',
      hasStatus: false,
    });
  });

  it('keeps the reason whole, newlines and all', () => {
    // The backend appends the server's own output; collapsing it away throws
    // away the only line that says what is wrong.
    const [failure] = recordedFailures([
      row({ language_id: 'rust', last_error: HANDSHAKE_FAILURE }),
    ]);
    expect(failure.message).toBe(HANDSHAKE_FAILURE);
  });

  it('says nothing about a language with nothing on record', () => {
    // The healthy case. `lastFailureFor` answers null for it, and this list is
    // what the footer chip is derived from — so an empty list here is what keeps
    // the chip off the strip entirely.
    expect(recordedFailures([row({ language_id: 'go' }), row({ language_id: 'rust' })])).toEqual([]);
    expect(recordedFailures([])).toEqual([]);
  });

  it('ignores a blank reason rather than rendering an empty failure', () => {
    expect(recordedFailures([row({ language_id: 'go', last_error: '   ' })])).toEqual([]);
  });

  it('reads a payload from a build that never sent the field', () => {
    const legacy = row({ language_id: 'go' });
    Reflect.deleteProperty(legacy, 'last_error');
    Reflect.deleteProperty(legacy, 'last_error_at');
    expect(recordedFailures([legacy])).toEqual([]);
  });
});

describe('a server that runs again is not a server that is failing', () => {
  it('drops a recorded failure once the backend row says the server is running', () => {
    // `last_error` is a *last* failure and the backend only clears it on a
    // successful start, so a server that recovered from a crash can still carry
    // one. Painting it red puts a live server in the same state as one that has
    // never worked.
    expect(recordedFailures([
      row({ language_id: 'rust', last_error: CRASH_FAILURE, last_error_at: 7, running: true, server_id: 'rust-1' }),
    ])).toEqual([]);
  });

  it('drops it when this session started the server, whatever the row says', () => {
    // The row is a snapshot; the live status is the current fact. Either one
    // saying "running" is enough.
    expect(recordedFailures(
      [row({ language_id: 'rust', last_error: CRASH_FAILURE })],
      [status({ languageId: 'rust', running: true, status: 'running' })],
    )).toEqual([]);
  });
});

describe('one failure per language, whatever the registry says', () => {
  it('collapses two configs that serve one language into one row', () => {
    // `registry::all_configs()` keys the merge on `name`, so a second config for
    // an already-shipped language arrives as a second row — while the failure is
    // keyed on the language. Rendering both is one failure announced twice.
    const failures = recordedFailures([
      row({ name: 'YAML', language_id: 'yaml', last_error: SPAWN_FAILURE }),
      row({ name: 'YAML (again)', language_id: 'yaml', last_error: SPAWN_FAILURE }),
      row({ language_id: 'go', last_error: HANDSHAKE_FAILURE }),
    ]);
    expect(failures.map((f) => f.languageId)).toEqual(['yaml', 'go']);
  });

  it('keeps the backend row order, so a surface cannot shuffle the list', () => {
    const failures = recordedFailures([
      row({ language_id: 'go', last_error: 'a' }),
      row({ language_id: 'rust', last_error: 'b' }),
      row({ language_id: 'yaml', last_error: 'c' }),
    ]);
    expect(failures.map((f) => f.languageId)).toEqual(['go', 'rust', 'yaml']);
  });
});

describe('where the failure came from, decided structurally', () => {
  it('says install when this session watched the install fail', () => {
    const installs = new Map([['python', install()]]);
    const [failure] = recordedFailures(
      [row({ language_id: 'python', last_error: 'program not found: pyright-langserver' })],
      [],
      installs,
    );
    expect(failure.origin).toBe('install');
  });

  it('says crash when the store recorded the restart budget being spent', () => {
    const [failure] = recordedFailures(
      [row({ language_id: 'rust', last_error: 'the server exited (code 1) after starting.' })],
      [status({ languageId: 'rust', failureOrigin: 'crash' })],
    );
    expect(failure.origin).toBe('crash');
  });

  it('says start for a failure it has no other evidence for', () => {
    const [failure] = recordedFailures([row({ language_id: 'rust', last_error: SPAWN_FAILURE })]);
    expect(failure.origin).toBe('start');
  });

  it('falls back to the backend\'s own crash sentence when nothing else knows', () => {
    // A record read after the event left no other trace: no live entry, no
    // install state. `crash_message` (`backend/src/lsp/mod.rs`) is the only
    // writer whose output ends in "after starting", and recognising that marker
    // is what tells a dead server apart from a spawn that never worked.
    const [failure] = recordedFailures([row({ language_id: 'rust', last_error: CRASH_FAILURE })]);
    expect(failure.origin).toBe('crash');
  });
});

describe('the failures the live surfaces structurally cannot show', () => {
  const rows = [
    row({ language_id: 'rust', last_error: SPAWN_FAILURE }),
    row({ language_id: 'python', last_error: 'connect ETIMEDOUT' }),
  ];

  it('keeps only the language with no status entry', () => {
    const failures = recordedFailures(rows, [status({ languageId: 'python' })]);
    expect(failures.map((f) => f.languageId)).toEqual(['rust', 'python']);
    expect(failuresWithoutStatus(failures).map((f) => f.languageId)).toEqual(['rust']);
  });

  it('treats an extension-only entry as covering its language', () => {
    // A language with no config has no language id, and the extension is then the
    // only thing it can be recognised by — the same rule `oneStatusPerLanguage`
    // applies so the two channels cannot disagree about what "covered" means.
    const failures = recordedFailures(rows, [status({ languageId: '', extension: 'python' })]);
    expect(failuresWithoutStatus(failures).map((f) => f.languageId)).toEqual(['rust']);
  });

  it('finds one language out of the list', () => {
    expect(recordedFailureFor(recordedFailures(rows), 'python')?.message).toBe('connect ETIMEDOUT');
    expect(recordedFailureFor(recordedFailures(rows), 'zig')).toBeNull();
  });
});

describe('what restart can address', () => {
  it('is the first extension the backend lists for the language', () => {
    const [failure] = recordedFailures([
      row({ language_id: 'yaml', file_extensions: ['yaml', 'yml'], last_error: SPAWN_FAILURE }),
    ]);
    // `.yaml` and `.yml` are one process, so one target — asking for each is
    // asking for the same server twice.
    expect(failure.restartExtension).toBe('yaml');
    expect(failure.extensions).toEqual(['yaml', 'yml']);
  });

  it('is empty when the row lists no extension at all', () => {
    const [failure] = recordedFailures([
      row({ language_id: 'rust', file_extensions: [], last_error: SPAWN_FAILURE }),
    ]);
    // The honest answer. A restart button with nothing to address is a button
    // that cannot work, and the window says so instead of offering it.
    expect(failure.restartExtension).toBe('');
  });
});

describe('the strip, fed the recorded failures', () => {
  const failures: LspRecordedFailure[] = recordedFailures([
    row({ language_id: 'rust', command: 'rust-analyzer', file_extensions: ['rs'], last_error: SPAWN_FAILURE }),
  ]);

  it('renders nothing when there is no server and no recorded failure', () => {
    // The contract the whole indicator exists to satisfy, on the new channel too.
    expect(indicatorForFailures([])).toBeNull();
  });

  it('names the server and the real reason, not a generic notice', () => {
    const indicator = indicatorForFailures(failures)!;
    expect(indicator.tone).toBe('error');
    expect(indicator.actionable).toBe(true);
    expect(indicator.message).toContain('rust-analyzer');
    expect(indicator.message).toContain("Failed to start LSP 'rust-analyzer'");
    expect(indicator.message).toContain('Click to show error.');
    expect(indicator.message).not.toBe('Failed to run rust-analyzer. Click to show error.');
  });

  it('counts languages, not rows', () => {
    const many = recordedFailures([
      row({ language_id: 'rust', last_error: SPAWN_FAILURE }),
      row({ name: 'YAML (again)', language_id: 'yaml', last_error: HANDSHAKE_FAILURE }),
    ]);
    expect(indicatorForFailures(many)!.label).toBe('LSP 2');
  });

  it('names every language when more than one has failed', () => {
    const many = recordedFailures([
      row({ language_id: 'rust', last_error: SPAWN_FAILURE }),
      row({ language_id: 'yaml', last_error: HANDSHAKE_FAILURE }),
    ]);
    const message = indicatorForFailures(many)!.message;
    expect(message).toContain('rust-language-server');
    expect(message).toContain('yaml-language-server');
    // …and still says what actually went wrong, for at least one of them.
    expect(message).toContain("Failed to start LSP 'rust-analyzer'");
  });
});

describe('the words a failure row is built from', () => {
  it('takes the first line for a tooltip and leaves the rest to the window', () => {
    expect(failureHeadline(HANDSHAKE_FAILURE)).toBe(
      'LSP request timed out — the server exited with exit code: 1 before answering initialize',
    );
  });

  it('does not end a headline on a dangling full stop', () => {
    // The sentence is assembled here as well as there, so a record that already
    // ends in one must not produce "…specified.. Click to show error."
    expect(failureHeadline(SPAWN_FAILURE)).toBe("Failed to start LSP 'rust-analyzer': The system cannot find the file specified");
  });

  it('says when a failure has no time, rather than printing 1970', () => {
    expect(failureTimeLabel(null)).toBe('time unknown');
    expect(failureTimeLabel(0)).toBe('time unknown');
    expect(failureTimeLabel(Number.NaN)).toBe('time unknown');
  });

  it('gives both the absolute time and how stale the record is', () => {
    const at = 1_700_000_000_000;
    const label = failureTimeLabel(at, at + 3 * 60 * 60 * 1000);
    expect(label).toContain(new Date(at).toLocaleString());
    expect(label).toContain('3 h ago');
  });

  it('reads a fresh record as fresh', () => {
    const at = 1_700_000_000_000;
    expect(failureTimeLabel(at, at + 5_000)).toContain('just now');
  });
});