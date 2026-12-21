// The status-state machine, as pure functions.
//
// Three things are asserted here that the UI cannot assert for itself:
//  1. a healthy, silent, running server produces NO indicator at all;
//  2. a crash the restart machine recovers from is not an error, so a
//     transient failure does not nag;
//  3. a failure always carries a readable reason, because an error chip that
//     says "failed" and nothing else is the defect being fixed.

import { describe, it, expect } from 'vitest';
import {
  boundLog,
  indicatorFor,
  indicatorFromStatuses,
  toServerView,
  unsupportedLanguageIndicator,
  type LspServerView,
} from '../statusModel';

function view(partial: Partial<LspServerView> & { languageId: string }): LspServerView {
  return {
    serverName: partial.languageId,
    status: 'none',
    health: 'ok',
    error: null,
    log: [],
    // The managed-install lifecycle is a separate surface; a view that has none
    // says nothing extra, which is what keeps "no install state" indistinguishable
    // from "no install in play".
    notice: null,
    install: null,
    ...partial,
  };
}

describe('toServerView', () => {
  it('maps a running server onto no binary lifecycle at all', () => {
    const v = toServerView({ serverId: 's1', languageId: 'python', extension: 'py', running: true, status: 'running' });
    expect(v.status).toBe('none');
    expect(v.health).toBe('ok');
    expect(v.error).toBeNull();
  });

  it('maps restarting onto starting, so a recovered crash is not an error', () => {
    const v = toServerView({ serverId: 's1', languageId: 'go', extension: 'go', running: false, status: 'restarting' });
    expect(v.status).toBe('starting');
    expect(v.health).toBe('ok');
    expect(v.error).toBeNull();
  });

  it('maps starting onto starting', () => {
    const v = toServerView({ serverId: '', languageId: 'php', extension: 'php', running: false, status: 'starting' });
    expect(v.status).toBe('starting');
  });

  it('maps a clean stop onto stopped, not failed', () => {
    const v = toServerView({ serverId: 's1', languageId: 'rust', extension: 'rs', running: false, status: 'stopped' });
    expect(v.status).toBe('stopped');
    expect(v.health).toBe('ok');
  });

  it('turns an error into failed and keeps the recorded reason', () => {
    const v = toServerView({
      serverId: '', languageId: 'python', extension: 'py', running: false, status: 'error',
      error: 'program not found: pyright-langserver',
    });
    expect(v.status).toBe('failed');
    expect(v.health).toBe('error');
    expect(v.error).toBe('program not found: pyright-langserver');
  });

  /// The core anti-silence rule: `'error'` with no reason must still render a
  /// reason, so the UI can never show a bare "failed".
  it('invents a reason when a failure arrived without one', () => {
    const v = toServerView({
      serverId: '', languageId: 'go', extension: 'go', running: false, status: 'error', error: null,
    }, { serverName: 'gopls' });
    expect(v.status).toBe('failed');
    expect(v.error).toBeTruthy();
    expect(v.error).toContain('gopls');
  });

  it('falls back to the last stderr line when the error is blank', () => {
    const v = toServerView({
      serverId: '', languageId: 'python', extension: 'py', running: false, status: 'error', error: '   ',
    }, { log: ['noise', 'ModuleNotFoundError: no module named pyright'] });
    expect(v.error).toBe('ModuleNotFoundError: no module named pyright');
  });

  it('warns when a running server has logged something', () => {
    const v = toServerView(
      { serverId: 's1', languageId: 'python', extension: 'py', running: true, status: 'running' },
      { log: ['warning: could not find stubs'] },
    );
    expect(v.health).toBe('warning');
    expect(v.status).toBe('none');
  });
});

describe('indicatorFor - the hidden-when-nothing-to-report rule', () => {
  it('returns null for no servers at all', () => {
    expect(indicatorFor([])).toBeNull();
  });

  it('returns null when every server is healthy and silent', () => {
    expect(indicatorFor([
      view({ languageId: 'typescript' }),
      view({ languageId: 'python' }),
    ])).toBeNull();
  });

  it('returns null when every server was cleanly stopped', () => {
    expect(indicatorFor([
      view({ languageId: 'typescript', status: 'stopped' }),
    ])).toBeNull();
  });

  it('does not render anything for a language HARU has no server for', () => {
    expect(unsupportedLanguageIndicator('ex', null).message).toContain('.ex');
    expect(unsupportedLanguageIndicator('ex', null).actionable).toBe(false);
  });
});

describe('indicatorFor - the states that do render', () => {
  it('shows a working indicator while a server starts', () => {
    const ind = indicatorFor([view({ languageId: 'go', serverName: 'gopls', status: 'starting' })])!;
    expect(ind).not.toBeNull();
    expect(ind.tone).toBe('working');
    expect(ind.actionable).toBe(false);
    expect(ind.message).toContain('gopls');
  });

  it('pluralises the working message for several servers', () => {
    const ind = indicatorFor([
      view({ languageId: 'go', serverName: 'gopls', status: 'starting' }),
      view({ languageId: 'rust', serverName: 'rust-analyzer', status: 'starting' }),
    ])!;
    expect(ind.message).toContain('2 language servers');
  });

  /// Zed's exact shape: `activity_indicator.rs:583-585`.
  it('says "Click to show error" on a failure, and names the server', () => {
    const ind = indicatorFor([
      view({
        languageId: 'python', serverName: 'pyright-langserver', status: 'failed',
        health: 'error', error: 'program not found',
      }),
    ])!;
    expect(ind.tone).toBe('error');
    expect(ind.actionable).toBe(true);
    expect(ind.message).toBe('Failed to run pyright-langserver. Click to show error.');
  });

  it('joins several failed server names readably', () => {
    const ind = indicatorFor([
      view({ languageId: 'a', serverName: 'gopls', status: 'failed', health: 'error', error: 'x' }),
      view({ languageId: 'b', serverName: 'clangd', status: 'failed', health: 'error', error: 'x' }),
      view({ languageId: 'c', serverName: 'jdtls', status: 'failed', health: 'error', error: 'x' }),
    ])!;
    expect(ind.message).toBe('Failed to run gopls, clangd and jdtls. Click to show error.');
    expect(ind.label).toBe('LSP 3');
  });

  it('prefers a failure over a starting server', () => {
    const ind = indicatorFor([
      view({ languageId: 'a', serverName: 'gopls', status: 'starting' }),
      view({ languageId: 'b', serverName: 'pyright-langserver', status: 'failed', health: 'error', error: 'x' }),
    ])!;
    expect(ind.tone).toBe('error');
  });

  it('surfaces a warning for a running server that logged', () => {
    const ind = indicatorFor([view({ languageId: 'python', serverName: 'pyright-langserver', health: 'warning' })])!;
    expect(ind.tone).toBe('warn');
    expect(ind.actionable).toBe(true);
    expect(ind.message).toContain('Click to show error.');
  });

  it('falls back to the language id when the server name is unknown', () => {
    const ind = indicatorFor([
      view({ languageId: 'python', serverName: '', status: 'failed', health: 'error', error: 'x' }),
    ])!;
    expect(ind.message).toBe('Failed to run python. Click to show error.');
  });

  it('never leaves a failed server without a message', () => {
    const ind = indicatorFor([
      view({ languageId: 'python', serverName: 'pyright-langserver', status: 'failed', health: 'error', error: null }),
    ])!;
    expect(ind.message).not.toMatch(/Failed to run \.\s/);
    expect(ind.message.length).toBeGreaterThan(0);
  });
});

describe('indicatorFromStatuses', () => {
  it('is null when the project has no servers', () => {
    expect(indicatorFromStatuses([])).toBeNull();
  });

  it('uses the supplied server names and logs', () => {
    const ind = indicatorFromStatuses(
      [{ serverId: 's', languageId: 'python', extension: 'py', running: false, status: 'error', error: 'nope' }],
      { serverNames: { python: 'pyright-langserver' }, logs: { python: ['stderr line'] } },
    )!;
    expect(ind.message).toBe('Failed to run pyright-langserver. Click to show error.');
    expect(ind.extensions).toEqual(['python']);
  });

  it('does not nag on a crash the restart machine is already recovering from', () => {
    const ind = indicatorFromStatuses([
      { serverId: 's', languageId: 'go', extension: 'go', running: false, status: 'restarting' },
    ]);
    expect(ind).not.toBeNull();
    expect(ind!.tone).toBe('working');
    expect(ind!.actionable).toBe(false);
  });
});

describe('boundLog', () => {
  it('drops blank lines', () => {
    expect(boundLog(['a', '', '  ', 'b'])).toEqual(['a', 'b']);
  });

  it('keeps only the tail', () => {
    const lines = Array.from({ length: 100 }, (_, i) => `line ${i}`);
    const tail = boundLog(lines, 10);
    expect(tail).toHaveLength(10);
    expect(tail[0]).toBe('line 90');
    expect(tail[9]).toBe('line 99');
  });

  it('leaves a short log untouched', () => {
    expect(boundLog(['a', 'b'])).toEqual(['a', 'b']);
  });
});

describe('unsupportedLanguageIndicator', () => {
  it('names the server that would serve the language', () => {
    const ind = unsupportedLanguageIndicator('php', {
      label: 'PHP', command: 'intelephense', args: ['--stdio'],
    });
    expect(ind.message).toContain('.php');
    expect(ind.message).toContain('intelephense --stdio');
    expect(ind.tone).toBe('warn');
    expect(ind.actionable).toBe(false);
  });

  it('says plainly when there is no server at all', () => {
    const ind = unsupportedLanguageIndicator('ex', null);
    expect(ind.message).toBe('No language server is configured for .ex files.');
  });

  it('never renders a failure tone for an absent server', () => {
    expect(unsupportedLanguageIndicator('ex', null).tone).not.toBe('error');
  });
});
