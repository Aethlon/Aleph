/**
 * The read-only log behind "Click to show error".
 *
 * The point of the panel is that the chip's one-line reason has a body one
 * click away, and for a managed install that body has to include the download's
 * own phases. Reading only the server's stderr gives a bare "program not found"
 * with no explanation of what HARU was doing about it — which is the
 * un-debuggable version of the same problem.
 *
 * It stays read-only by construction: evidence, not a document. There is no
 * save path and no caret, and the assertions below are as much about that being
 * visibly true as about the content.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, cleanup } from '@testing-library/react';

vi.mock('monaco-editor', () => ({ editor: { getModels: () => [] } }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn().mockResolvedValue(null) }));
vi.mock('@tauri-apps/api/event', () => ({ listen: () => Promise.resolve(() => {}) }));

import LspServerLogView from '../LspServerLogView';
import type { LspServerStatus } from '../../../lib/lsp/lspStore';
import type { LspInstallState } from '../../../lib/lsp/autoInstall';
import {
  applyPrerequisiteProbes,
  resetLanguageSupport,
  resetPrerequisiteProbes,
} from '../../../lib/lsp/support';
import { explainMissingServer } from '../../../lib/lsp/missing';

function status(over: Partial<LspServerStatus> = {}): LspServerStatus {
  return {
    serverId: '',
    languageId: 'python',
    extension: 'py',
    running: false,
    status: 'error',
    error: 'program not found: pyright-langserver',
    ...over,
  };
}

function install(over: Partial<LspInstallState> = {}): LspInstallState {
  return { id: 'python', phase: 'Failed', version: null, error: null, requestId: 1, log: [], ...over };
}

beforeEach(() => {
  resetLanguageSupport();
  resetPrerequisiteProbes();
  cleanup();
});

afterEach(() => cleanup());

describe('a failed download is reported with its whole history', () => {
  it('names the server, the phase and the reason', () => {
    render(
      <LspServerLogView
        statuses={[
          status({
            install: install({
              phase: 'Failed',
              version: '1.1.414',
              error: 'connect ETIMEDOUT',
              log: [
                'request #1: checking for an update (python)',
                'Downloading 1.1.414',
                'Failed — connect ETIMEDOUT',
              ],
            }),
          }),
        ]}
      />,
    );
    const text = screen.getByTestId('lsp-server-log').textContent ?? '';
    expect(text).toContain('pyright-langserver');
    expect(text).toContain('install: failed 1.1.414');
    expect(text).toContain('request #1');
    expect(text).toContain('connect ETIMEDOUT');
  });

  it('says "reported a problem" only when something did', () => {
    const { rerender } = render(
      <LspServerLogView
        statuses={[status({ status: 'starting', error: null, install: install({ phase: 'Downloading', log: ['Downloading'] }) })]}
      />,
    );
    // A download in flight is activity, not breakage.
    expect(screen.getByTestId('lsp-server-log').textContent).toContain('Language server activity');
    expect(screen.getByTestId('lsp-server-log').textContent).not.toContain('reported a problem');
    rerender(<LspServerLogView statuses={[status({ install: install({ phase: 'Failed' }) })]} />);
    expect(screen.getByTestId('lsp-server-log').textContent).toContain('reported a problem');
  });
});

describe('nothing to read means the empty state, not a blank page', () => {
  it('for a healthy silent server', () => {
    render(<LspServerLogView statuses={[status({ running: true, status: 'running' })]} />);
    expect(screen.queryByTestId('lsp-server-log')).toBeNull();
    expect(document.body.textContent).toContain('No language server has reported a problem.');
  });

  it('for a server whose download finished and whose server is up', () => {
    // A finished download is not news; leaving it in the list would make the
    // panel look permanently occupied.
    render(
      <LspServerLogView
        statuses={[status({ running: true, status: 'running', install: install({ phase: 'Ready', version: '1.1.414' }) })]}
      />,
    );
    expect(screen.queryByTestId('lsp-server-log')).toBeNull();
  });
});

describe('it stays read-only', () => {
  it('is a pre with no editing affordance, and says so to assistive tech', () => {
    render(<LspServerLogView statuses={[status({ install: install() })]} />);
    const pre = screen.getByLabelText('Language server error output');
    expect(pre.tagName).toBe('PRE');
    expect(pre).toHaveAttribute('aria-readonly', 'true');
    expect(pre.querySelector('input, textarea, [contenteditable]')).toBeNull();
  });
});

describe('the copy action carries the whole report', () => {
  it('includes the install history, not just the start error', () => {
    const onCopy = vi.fn();
    render(
      <LspServerLogView
        onCopy={onCopy}
        statuses={[status({ install: install({ log: ['Downloading 1.1.414', 'install failed: EACCES'] }) })]}
      />,
    );
    screen.getByLabelText('Copy the full report').click();
    expect(onCopy).toHaveBeenCalledTimes(1);
    const text = onCopy.mock.calls[0][0] as string;
    expect(text).toContain('install:');
    expect(text).toContain('EACCES');
  });
});

/**
 * The report a real user pasted, and the three things wrong with it.
 *
 *   jdtls (java)
 *     eclipse.jdt.ls is a Java application - a JDK (17 or newer) must be on PATH
 *     first. Once it is installed, run:
 *     requires java: eclipse.jdt.ls is a Java application - a JDK (17 or newer)
 *     must be on PATH first
 *
 * That machine had JDK 17 and `javac`. The sentence is a catalogue claim about
 * what jdtls needs, printed as a verdict on the machine — twice — and the run
 * clause had no command after it because jdtls has no one-line install.
 */
describe('a requirement line reports what was checked, not what the catalogue wishes for', () => {
  const JDK_SENTENCE = 'eclipse.jdt.ls is a Java application - a JDK (17 or newer) must be on PATH first';

  function logText(statuses: LspServerStatus[]): string {
    render(<LspServerLogView statuses={statuses} />);
    return screen.getByTestId('lsp-server-log').textContent ?? '';
  }

  it('says "not checked" when no probe has run — never a missing verdict', () => {
    const text = logText([status({ error: 'Failed to start LSP: program not found' })]);
    expect(text).toContain('requires node: not checked');
    expect(text).not.toContain('node is not installed');
  });

  it('names the path and version the probe found', () => {
    applyPrerequisiteProbes([{ binary: 'node', found: true, path: '/usr/local/bin/node', version: '20.11.0' }]);
    const text = logText([status({ error: 'Failed to start LSP: program not found' })]);
    expect(text).toContain('requires node: found at /usr/local/bin/node (20.11.0)');
  });

  it('says "not found on PATH" only when the probe actually said so', () => {
    applyPrerequisiteProbes([{ binary: 'node', found: false, path: '', version: '' }]);
    const text = logText([status({ error: 'Failed to start LSP: program not found' })]);
    expect(text).toContain('requires node: not found on PATH');
  });

  it('prints the jdtls sentence once, not once as the error and once as a requirement', () => {
    const e = explainMissingServer('.java');
    const text = logText([status({ languageId: 'java', extension: 'java', error: e.detail })]);
    expect(text.split(JDK_SENTENCE).length - 1).toBe(1);
    expect(text).toContain('requires java:');
    expect(text).not.toContain('Once it is installed, run:');
  });

  /// The whole rust-analyzer half: a runtime failure that ran and died, a
  /// toolchain claim that was never checked, and an install line saying the
  /// server was absent — three incompatible stories, all in one block.
  it('does not layer a toolchain claim on a run failure when cargo is present', () => {
    applyPrerequisiteProbes([{ binary: 'cargo', found: true, path: '/home/dev/.cargo/bin/cargo', version: '1.79.0' }]);
    const startError =
      'LSP request timed out — the server exited with exit code: 1 before answering initialize. ' +
      'Its output was:\nerror: the `rust-analyzer` command is not on this toolchain';
    const e = explainMissingServer('.rs', startError, new Set(['cargo']));
    const text = logText([
      status({ languageId: 'rust', extension: 'rs', error: e.detail, install: install({ id: 'rust', phase: 'NotInstalled' }) }),
    ]);
    expect(text).toContain('did not start');
    expect(text).toContain('Its output was:');
    expect(text).toContain('requires cargo: found at /home/dev/.cargo/bin/cargo (1.79.0)');
    expect(text).not.toContain('rustup.rs');
    expect(text).not.toContain('rust-analyzer is a rustup component');
    // The install line still reflects the managed install state — it is not
    // dropped, it just stops contradicting a toolchain that is present.
    expect(text).toContain('install: not installed');
  });
});
