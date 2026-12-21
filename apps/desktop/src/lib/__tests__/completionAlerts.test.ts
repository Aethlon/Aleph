import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  BOOT_REPLAY_GRACE_MS,
  NOTIFICATION_LEDGER_MAX_ENTRIES,
  NOTIFICATION_LEDGER_STORAGE_KEY,
  claimNotification,
  claimRecoveryNotices,
  completionNotificationKey,
  groupRecoveryNotices,
  hasSeenNotification,
  isHistoricalNotificationTs,
  markNotificationSeen,
  recoveryNoticeKind,
  recoveryNotificationKey,
  removeRecoveryNoticeFromGroups,
  type RecoveryNoticeItem,
} from '../completionAlerts';

function storedKeys(): string[] {
  const raw = localStorage.getItem(NOTIFICATION_LEDGER_STORAGE_KEY);
  if (!raw) return [];
  const blob = JSON.parse(raw) as { seen: Array<{ k: string; t: number }> };
  return blob.seen.map((entry) => entry.k);
}

describe('notification ledger', () => {
  beforeEach(() => {
    localStorage.clear();
  });

  afterEach(() => {
    vi.restoreAllMocks();
  });

  it('claims each key exactly once and persists it', () => {
    expect(claimNotification('completion:finish:sess-1:seq-101', 1_000)).toBe(true);
    expect(claimNotification('completion:finish:sess-1:seq-101', 2_000)).toBe(false);
    expect(hasSeenNotification('completion:finish:sess-1:seq-101')).toBe(true);
    expect(storedKeys()).toEqual(['completion:finish:sess-1:seq-101']);

    const raw = JSON.parse(localStorage.getItem(NOTIFICATION_LEDGER_STORAGE_KEY) ?? '{}') as {
      v: number;
      seen: Array<{ k: string; t: number }>;
    };
    expect(raw.v).toBe(1);
    expect(raw.seen[0].t).toBe(1_000);
  });

  it('markNotificationSeen settles a key without showing it', () => {
    markNotificationSeen('recovery:abc:sess-9:tools:00:-:def', 5_000);
    expect(hasSeenNotification('recovery:abc:sess-9:tools:00:-:def')).toBe(true);
    expect(claimNotification('recovery:abc:sess-9:tools:00:-:def')).toBe(false);
  });

  it('keeps the ledger bounded, evicting the oldest entries', () => {
    for (let i = 0; i < NOTIFICATION_LEDGER_MAX_ENTRIES + 50; i += 1) {
      expect(claimNotification(`sync-note:${i}:hash`, 1_000 + i)).toBe(true);
    }
    const keys = storedKeys();
    expect(keys).toHaveLength(NOTIFICATION_LEDGER_MAX_ENTRIES);
    expect(keys).not.toContain('sync-note:0:hash');
    expect(keys).toContain(`sync-note:${NOTIFICATION_LEDGER_MAX_ENTRIES + 49}:hash`);
    // The evicted oldest key may claim again; the newest may not.
    expect(claimNotification('sync-note:0:hash')).toBe(true);
    expect(claimNotification(`sync-note:${NOTIFICATION_LEDGER_MAX_ENTRIES + 49}:hash`)).toBe(false);
  });

  it('falls back to an empty ledger on corrupt storage and overwrites it', () => {
    localStorage.setItem(NOTIFICATION_LEDGER_STORAGE_KEY, 'not-json{{{');
    expect(hasSeenNotification('completion:finish:sess-1:seq-1')).toBe(false);
    expect(claimNotification('completion:finish:sess-1:seq-1')).toBe(true);
    expect(storedKeys()).toEqual(['completion:finish:sess-1:seq-1']);
  });

  it('tolerates well-formed JSON with the wrong shape', () => {
    for (const junk of ['42', '"text"', '{"v":99,"seen":"nope"}', '{"seen":[{"k":123}]}']) {
      localStorage.setItem(NOTIFICATION_LEDGER_STORAGE_KEY, junk);
      expect(() => hasSeenNotification('anything')).not.toThrow();
      expect(hasSeenNotification('anything')).toBe(false);
    }
  });

  it('migrates a legacy bare-array ledger instead of dropping it', () => {
    localStorage.setItem(NOTIFICATION_LEDGER_STORAGE_KEY, JSON.stringify(['legacy-key']));
    expect(hasSeenNotification('legacy-key')).toBe(true);
    expect(claimNotification('legacy-key')).toBe(false);
  });

  it('dedupes in memory when storage throws', () => {
    vi.spyOn(Storage.prototype, 'getItem').mockImplementation(() => {
      throw new Error('blocked');
    });
    vi.spyOn(Storage.prototype, 'setItem').mockImplementation(() => {
      throw new Error('blocked');
    });
    expect(claimNotification('completion:finish:sess-mem:seq-7')).toBe(true);
    expect(claimNotification('completion:finish:sess-mem:seq-7')).toBe(false);
    expect(hasSeenNotification('completion:finish:sess-mem:seq-7')).toBe(true);
  });

  it('never stores prompt/response text, paths, or reasons', () => {
    const key = completionNotificationKey({
      outcome: 'finish',
      sessionId: 'sess-secret',
      seq: 77,
      body: 'the user prompt and the agent reply',
    });
    claimNotification(key);
    const recoveryKey = recoveryNotificationKey({
      dir: '/home/person/private-project',
      sessionId: 'sess-2',
      stage: 'tools',
      reason: 'half-applied edit in secret file',
    });
    claimNotification(recoveryKey);

    const raw = localStorage.getItem(NOTIFICATION_LEDGER_STORAGE_KEY) ?? '';
    expect(raw).not.toContain('user prompt');
    expect(raw).not.toContain('private-project');
    expect(raw).not.toContain('secret file');
    expect(key).not.toContain('agent reply');
  });
});

describe('completionNotificationKey', () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it('keys by outcome + session + terminal sequence, so a new run re-alerts', () => {
    const first = completionNotificationKey({ outcome: 'finish', sessionId: 'sess-1', seq: 101 });
    const second = completionNotificationKey({ outcome: 'finish', sessionId: 'sess-1', seq: 102 });
    const failed = completionNotificationKey({ outcome: 'error', sessionId: 'sess-1', seq: 101 });
    expect(first).not.toBe(second);
    expect(first).not.toBe(failed);
    expect(claimNotification(first)).toBe(true);
    expect(claimNotification(second)).toBe(true);
  });

  it('falls back to timestamp, then to a body hash', () => {
    const byTs = completionNotificationKey({ outcome: 'finish', sessionId: 's', tsMs: 1_700_000_000_000 });
    expect(byTs).toContain('ts-1700000000000');
    const byBodyA = completionNotificationKey({ outcome: 'finish', sessionId: 's', body: 'Done.' });
    const byBodyB = completionNotificationKey({ outcome: 'finish', sessionId: 's', body: 'Done.' });
    const byBodyC = completionNotificationKey({ outcome: 'finish', sessionId: 's', body: 'Different.' });
    expect(byBodyA).toBe(byBodyB);
    expect(byBodyA).not.toBe(byBodyC);
    expect(byBodyA).toContain('body-');
  });
});

describe('isHistoricalNotificationTs', () => {
  const bootedAt = 1_800_000_000_000;

  it('classifies pre-boot durable replays as history beyond the grace window', () => {
    expect(isHistoricalNotificationTs(bootedAt - BOOT_REPLAY_GRACE_MS - 1, bootedAt)).toBe(true);
    expect(isHistoricalNotificationTs(bootedAt - 3_600_000, bootedAt)).toBe(true);
  });

  it('treats events inside the grace window and live events as current', () => {
    expect(isHistoricalNotificationTs(bootedAt - 1_000, bootedAt)).toBe(false);
    expect(isHistoricalNotificationTs(bootedAt, bootedAt)).toBe(false);
    expect(isHistoricalNotificationTs(bootedAt + 60_000, bootedAt)).toBe(false);
  });

  it('tolerates epoch seconds and rejects garbage', () => {
    expect(isHistoricalNotificationTs(Math.floor(bootedAt / 1000) - 3_600, bootedAt)).toBe(true);
    expect(isHistoricalNotificationTs(undefined, bootedAt)).toBe(false);
    expect(isHistoricalNotificationTs('nope', bootedAt)).toBe(false);
    expect(isHistoricalNotificationTs(Number.NaN, bootedAt)).toBe(false);
  });
});

describe('recoveryNotificationKey', () => {
  beforeEach(() => {
    localStorage.clear();
  });

  const base = {
    dir: '/work/project-a',
    sessionId: 'sess-42',
    stage: 'tools',
    retryable: false,
    planPending: false,
    planId: null,
    reason: 'workspace may be partly changed',
  };

  it('is stable for the same recovery state and claims exactly once', () => {
    const key = recoveryNotificationKey(base);
    expect(key).toBe(recoveryNotificationKey({ ...base }));
    expect(claimNotification(key)).toBe(true);
    expect(claimNotification(key)).toBe(false);
  });

  it('changes when the recovery state changes, so it may re-alert', () => {
    const key = recoveryNotificationKey(base);
    expect(recoveryNotificationKey({ ...base, retryable: true })).not.toBe(key);
    expect(recoveryNotificationKey({ ...base, planPending: true, planId: 'plan-1' })).not.toBe(key);
    expect(recoveryNotificationKey({ ...base, stage: 'provider' })).not.toBe(key);
    expect(recoveryNotificationKey({ ...base, sessionId: 'sess-43' })).not.toBe(key);
    expect(recoveryNotificationKey({ ...base, dir: '/work/project-b' })).not.toBe(key);
    expect(recoveryNotificationKey({ ...base, planId: 'plan-9' })).not.toBe(key);

    expect(claimNotification(key)).toBe(true);
    expect(claimNotification(recoveryNotificationKey({ ...base, retryable: true }))).toBe(true);
  });

  it('ignores the backend reason text, which is rephrased per launch path', () => {
    // The same waiting run is reported with a different reason by the
    // interrupt path, the review-list path and a failed automatic start.
    // Hashing that text (the old key) minted a fresh key every launch, so
    // dismissing the toast could never settle it.
    const key = recoveryNotificationKey(base);
    for (const reason of [
      "stage 'tools' may have executed tools; leaving the workspace as-is for review",
      "previous run was interrupted at the 'tools' stage; review and resume when ready",
      'resume failed: provider timed out after 30000ms',
      'resume failed: provider timed out after 45000ms',
      '',
    ]) {
      expect(recoveryNotificationKey({ ...base, reason })).toBe(key);
    }
    expect(claimNotification(key)).toBe(true);
    // The rephrased reports are still the already-acknowledged state.
    expect(
      claimNotification(
        recoveryNotificationKey({ ...base, reason: 'resume failed: a different error now' }),
      ),
    ).toBe(false);
  });

  it('hashes the plan id instead of storing it raw', () => {
    const key = recoveryNotificationKey({ ...base, planPending: true, planId: 'plan-secret-1' });
    expect(key).not.toContain('plan-secret-1');
    expect(key).toBe(recoveryNotificationKey({ ...base, planPending: true, planId: 'plan-secret-1' }));
  });
});

describe('grouped recovery notices', () => {
  beforeEach(() => {
    localStorage.clear();
  });

  function notice(
    overrides: Partial<RecoveryNoticeItem> & {
      sessionId: string;
      retryable?: boolean;
      planPending?: boolean;
      planId?: string | null;
    },
  ): RecoveryNoticeItem {
    const dir = overrides.dir ?? '/work/project-a';
    const { sessionId, stage, retryable, planPending, planId } = {
      stage: 'provider',
      retryable: true,
      planPending: false,
      planId: null,
      ...overrides,
    };
    return {
      ...overrides,
      kind: overrides.kind ?? recoveryNoticeKind({ stage, retryable, planPending }),
      dir,
      sessionId,
      stage,
      detail: overrides.detail ?? 'resume failed: provider timed out',
      key:
        overrides.key ??
        recoveryNotificationKey({ dir, sessionId, stage, retryable, planPending, planId }),
    };
  }

  it('classifies kinds the way the copy splits', () => {
    expect(recoveryNoticeKind({ planPending: true, stage: 'tools' })).toBe('plan');
    expect(recoveryNoticeKind({ stage: 'tools', retryable: true })).toBe('tools');
    expect(recoveryNoticeKind({ stage: 'provider', retryable: true })).toBe('retryable');
    expect(recoveryNoticeKind({ stage: 'provider', retryable: false })).toBe('interrupted');
    expect(recoveryNoticeKind({})).toBe('interrupted');
  });

  it('collapses four identical runs into one group of four', () => {
    const items = ['sess-1', 'sess-2', 'sess-3', 'sess-4'].map((sessionId) => notice({ sessionId }));
    const groups = groupRecoveryNotices(items);
    expect(groups).toHaveLength(1);
    expect(groups[0].kind).toBe('retryable');
    expect(groups[0].items.map((item) => item.sessionId)).toEqual([
      'sess-1',
      'sess-2',
      'sess-3',
      'sess-4',
    ]);
  });

  it('groups different runs by kind, keeping each run its own key', () => {
    const items = [
      notice({ sessionId: 'sess-a' }),
      notice({ sessionId: 'sess-b', stage: 'tools' }),
      notice({ sessionId: 'sess-c', dir: '/work/project-b' }),
      notice({ sessionId: 'sess-d', stage: 'provider', retryable: false }),
      notice({ sessionId: 'sess-e', planPending: true, planId: 'plan-1', stage: 'plan' }),
    ];
    const groups = groupRecoveryNotices(items);
    expect(groups.map((group) => group.kind)).toEqual(['retryable', 'tools', 'interrupted', 'plan']);
    expect(groups[0].items.map((item) => item.sessionId)).toEqual(['sess-a', 'sess-c']);
    expect(groups[0].items[0].key).not.toBe(groups[0].items[1].key);
    for (const group of groups) {
      for (const item of group.items) {
        expect(item.key).toContain(item.sessionId);
      }
    }
  });

  it('dedupes a run reported twice in one batch', () => {
    const first = notice({ sessionId: 'sess-1' });
    const groups = groupRecoveryNotices([first, { ...first }, notice({ sessionId: 'sess-2' })]);
    expect(groups).toHaveLength(1);
    expect(groups[0].items).toHaveLength(2);
  });

  it('claims before showing, so a restart never re-shows the same states', () => {
    const items = ['sess-1', 'sess-2', 'sess-3', 'sess-4'].map((sessionId) => notice({ sessionId }));
    expect(claimRecoveryNotices(items)).toHaveLength(4);
    for (const item of items) expect(hasSeenNotification(item.key)).toBe(true);
    // Simulated restart / remount: same states, nothing newly claimed.
    expect(claimRecoveryNotices(items)).toEqual([]);
    // A genuinely changed state (new stage) is a new key and alerts again.
    const changed = notice({ sessionId: 'sess-1', stage: 'tools' });
    expect(claimRecoveryNotices([changed])).toHaveLength(1);
  });

  it('dismissal persists: marking seen settles the key across a remount', () => {
    const items = [notice({ sessionId: 'sess-9' }), notice({ sessionId: 'sess-10' })];
    expect(claimRecoveryNotices(items)).toHaveLength(2);
    // The close button records acknowledgement for every remaining run.
    for (const item of items) markNotificationSeen(item.key);
    expect(claimRecoveryNotices(items)).toEqual([]);
    expect(storedKeys()).toEqual(expect.arrayContaining(items.map((item) => item.key)));
  });

  it('resuming removes exactly one run from its group', () => {
    const items = ['sess-1', 'sess-2', 'sess-3'].map((sessionId) => notice({ sessionId }));
    const groups = groupRecoveryNotices(items);
    const afterOne = removeRecoveryNoticeFromGroups(groups, items[1].key);
    expect(afterOne).toHaveLength(1);
    expect(afterOne[0].items.map((item) => item.sessionId)).toEqual(['sess-1', 'sess-3']);
    // Removing the last runs drops the group entirely.
    const emptied = removeRecoveryNoticeFromGroups(
      removeRecoveryNoticeFromGroups(afterOne, items[0].key),
      items[2].key,
    );
    expect(emptied).toEqual([]);
    // Unknown keys leave the groups untouched.
    expect(removeRecoveryNoticeFromGroups(groups, 'recovery:unknown')).toEqual(groups);
  });

  it('never auto-resumes: grouping and claiming start nothing and carry no action', () => {
    const items = [notice({ sessionId: 'sess-1' })];
    const groups = groupRecoveryNotices(claimRecoveryNotices(items));
    // The notice model has no resume callback or promise: a run only starts
    // when the boot card's explicit Resume button calls the backend.
    expect(Object.keys(items[0]).sort()).toEqual(
      ['dir', 'detail', 'key', 'kind', 'sessionId', 'stage'].sort(),
    );
    expect(groups[0].items[0]).toBe(items[0]);
  });
});
