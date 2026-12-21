/**
 * The name mapping, asserted against the backend registry mirror.
 *
 * A wrong name here is invisible in production: `listen()` resolves with a
 * clean unsubscribe function and simply never fires. So these are the tests
 * that must never be "simplified" into a single happy-path example - the
 * properties (idempotence, colon preservation, exact round-trip over every
 * registered name) are what actually protect the 27 live call sites.
 */
import { describe, expect, it } from 'vitest';
import { ALL, tauriName } from '../../agent/stream/event-names';
import { toBusName, toTauriName, toWireName } from '../wire-names';

describe('toTauriName', () => {
  it('rewrites a dotted bus name to the wire form', () => {
    expect(toTauriName('session.tool.blocked')).toBe('session-tool-blocked');
    expect(toTauriName('world.session.upsert')).toBe('world-session-upsert');
    expect(toTauriName('background.job.cancelled')).toBe('background-job-cancelled');
  });

  it('leaves an already-hyphenated wire name untouched', () => {
    // `harness-bridge.ts` and `worldStore.ts` pass exactly these strings.
    expect(toTauriName('session-tool-blocked')).toBe('session-tool-blocked');
    expect(toTauriName('world-session-upsert')).toBe('world-session-upsert');
  });

  it('is idempotent', () => {
    for (const name of ['session.tool.blocked', 'haru:search.hits', 'agent-stream:error', 'session-tool-blocked']) {
      const once = toTauriName(name);
      expect(toTauriName(once)).toBe(once);
    }
  });

  it('preserves colons: they are load-bearing, not separators', () => {
    // `LivePreview` and `lib/api/workspaceSearch.ts` match this exact string.
    // Rewriting the colon to a hyphen would deliver nothing and look like a
    // backend that "had no results".
    expect(toTauriName('haru:search.hits')).toBe('haru:search-hits');
    expect(toTauriName('haru:search.progress')).toBe('haru:search-progress');
    expect(toTauriName('haru:first-run')).toBe('haru:first-run');
  });

  it('preserves underscores for the same reason', () => {
    expect(toTauriName('session.tool.approval_pending')).toBe('session-tool-approval_pending');
  });

  it('leaves the dot-free legacy family alone', () => {
    for (const name of ['agent-stream:text_delta', 'agent-stream:sub_agent_progress', 'agent-stream:error']) {
      expect(toTauriName(name)).toBe(name);
    }
  });

  it('agrees with the backend mirror for every registered name', () => {
    for (const bus of ALL) {
      expect(toTauriName(bus)).toBe(tauriName(bus));
    }
  });

  it('round-trips every registered name back to its bus form', () => {
    for (const bus of ALL) {
      expect(toBusName(toTauriName(bus))).toBe(bus);
    }
  });
});

describe('toBusName', () => {
  it('passes a dotted bus name through', () => {
    expect(toBusName('session.tool.blocked')).toBe('session.tool.blocked');
    expect(toBusName('haru:search.hits')).toBe('haru:search.hits');
  });

  it('reverses a hyphenated wire name using the registry, not a guess', () => {
    expect(toBusName('session-tool-blocked')).toBe('session.tool.blocked');
    expect(toBusName('world-dag-update')).toBe('world.dag.update');
    expect(toBusName('haru:search-hits')).toBe('haru:search.hits');
  });

  it('never guesses at an unregistered name with hyphens', () => {
    // A hyphenated name that is NOT a dotted bus name's wire form. Blanking
    // every `-` for a `.` here would corrupt the dynamic families, whose ids
    // are embedded in the name.
    expect(toBusName('pty-data-abc123')).toBe('pty-data-abc123');
    expect(toBusName('orchestrator:42')).toBe('orchestrator:42');
    expect(toBusName('terminal:output:abc')).toBe('terminal:output:abc');
    expect(toBusName('session-step-endd')).toBe('session-step-endd');
  });

  it('is idempotent', () => {
    for (const name of ['session-tool-blocked', 'haru:search-hits', 'pty-data-x', 'session.tool.blocked']) {
      const once = toBusName(name);
      expect(toBusName(once)).toBe(once);
    }
  });
});

describe('toWireName', () => {
  it('hyphenates for the tauri flavour and keeps dotted for the socket flavour', () => {
    expect(toWireName('session.tool.blocked', 'tauri')).toBe('session-tool-blocked');
    expect(toWireName('session.tool.blocked', 'socket')).toBe('session.tool.blocked');
  });

  it('accepts either input spelling for either flavour', () => {
    // The whole reason `listen()` takes one argument and handles both: 27
    // existing call sites already pass the tauri spelling, and porting them to
    // the bus spelling is a per-file change, not a flag day.
    for (const flavor of ['tauri', 'socket'] as const) {
      expect(toWireName('session-tool-blocked', flavor)).toBe(toWireName('session.tool.blocked', flavor));
    }
  });

  it('is idempotent for both flavours', () => {
    for (const flavor of ['tauri', 'socket'] as const) {
      for (const name of ALL) {
        const once = toWireName(name, flavor);
        expect(toWireName(once, flavor)).toBe(once);
      }
    }
  });

  it('keeps the colon on a mixed colon-and-dot name, per flavour', () => {
    expect(toWireName('haru:search.hits', 'tauri')).toBe('haru:search-hits');
    expect(toWireName('haru:search-hits', 'tauri')).toBe('haru:search-hits');
    expect(toWireName('haru:search.hits', 'socket')).toBe('haru:search.hits');
    expect(toWireName('haru:search-hits', 'socket')).toBe('haru:search.hits');
  });
});
