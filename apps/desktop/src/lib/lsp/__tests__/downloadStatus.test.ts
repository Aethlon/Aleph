/**
 * The `lsp-dl-status` reducer.
 *
 * The interesting case is the one the wire cannot express. The event carries
 * `{ id, phase, version, error }` and no request identity, so a late
 * `Downloading` from an attempt that has already been overtaken is
 * indistinguishable from one belonging to the current attempt. Honouring it
 * would move a settled request back into progress, and nothing would ever close
 * it again — the exact silent-hang this state machine exists to prevent.
 *
 * So the rule is terminal stickiness: `Ready` and `Failed` absorb in-flight
 * events, the discarded line is kept in the log, and the only way back out of a
 * terminal state is `beginInstallRequest`, which is what a deliberate user
 * retry calls.
 */
import { describe, it, expect } from 'vitest';
import {
  beginInstallRequest,
  isInstallInFlight,
  isInstallTerminal,
  markNotInstalled,
  reduceDownloadStatus,
  reduceInstallMap,
  type LspInstallState,
} from '../autoInstall';

const PYRIGHT = { id: 'python', phase: 'Downloading', version: '1.1.414' };

function requested(id = 'python'): LspInstallState {
  return beginInstallRequest(undefined, id, 'auto-install');
}

describe('beginInstallRequest', () => {
  it('opens a request in the first in-flight phase, with a fresh id', () => {
    const s = requested();
    expect(s.phase).toBe('CheckingForUpdate');
    expect(s.requestId).toBe(1);
    expect(s.error).toBeNull();
    expect(s.version).toBeNull();
    expect(s.log.join('\n')).toContain('auto-install');
  });

  it('bumps the request id so a retry is distinguishable from the attempt it supersedes', () => {
    const first = requested();
    const second = beginInstallRequest(first, 'python', 'user retry');
    expect(second.requestId).toBe(2);
    expect(second.log).toContain('user retry');
  });

  it('is the only way out of a terminal state', () => {
    const failed = reduceDownloadStatus(requested(), { id: 'python', phase: 'Failed', error: 'no network' });
    expect(isInstallTerminal(failed!.phase)).toBe(true);
    // An in-flight event cannot reopen it...
    expect(reduceDownloadStatus(failed, { id: 'python', phase: 'Downloading' })!.phase).toBe('Failed');
    // ...but asking for a new request can.
    expect(beginInstallRequest(failed, 'python', 'user retry').phase).toBe('CheckingForUpdate');
  });
});

describe('reduceDownloadStatus - the happy path', () => {
  it('walks CheckingForUpdate ? Downloading ? Installing ? Ready', () => {
    let s = requested();
    s = reduceDownloadStatus(s, { id: 'python', phase: 'CheckingForUpdate' })!;
    s = reduceDownloadStatus(s, PYRIGHT)!;
    expect(s.phase).toBe('Downloading');
    expect(s.version).toBe('1.1.414');
    s = reduceDownloadStatus(s, { id: 'python', phase: 'Installing' })!;
    expect(s.phase).toBe('Installing');
    s = reduceDownloadStatus(s, { id: 'python', phase: 'Ready', version: '1.1.414' })!;
    expect(s.phase).toBe('Ready');
    expect(s.error).toBeNull();
  });

  it('records the reason on a failure and never leaves it blank', () => {
    const s = reduceDownloadStatus(requested(), { id: 'python', phase: 'Failed' })!;
    expect(s.phase).toBe('Failed');
    // A failure with no reason is the silence the whole module exists to stop.
    expect(s.error).toBeTruthy();
    expect(s.error).toContain('python');
  });

  it('keeps a bounded log, newest last', () => {
    let s = requested();
    for (let i = 0; i < 80; i++) s = reduceDownloadStatus(s, { id: 'python', phase: 'Downloading' })!;
    expect(s.log.length).toBeLessThanOrEqual(40);
  });
});

describe('reduceDownloadStatus - a stale event for a superseded request', () => {
  it('does not reopen a FAILED request with a late Downloading', () => {
    // This is the shape of the bug: the user clicks Retry, the first attempt's
    // buffered progress event arrives late, and the chip goes back to spinning
    // over a download that has already stopped happening.
    const failed = reduceDownloadStatus(requested(), {
      id: 'python',
      phase: 'Failed',
      error: 'connect ETIMEDOUT',
    })!;
    const late = reduceDownloadStatus(failed, {
      id: 'python',
      phase: 'Downloading',
      version: '1.1.414',
    })!;
    expect(late.phase).toBe('Failed');
    expect(late.error).toBe('connect ETIMEDOUT');
    // The version a late event carried must not overwrite the settled one.
    expect(late.version).toBeNull();
  });

  it('keeps the discarded line in the log rather than losing the evidence', () => {
    const failed = reduceDownloadStatus(requested(), { id: 'python', phase: 'Failed', error: 'x' })!;
    const late = reduceDownloadStatus(failed, { id: 'python', phase: 'Downloading' })!;
    expect(late.log.some((l) => l.includes('superseded'))).toBe(true);
    // The failure that settled the request is still in the log: discarding the
    // late event must not discard the reason.
    expect(late.log.some((l) => l.includes('Failed') && l.includes('x'))).toBe(true);
  });

  it('does not reopen a READY request either', () => {
    const ready = reduceDownloadStatus(requested(), { id: 'python', phase: 'Ready', version: '1.1.414' })!;
    expect(reduceDownloadStatus(ready, { id: 'python', phase: 'Installing' })!.phase).toBe('Ready');
  });

  it('does not reopen a READY request on a trailing installer log line', () => {
    // `output` is `Installing`, and an installer can emit one after its own `done`
    // — a flushed final line, a deprecation warning on the way out. Honoured as a
    // transition it would put the chip back to "Installing" over an install that
    // is finished, with nothing left to close it. This is the same
    // superseded-request rule as a late `Downloading`, reached through the
    // one-click adapter.
    const ready = reduceDownloadStatus(
      reduceDownloadStatus(requested('json'), { id: 'json', phase: 'Installing' })!,
      { id: 'json', phase: 'Ready' },
    )!;
    const late = reduceDownloadStatus(ready, { id: 'json', phase: 'Installing', error: 'npm warn deprecated' })!;
    expect(late.phase).toBe('Ready');
    expect(late.error, 'a Ready state never keeps an error').toBeNull();
    expect(late.log.some((l) => l.includes('superseded'))).toBe(true);
  });

  it('monotonically walks the one-click stages without oscillating', () => {
    // `output` is a per-log-line event, so many of them arrive in a row. The
    // phase has to stay put rather than flip between two in-flight values.
    let s = reduceDownloadStatus(requested('json'), { id: 'json', phase: 'CheckingForUpdate' })!;
    for (let i = 0; i < 50; i++) s = reduceDownloadStatus(s, { id: 'json', phase: 'Installing' })!;
    expect(s.phase).toBe('Installing');
    expect(isInstallInFlight(s.phase)).toBe(true);
  });

  it('keeps the first failure: a repeat is not new information', () => {
    const failed = reduceDownloadStatus(requested(), {
      id: 'python',
      phase: 'Failed',
      error: 'first reason',
    })!;
    const again = reduceDownloadStatus(failed, { id: 'python', phase: 'Failed', error: 'second reason' })!;
    expect(again.error).toBe('first reason');
  });

  it('does not let a second language\'s event touch this one', () => {
    const s = requested('python');
    const other = reduceDownloadStatus(s, { id: 'rust', phase: 'Failed', error: 'x' })!;
    expect(other).toBe(s);
  });

  it('ignores an event for a language HARU never asked about', () => {
    expect(reduceDownloadStatus(undefined, { id: 'python', phase: 'Downloading' })).toBeUndefined();
  });

  it('ignores a phase the contract does not define rather than guessing', () => {
    const s = requested();
    expect(reduceDownloadStatus(s, { id: 'python', phase: 'Extracting' })).toBe(s);
    expect(reduceDownloadStatus(s, { id: 'python', phase: '' })).toBe(s);
  });

  it('survives a malformed event', () => {
    const s = requested();
    expect(reduceDownloadStatus(s, undefined as never)).toBe(s);
    expect(reduceDownloadStatus(s, { id: '', phase: 'Downloading' })).toBe(s);
  });
});

describe('markNotInstalled', () => {
  it('is a settled state with the sentence that explains it', () => {
    const s = markNotInstalled(requested(), 'php', 'intelephense is not installed. Run: npm install -g intelephense');
    expect(s.phase).toBe('NotInstalled');
    expect(isInstallInFlight(s.phase)).toBe(false);
    expect(isInstallTerminal(s.phase)).toBe(false);
    expect(s.error).toContain('npm install -g intelephense');
  });
});

describe('reduceInstallMap', () => {
  it('folds one language without disturbing the others', () => {
    const map = new Map([['python', requested('python')], ['php', markNotInstalled(undefined, 'php', 'run npm i -g intelephense')]]);
    const next = reduceInstallMap(map, { id: 'python', phase: 'Downloading', version: '1.1.414' });
    expect(next).not.toBe(map);
    expect(next.get('python')?.phase).toBe('Downloading');
    expect(next.get('php')?.phase).toBe('NotInstalled');
  });

  it('returns the same map when nothing changed, so no re-render is caused', () => {
    const map = new Map([['python', requested('python')]]);
    expect(reduceInstallMap(map, { id: 'python', phase: 'Nonsense' })).toBe(map);
    expect(reduceInstallMap(map, { id: 'rust', phase: 'Downloading' })).toBe(map);
  });
});
