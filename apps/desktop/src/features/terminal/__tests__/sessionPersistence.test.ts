// Terminal session persistence - what a "restored" terminal actually is.
//
// The contract under test is honesty. A PTY is a live kernel object: when the
// app exits, the shell, its children and its in-memory state die with it. So a
// restored tab is a NEW shell in the OLD directory with the OLD buffer painted
// back in, and the UI has to say exactly that. These tests fail if the model
// ever starts implying the process came back.
import { describe, it, expect, beforeEach } from 'vitest';
import {
  MAX_RESTORED_TERMINAL_TABS,
  PTY_KEY,
  SCROLLBACK_KEY,
  TERMINAL_SESSION_STALE_MS,
  _resetPtyOwners,
  clearRestored,
  deserializeTerminalSession,
  hasStoredScrollback,
  isRestored,
  isStaleRestoredSession,
  markRestored,
  registerTerminalPty,
  restorationNotice,
  restorationSummary,
  restoredTabIds,
  selectRestoredTerminalSessions,
  serializeTerminalSession,
  terminalTabForPty,
  unregisterTerminalPty,
} from '../sessionPersistence';
import type { TerminalTab } from '../../../store/types';

const tab = (over: Partial<TerminalTab> = {}): TerminalTab => ({
  id: 'term-1',
  title: 'build',
  cwd: 'C:/dev/haru/frontend',
  shell: 'pwsh.exe',
  created_at: 1_000,
  last_active: 2_000,
  ...over,
});

beforeEach(() => {
  localStorage.clear();
  clearRestored();
  _resetPtyOwners();
});

describe('serializeTerminalSession', () => {
  it('records the project root and the shell own directory separately', () => {
    const record = serializeTerminalSession(tab(), 'C:/dev/haru');
    // The project's database owns the row; the tab's own cwd is the data in it.
    expect(record.project_dir).toBe('C:/dev/haru');
    expect(record.cwd).toBe('C:/dev/haru/frontend');
  });

  it('records the geometry, and survives a nonsense one', () => {
    expect(serializeTerminalSession(tab(), 'C:/p', { rows: 40, cols: 120 }).rows).toBe(40);
    const broken = serializeTerminalSession(tab(), 'C:/p', { rows: Number.NaN, cols: -3 });
    expect(broken.rows).toBe(24);
    expect(broken.cols).toBe(80);
  });

  it('keeps the shell, so a restored terminal does not silently change shell', () => {
    expect(serializeTerminalSession(tab(), 'C:/p').shell).toBe('pwsh.exe');
    expect(serializeTerminalSession(tab({ shell: undefined }), 'C:/p').shell).toBeNull();
  });
});

describe('deserializeTerminalSession', () => {
  const record = (over: Record<string, unknown> = {}) => ({
    id: 'term-1',
    project_dir: 'C:/dev/haru',
    cwd: 'C:/dev/haru/frontend',
    shell: 'pwsh.exe',
    title: 'build',
    rows: 40,
    cols: 120,
    created_at: 1_000,
    last_active: 2_000,
    cwd_exists: true,
    ...over,
  });

  it('rejects a record that cannot produce a tab at all', () => {
    expect(deserializeTerminalSession(null, 'C:/p')).toBeNull();
    expect(deserializeTerminalSession({ cwd: 'C:/p' }, 'C:/p')).toBeNull();
    expect(deserializeTerminalSession({ id: '' }, 'C:/p')).toBeNull();
  });

  it('restores identity, title, shell, directory and geometry', () => {
    const restored = deserializeTerminalSession(record(), 'C:/dev/haru');
    expect(restored?.tab).toMatchObject({
      id: 'term-1',
      title: 'build',
      shell: 'pwsh.exe',
      cwd: 'C:/dev/haru/frontend',
    });
    expect(restored?.geometry).toEqual({ rows: 40, cols: 120 });
  });

  it('always reports the process as lost - it never can be', () => {
    const restored = deserializeTerminalSession(record(), 'C:/dev/haru');
    // Typed as the literal `true` so a caller cannot treat a restored tab as a
    // live continuation of the old shell.
    expect(restored?.degraded.processLost).toBe(true);
  });

  it('spawns in the project root, and says so, when the directory is gone', () => {
    const restored = deserializeTerminalSession(
      record({ cwd: 'D:/deleted/place', cwd_exists: false }),
      'C:/dev/haru',
    );
    expect(restored?.degraded.cwdRestored).toBe(false);
    expect(restored?.degraded.spawnCwd).toBe('C:/dev/haru');
    // The in-memory cwd must be where the shell will ACTUALLY start, or the tab
    // strip's badge would lie about the shell.
    expect(restored?.tab.cwd).toBe('C:/dev/haru');
    expect(restorationNotice(restored!.degraded)).toMatch(/Previous directory is gone/);
  });

  it('reports whether a scrollback snapshot exists to replay', () => {
    const none = deserializeTerminalSession(record(), 'C:/dev/haru');
    expect(none?.degraded.scrollback).toBe('none');

    localStorage.setItem(SCROLLBACK_KEY('term-1'), 'snapshot');
    expect(hasStoredScrollback('term-1')).toBe(true);
    const withScrollback = deserializeTerminalSession(record(), 'C:/dev/haru');
    expect(withScrollback?.degraded.scrollback).toBe('restored');
  });

  it('falls back to sane geometry and timestamps on a partial record', () => {
    const restored = deserializeTerminalSession({ id: 'term-9' }, 'C:/p');
    expect(restored?.geometry).toEqual({ rows: 24, cols: 80 });
    expect(restored?.tab.title).toBe('Terminal');
    expect(restored?.tab.created_at).toBeGreaterThan(0);
    // No directory and no `cwd_exists` means the backend did not vouch for it.
    expect(restored?.degraded.cwdRestored).toBe(false);
  });
});

describe('the sentences the pane shows', () => {
  const degraded = (over: Partial<ReturnType<typeof deserializeTerminalSession> extends never ? never : {
    processLost: true;
    cwdRestored: boolean;
    spawnCwd: string;
    scrollback: 'restored' | 'none';
  }> = {}) => ({
    processLost: true as const,
    cwdRestored: true,
    spawnCwd: 'C:/dev/haru/frontend',
    scrollback: 'restored' as const,
    ...over,
  });

  it('never claims the process survived', () => {
    const notice = restorationNotice(degraded());
    expect(notice).toMatch(/The previous process did not survive the restart/);
    expect(notice).toMatch(/Shell restarted in C:\/dev\/haru\/frontend/);
    expect(notice).toMatch(/scrollback below is a snapshot, not a live process/);
  });

  it('names the missing snapshot instead of implying there is one', () => {
    const notice = restorationNotice(degraded({ scrollback: 'none' }));
    expect(notice).toMatch(/no scrollback snapshot was saved/);
  });

  it('the short form says what was kept and what was lost', () => {
    expect(restorationSummary(degraded())).toBe('restarted · cwd kept');
    expect(restorationSummary(degraded({ cwdRestored: false }))).toBe('restarted · cwd lost');
  });
});

describe('the restored-tab registry', () => {
  it('records, reads back, and forgets individually or wholesale', () => {
    markRestored(['a', 'b']);
    expect(isRestored('a')).toBe(true);
    expect(restoredTabIds().sort()).toEqual(['a', 'b']);
    clearRestored('a');
    expect(isRestored('a')).toBe(false);
    expect(isRestored('b')).toBe(true);
    clearRestored();
    expect(restoredTabIds()).toEqual([]);
  });
});

describe('boot restore selection', () => {
  const NOW = 1_700_000_000_000;
  const session = (over: Record<string, unknown> = {}) => {
    const restored = deserializeTerminalSession(
      {
        id: 'term-1',
        project_dir: 'C:/dev/haru',
        cwd: 'C:/dev/haru/frontend',
        shell: 'pwsh.exe',
        title: 'build',
        rows: 40,
        cols: 120,
        created_at: NOW - 10_000,
        last_active: NOW - 5_000,
        cwd_exists: true,
        ...over,
      },
      'C:/dev/haru',
    );
    if (!restored) throw new Error('fixture session failed to deserialize');
    return restored;
  };

  it('restores at most one tab: the preferred (last active) one', () => {
    const sessions = [
      session({ id: 't1', last_active: NOW - 1_000 }),
      session({ id: 't2', last_active: NOW - 9_000 }),
      session({ id: 't3', last_active: NOW - 2_000 }),
    ];
    const { keep, prune } = selectRestoredTerminalSessions(sessions, {
      preferredActiveId: 't2',
      now: NOW,
    });
    expect(MAX_RESTORED_TERMINAL_TABS).toBe(1);
    expect(keep.map((s) => s.tab.id)).toEqual(['t2']);
    expect(prune.map((s) => s.tab.id).sort()).toEqual(['t1', 't3']);
  });

  it('falls back to the most recently active tab without a preference', () => {
    const sessions = [
      session({ id: 't1', last_active: NOW - 9_000 }),
      session({ id: 't2', last_active: NOW - 1_000 }),
    ];
    const { keep } = selectRestoredTerminalSessions(sessions, { now: NOW });
    expect(keep.map((s) => s.tab.id)).toEqual(['t2']);
  });

  it('prunes a dead session whose cwd is gone, even if it was preferred', () => {
    const dead = deserializeTerminalSession(
      {
        id: 'gone',
        project_dir: 'C:/dev/haru',
        cwd: 'D:/deleted/place',
        title: 'old',
        created_at: NOW - 10_000,
        last_active: NOW - 1_000,
        cwd_exists: false,
      },
      'C:/dev/haru',
    );
    if (!dead) throw new Error('fixture failed');
    expect(isStaleRestoredSession(dead, NOW)).toBe(true);
    const { keep, prune } = selectRestoredTerminalSessions([dead], {
      preferredActiveId: 'gone',
      now: NOW,
    });
    expect(keep).toEqual([]);
    expect(prune.map((s) => s.tab.id)).toEqual(['gone']);
  });

  it('prunes a stale session idle beyond the stale window', () => {
    const stale = session({
      id: 'stale',
      last_active: NOW - TERMINAL_SESSION_STALE_MS - 1,
      created_at: NOW - TERMINAL_SESSION_STALE_MS - 10_000,
    });
    expect(isStaleRestoredSession(stale, NOW)).toBe(true);
    const fresh = session({ id: 'fresh', last_active: NOW - 1_000 });
    const { keep, prune } = selectRestoredTerminalSessions([stale, fresh], { now: NOW });
    expect(keep.map((s) => s.tab.id)).toEqual(['fresh']);
    expect(prune.map((s) => s.tab.id)).toEqual(['stale']);
  });

  it('prunes duplicate ids, keeping the first occurrence', () => {
    const first = session({ id: 'dup', title: 'first', last_active: NOW - 1_000 });
    const second = session({ id: 'dup', title: 'second', last_active: NOW - 500 });
    const { keep, prune } = selectRestoredTerminalSessions([first, second], { now: NOW });
    expect(keep.map((s) => s.tab.title)).toEqual(['first']);
    expect(prune.map((s) => s.tab.title)).toEqual(['second']);
  });

  it('keeps nothing when the limit is zero', () => {
    const { keep, prune } = selectRestoredTerminalSessions([session()], { limit: 0, now: NOW });
    expect(keep).toEqual([]);
    expect(prune).toHaveLength(1);
  });
});

describe('storage keys', () => {
  it('are namespaced and per-tab', () => {
    expect(SCROLLBACK_KEY('t1')).toBe('haru:terminal-scrollback:t1');
    expect(PTY_KEY('t1')).toBe('haru:terminal-pty:t1');
  });
});

describe('the live PTY -> tab registry', () => {
  it('records, reads back and forgets', () => {
    expect(terminalTabForPty('pty-1')).toBeNull();
    registerTerminalPty('tab-1', 'pty-1');
    expect(terminalTabForPty('pty-1')).toBe('tab-1');
    unregisterTerminalPty('pty-1');
    expect(terminalTabForPty('pty-1')).toBeNull();
  });

  it('ignores empty ids', () => {
    registerTerminalPty('', 'pty-1');
    unregisterTerminalPty(null);
    expect(terminalTabForPty(undefined)).toBeNull();
  });
});
