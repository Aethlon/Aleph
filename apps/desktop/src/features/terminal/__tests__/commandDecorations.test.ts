// OSC 133 command decorations - what the pane header and tab strip show.
//
// The marks themselves are covered in `shellIntegration.test.ts`. What is tested
// here is the layer that turns them into CHROME, where the two failure modes are
// specific: reporting the previous command's text (because the buffer line was
// read before the bytes were rendered) and never clearing a command (because a
// crash never emits a `D` mark), which would label an idle shell as busy
// forever.
import { describe, it, expect, beforeEach, vi } from 'vitest';
import {
  _resetRunningCommands,
  commandTextFromLine,
  createRunningCommandModel,
  runningCommandFor,
  runningCommandsSnapshot,
  setRunningCommand,
  subscribeRunningCommands,
  type ShellIntegrationEvent,
} from '../shellIntegration';

beforeEach(() => {
  _resetRunningCommands();
});

describe('commandTextFromLine', () => {
  it('drops the prompt and keeps the command', () => {
    expect(commandTextFromLine('haru % npm test')).toBe('npm test');
    expect(commandTextFromLine('PS C:\\dev> cargo check')).toBe('cargo check');
    expect(commandTextFromLine('❯ vitest run')).toBe('vitest run');
  });

  it('accepts a buffer line object as xterm hands it over', () => {
    const line = { translateToString: (trim?: boolean) => (trim ? 'pwd' : 'pwd   ') };
    expect(commandTextFromLine(line)).toBe('pwd');
  });

  it('keeps the whole line when there is no prompt separator to split on', () => {
    expect(commandTextFromLine('ls -la')).toBe('ls -la');
  });

  it('splits on the FIRST prompt-shaped separator, redirect or not', () => {
    // A `>` inside a command is indistinguishable from a prompt's `>` without
    // knowing the prompt, so the first one wins. That is acceptable ONLY because
    // the result is a header label: it is never typed back into a shell.
    expect(commandTextFromLine('cmd > out.txt')).toBe('out.txt');
    expect(commandTextFromLine('echo "a > b"')).toBe('b"');
  });

  it('is null for a line that is blank, absent or unusable', () => {
    expect(commandTextFromLine('')).toBeNull();
    expect(commandTextFromLine('   ')).toBeNull();
    expect(commandTextFromLine(null)).toBeNull();
    expect(commandTextFromLine(undefined)).toBeNull();
    expect(commandTextFromLine(42)).toBeNull();
  });
});

describe('createRunningCommandModel', () => {
  const lines: Record<number, string> = { 3: 'PS C:\\dev> npm test', 9: 'PS C:\\dev> done' };
  const model = () => createRunningCommandModel((line) => lines[line] ?? null);

  it('reports the command named by a C mark', () => {
    expect(model().apply({ type: 'command', line: 3 })).toBe('npm test');
  });

  it('clears the command when the command finishes', () => {
    const m = model();
    m.apply({ type: 'command', line: 3 });
    expect(m.apply({ type: 'done', exitCode: 0 })).toBeNull();
  });

  it('clears on a fresh prompt, so a shell that crashed does not stay busy', () => {
    const m = model();
    m.apply({ type: 'command', line: 3 });
    expect(m.apply({ type: 'prompt' })).toBeNull();
  });

  it('reports nothing for a C mark with no line number', () => {
    expect(model().apply({ type: 'command', line: null })).toBeNull();
  });

  it('reports nothing for a C mark whose line is no longer in the buffer', () => {
    expect(model().apply({ type: 'command', line: 999 })).toBeNull();
  });

  it('leaves the current command alone for marks that carry no command', () => {
    const m = model();
    m.apply({ type: 'command', line: 3 });
    // `B` (output begins) and `A` (prompt about to be drawn) say nothing about
    // which command is running.
    const afterB = m.apply({ type: 'input-start' } as ShellIntegrationEvent);
    expect(afterB).toBe('npm test');
  });

  it('does not resurrect an old command when a new mark names an unreadable line', () => {
    const m = model();
    m.apply({ type: 'command', line: 3 });
    expect(m.apply({ type: 'command', line: 999 })).toBeNull();
  });
});

describe('the running-command registry', () => {
  it('publishes, reads back, and clears', () => {
    setRunningCommand('tab-1', 'cargo check');
    expect(runningCommandFor('tab-1')).toBe('cargo check');
    setRunningCommand('tab-1', null);
    expect(runningCommandFor('tab-1')).toBeNull();
  });

  it('trims, and treats a blank command as a clear', () => {
    setRunningCommand('tab-1', '  npm test  ');
    expect(runningCommandFor('tab-1')).toBe('npm test');
    setRunningCommand('tab-1', '   ');
    expect(runningCommandFor('tab-1')).toBeNull();
  });

  it('notifies subscribers on a change and not on a no-op', () => {
    const seen: number[] = [];
    const off = subscribeRunningCommands(() => seen.push(1));
    setRunningCommand('tab-1', 'npm test');
    setRunningCommand('tab-1', 'npm test'); // identical: no event
    setRunningCommand('tab-1', null);
    expect(seen).toHaveLength(2);
    off();
    setRunningCommand('tab-2', 'ls');
    expect(seen).toHaveLength(2);
  });

  it('keeps panes independent', () => {
    setRunningCommand('a', 'one');
    setRunningCommand('b', 'two');
    expect(runningCommandsSnapshot()).toEqual({ a: 'one', b: 'two' });
    setRunningCommand('a', null);
    expect(runningCommandsSnapshot()).toEqual({ b: 'two' });
  });

  it('survives a subscriber that throws - one bad pane must not break the rest', () => {
    const offBad = subscribeRunningCommands(() => {
      throw new Error('boom');
    });
    const good = vi.fn();
    const offGood = subscribeRunningCommands(good);
    expect(() => setRunningCommand('a', 'ls')).not.toThrow();
    expect(good).toHaveBeenCalled();
    offBad();
    offGood();
  });
});
