/**
 * The status indicator with the managed-install phases folded in.
 *
 * The rule this file exists to protect is the one that is easy to break by
 * adding a feature: **the indicator renders nothing when there is nothing to
 * say.** HARU's strip used to draw a permanently greyed `LSP ?`, so a project
 * with no language server and a project whose server had crashed looked
 * identical. A new "the server is downloading" chip that stays on screen after
 * the download is over would reintroduce exactly that.
 *
 * So the cases are asymmetric on purpose: every new *quiet* state is asserted
 * to render nothing, and every new *noisy* state is asserted to render, with
 * the message and the tone it must use.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen } from '@testing-library/react';

// The indicator's module reaches `lspStore` ? `lspClient` ? monaco, which does
// not load under jsdom. Mocked the house way (`semanticTokens.test.ts`).
vi.mock('monaco-editor', () => ({ editor: { getModels: () => [] } }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn().mockResolvedValue(null) }));
vi.mock('@tauri-apps/api/event', () => ({ listen: () => Promise.resolve(() => {}) }));

import LspStatusIndicator, { deriveIndicator } from '../LspStatusIndicator';
import { indicatorFor, toServerView, type LspServerView } from '../../../lib/lsp/statusModel';
import { resetLanguageSupport } from '../../../lib/lsp/support';
import type { LspInstallState, LspInstallPhase } from '../../../lib/lsp/autoInstall';
import type { LspServerStatus } from '../../../lib/lsp/lspStore';

function install(phase: LspInstallPhase, over: Partial<LspInstallState> = {}): LspInstallState {
  return { id: 'python', phase, version: null, error: null, requestId: 1, log: [], ...over };
}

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

function view(over: Partial<LspServerView> & { languageId: string }): LspServerView {
  return {
    serverName: 'pyright-langserver',
    status: 'none',
    health: 'ok',
    error: null,
    log: [],
    notice: null,
    install: null,
    ...over,
  };
}

beforeEach(() => {
  // The server names come from the support table, which the other LSP tests
  // mutate; seeding it here keeps `pyright-langserver` from being absent.
  resetLanguageSupport();
});

describe('the rule that must not regress: nothing to say means nothing rendered', () => {
  it('renders no element for a healthy, silent server', () => {
    const { container } = render(
      <LspStatusIndicator statuses={[status({ running: true, status: 'running' })]} />,
    );
    expect(container.firstChild).toBeNull();
  });

  it('renders no element for a cleanly stopped server', () => {
    const { container } = render(
      <LspStatusIndicator statuses={[status({ status: 'stopped' })]} />,
    );
    expect(container.firstChild).toBeNull();
  });

  it('renders no element when a managed download has finished', () => {
    // The failure that sent us looking is a chip that stays on screen after the
    // thing it was reporting is over.
    const { container } = render(
      <LspStatusIndicator
        statuses={[status({ status: 'stopped', error: null, install: install('Ready', { version: '1.1.414' }) })]}
      />,
    );
    expect(container.firstChild).toBeNull();
  });

  it('renders no element when the user turned auto-install off', () => {
    // A chip appearing on every .py file to explain a setting the user just set
    // is the nag this status model exists to remove. Settings lists it instead.
    const { container } = render(
      <LspStatusIndicator
        statuses={[
          status({
            status: 'stopped',
            error: null,
            install: install('NotInstalled', {
              error: 'Auto-installing language servers is off, so pyright-langserver was not downloaded.',
              silent: true,
            }),
          }),
        ]}
      />,
    );
    expect(container.firstChild).toBeNull();
  });

  it('renders no element for no statuses at all', () => {
    const { container } = render(<LspStatusIndicator statuses={[]} />);
    expect(container.firstChild).toBeNull();
  });
});

describe('a download in flight is visible while it happens', () => {
  for (const phase of ['CheckingForUpdate', 'Downloading', 'Installing'] as const) {
    it(`shows progress for ${phase}`, () => {
      const ind = deriveIndicator([status({ install: install(phase) })])!;
      expect(ind).not.toBeNull();
      expect(ind.tone).toBe('working');
      expect(ind.actionable).toBe(false);
      expect(ind.message).toContain('Downloading');
    });
  }

  it('renders a progress element, not a spinner or a glyph', () => {
    render(<LspStatusIndicator statuses={[status({ install: install('Downloading') })]} />);
    const chip = screen.getByTestId('lsp-status-indicator');
    // A running state is ProgressDots: role=status, no icon, and not a button
    // the user can click into a non-action.
    expect(chip.querySelector('[role="status"]')).not.toBeNull();
    expect(chip).toHaveAttribute('aria-live', 'polite');
    expect(chip).toBeDisabled();
  });

  it('outranks the start error that sent it there', () => {
    // "program not found" is true and useless while the fix is downloading.
    const v = toServerView(status({ install: install('Downloading') }));
    expect(v.status).toBe('downloading');
    expect(v.health).toBe('ok');
    expect(v.error).toBeNull();
  });

  it('does not overwrite a running server\'s own state', () => {
    const v = toServerView(
      status({ running: true, status: 'running', error: null, install: install('Downloading') }),
    );
    expect(v.status).toBe('none');
  });
});

describe('a failure says which one, and opens a log', () => {
  it('reports a failed install as a failure, with the reason', () => {
    const ind = deriveIndicator([
      status({ install: install('Failed', { error: 'connect ETIMEDOUT' }) }),
    ])!;
    expect(ind.tone).toBe('error');
    expect(ind.actionable).toBe(true);
    expect(ind.message).toBe('Failed to run pyright-langserver. Click to show error.');
  });

  it('never renders a bare "failed"', () => {
    const v = toServerView(status({ install: install('Failed') }));
    expect(v.error).toBeTruthy();
  });

  it('makes the chip a button that calls through to the log view', () => {
    const onShowError = vi.fn();
    render(
      <LspStatusIndicator statuses={[status({ install: install('Failed', { error: 'x' }) })]} onShowError={onShowError} />,
    );
    const chip = screen.getByTestId('lsp-status-indicator');
    expect(chip).not.toBeDisabled();
    chip.click();
    expect(onShowError).toHaveBeenCalledTimes(1);
  });

  it('disables an actionable chip when there is no handler to open', () => {
    // Standalone use (the per-file footer strip) passes no handler. The
    // failure is still actionable in principle, but the control must not
    // promise a click that goes nowhere.
    render(<LspStatusIndicator statuses={[status({ install: install('Failed', { error: 'x' }) })]} />);
    expect(screen.getByTestId('lsp-status-indicator')).toBeDisabled();
  });
});

describe('a language with no server says which command, and is actionable', () => {
  it('leads with the sentence that names the install line', () => {
    const v = toServerView(
      status({
        status: 'stopped',
        error: null,
        install: install('NotInstalled', {
          error: 'intelephense installs from a package manager, which changes your global npm installation — so Aleph will not do it for you. Run: npm install -g intelephense',
        }),
      }),
      { serverName: 'intelephense' },
    );
    expect(v.notice).toContain('npm install -g intelephense');
    const ind = indicatorFor([v])!;
    expect(ind.tone).toBe('warn');
    expect(ind.actionable).toBe(true);
    expect(ind.message).toContain('npm install -g intelephense');
    // A settled absence is a warning, not a red failure: nothing broke.
    expect(ind.tone).not.toBe('error');
  });

  it('keeps the generic wording when there is no notice to lead with', () => {
    const ind = indicatorFor([view({ languageId: 'python', serverName: 'pyright-langserver', health: 'warning' })])!;
    expect(ind.message).toBe('pyright-langserver reported a problem. Click to show error.');
  });
});

describe('precedence between the phases and the failures', () => {
  it('puts a real failure above a download in another language', () => {
    const ind = indicatorFor([
      view({ languageId: 'python', serverName: 'pyright-langserver', status: 'downloading' }),
      view({
        languageId: 'go',
        serverName: 'gopls',
        status: 'failed',
        health: 'error',
        error: 'program not found',
      }),
    ])!;
    expect(ind.tone).toBe('error');
  });

  it('still prefers a start over a download when nothing failed', () => {
    const ind = indicatorFor([
      view({ languageId: 'go', serverName: 'gopls', status: 'downloading' }),
      view({ languageId: 'rust', serverName: 'rust-analyzer', status: 'starting' }),
    ])!;
    expect(ind.tone).toBe('working');
    expect(ind.message).toContain('Downloading');
  });
});
