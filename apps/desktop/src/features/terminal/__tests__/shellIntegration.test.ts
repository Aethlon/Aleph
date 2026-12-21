// Shell integration - recovering OSC 133 prompt marks out of the PTY stream.
//
// The parser has to survive the real hazard: a sequence split across two reads.
// Dropping the partial tail loses the exit code (the pane then shows a command
// as still running), and buffering the WHOLE text would stall the terminal. The
// text is never modified - the caller forwards the same string to xterm after
// this has seen it.
import { describe, it, expect } from 'vitest';
import {
  createCommandBlockTracker,
  createShellIntegrationParser,
  exitCodeLabel,
} from '../shellIntegration';

const ESC = '\x1b';
const BEL = '\x07';
const ST = `${ESC}\\`;
// The wire form, exactly as the backend's PowerShell/bash/zsh snippets and
// iTerm/VS Code write it: `ESC ] 133 ; <code> [ ; <params> ] <terminator>`.
const A = `${ESC}]133;A${BEL}`;
const B = `${ESC}]133;B${BEL}`;
const C = (line: number) => `${ESC}]133;C;${line}${BEL}`;
const D = (code: number) => `${ESC}]133;D;${code}${BEL}`;

describe('the OSC 133 parser', () => {
  it('recognises all four marks, in both terminators', () => {
    const parser = createShellIntegrationParser();
    expect(parser.feed(A)).toEqual([{ type: 'prompt' }]);
    expect(parser.feed(B)).toEqual([{ type: 'input-start' }]);
    expect(parser.feed(`${ESC}]133;A${ST}`)).toEqual([{ type: 'prompt' }]);
    expect(parser.feed(C(12))).toEqual([{ type: 'command', line: 12 }]);
    expect(parser.feed(D(0))).toEqual([{ type: 'done', exitCode: 0 }]);
  });

  it('reads a full prompt-command-prompt cycle in one chunk', () => {
    const parser = createShellIntegrationParser();
    expect(parser.feed(`PS C:\\repo>${A}${C(1)}${ST}output${D(0)}${BEL}`)).toEqual([
      { type: 'prompt' },
      { type: 'command', line: 1 },
      { type: 'done', exitCode: 0 },
    ]);
  });

  it('holds back a sequence that straddles two reads', () => {
    const parser = createShellIntegrationParser();
    const whole = D(130);
    // The first read stops in the middle of the introducer.
    expect(parser.feed(whole.slice(0, 4))).toEqual([]);
    expect(parser.pending()).toBe(whole.slice(0, 4));
    // The second read completes it - the exit code is not lost.
    expect(parser.feed(whole.slice(4))).toEqual([{ type: 'done', exitCode: 130 }]);
    expect(parser.pending()).toBe('');
  });

  it('holds back a half-received introducer, not the whole stream', () => {
    const parser = createShellIntegrationParser();
    expect(parser.feed('normal output ')).toEqual([]);
    expect(parser.pending()).toBe('');
    expect(parser.feed(`${ESC}]13`)).toEqual([]);
    expect(parser.pending()).toBe(`${ESC}]13`);
    expect(parser.feed(`3;D;2${BEL}`)).toEqual([{ type: 'done', exitCode: 2 }]);
  });

  it('never buffers more than a bounded tail, whatever the stream does', () => {
    const parser = createShellIntegrationParser();
    parser.feed(`${ESC}]133;`);
    const flood = 'x'.repeat(500);
    expect(parser.feed(flood)).toEqual([]);
    expect(parser.pending().length).toBeLessThanOrEqual(64);
  });

  it('emits nothing for text with no marks at all', () => {
    const parser = createShellIntegrationParser();
    expect(parser.feed('ls -la\r\ntotal 0\r\n')).toEqual([]);
    expect(parser.pending()).toBe('');
  });

  it('ignores an unrecognised 133 code rather than mis-reading it', () => {
    const parser = createShellIntegrationParser();
    expect(parser.feed(`${ESC}]133;E;0${BEL}`)).toEqual([]);
    expect(parser.feed(A)).toEqual([{ type: 'prompt' }]);
  });

  it('reports an unreadable parameter as null instead of NaN', () => {
    const parser = createShellIntegrationParser();
    expect(parser.feed(`${ESC}]133;D;${BEL}`)).toEqual([{ type: 'done', exitCode: null }]);
    expect(parser.feed(`${ESC}]133;C;x${BEL}`)).toEqual([{ type: 'command', line: null }]);
  });

  it('tolerates an emitter that omits the introducer separator', () => {
    const parser = createShellIntegrationParser();
    expect(parser.feed(`${ESC}]133A${BEL}`)).toEqual([{ type: 'prompt' }]);
    expect(parser.feed(`${ESC}]133D;9${BEL}`)).toEqual([{ type: 'done', exitCode: 9 }]);
  });

  it('handles an empty read without disturbing the pending tail', () => {
    const parser = createShellIntegrationParser();
    const whole = D(1);
    parser.feed(whole.slice(0, 3));
    expect(parser.feed('')).toEqual([]);
    expect(parser.pending()).toBe(whole.slice(0, 3));
  });
});

describe('the command-block tracker', () => {
  it('closes a block on the done mark and records the exit code', () => {
    const tracker = createCommandBlockTracker();
    tracker.start(10);
    tracker.apply({ type: 'done', exitCode: 1 }, 14);
    expect(tracker.open()).toBeNull();
    expect(tracker.last()).toMatchObject({ startLine: 10, endLine: 14, exitCode: 1 });
  });

  it('a prompt with no done still closes the block, so no decoration runs away', () => {
    const tracker = createCommandBlockTracker();
    tracker.start(3);
    tracker.apply({ type: 'prompt' }, 9);
    expect(tracker.last()).toMatchObject({ startLine: 3, endLine: 9, exitCode: null });
  });

  it('a C mark without a preceding start opens a block at the cursor', () => {
    const tracker = createCommandBlockTracker();
    tracker.apply({ type: 'command', line: 7 }, 20);
    expect(tracker.open()).toMatchObject({ startLine: 20, reportedLine: 7 });
  });

  it('keeps only the last block and leaves none open after a cycle', () => {
    const tracker = createCommandBlockTracker();
    tracker.start(0);
    tracker.apply({ type: 'done', exitCode: 0 }, 1);
    tracker.start(2);
    tracker.apply({ type: 'done', exitCode: 0 }, 3);
    expect(tracker.last()).toMatchObject({ startLine: 2, endLine: 3 });
    expect(tracker.open()).toBeNull();
  });

  it('ignores input-start, which carries no block boundary', () => {
    const tracker = createCommandBlockTracker();
    tracker.start(5);
    tracker.apply({ type: 'input-start' }, 5);
    expect(tracker.open()).toMatchObject({ startLine: 5 });
  });
});

describe('exitCodeLabel', () => {
  it('says exit 0 only for a real zero', () => {
    expect(exitCodeLabel(0)).toBe('exit 0');
    expect(exitCodeLabel(1)).toBe('exit 1');
    // "no report yet" must never render as success.
    expect(exitCodeLabel(null)).toBeNull();
    expect(exitCodeLabel(undefined)).toBeNull();
  });
});
