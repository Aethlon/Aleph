import { describe, it, expect, beforeEach, afterEach } from 'vitest';
import {
  recordCapturedError,
  getRecentFrontendErrors,
  clearRecentFrontendErrors,
  installGlobalErrorHandlers,
} from '../crashRecovery';
import type { SessionSnapshot } from '../crashRecovery';

describe('recordCapturedError ring', () => {
  beforeEach(() => {
    clearRecentFrontendErrors();
  });

  afterEach(() => {
    window.onerror = null;
  });

  it('caps the module ring at 200 entries (oldest evicted)', () => {
    for (let i = 0; i < 230; i++) {
      recordCapturedError({ message: `unique-${i}`, kind: 'error' }, 1000 + i * 3000);
    }
    const ring = getRecentFrontendErrors();
    expect(ring).toHaveLength(200);
    expect(ring[0].message).toBe('unique-30');
    expect(ring[199].message).toBe('unique-229');
  });

  it('dedupes identical message+url within the 2s window', () => {
    expect(recordCapturedError({ message: 'boom', url: 'a.js', kind: 'error' }, 5000)).toBe(true);
    expect(recordCapturedError({ message: 'boom', url: 'a.js', kind: 'error' }, 6000)).toBe(false);
    expect(getRecentFrontendErrors()).toHaveLength(1);
    expect(recordCapturedError({ message: 'boom', url: 'a.js', kind: 'error' }, 7500)).toBe(true);
    expect(getRecentFrontendErrors()).toHaveLength(2);
  });

  it('does not dedupe different messages or kinds', () => {
    expect(recordCapturedError({ message: 'one', kind: 'error' }, 1000)).toBe(true);
    expect(recordCapturedError({ message: 'two', kind: 'error' }, 1001)).toBe(true);
    expect(recordCapturedError({ message: 'one', kind: 'unhandledrejection' }, 1002)).toBe(true);
    expect(getRecentFrontendErrors()).toHaveLength(3);
  });

  it('installGlobalErrorHandlers routes window errors into the ring', () => {
    installGlobalErrorHandlers(() => null as unknown as SessionSnapshot);
    const handler = window.onerror!;
    handler('window-sync-boom', 'src/x.ts', 10, 5, new Error('window-sync-boom'));
    const found = getRecentFrontendErrors().find((e) => e.message === 'window-sync-boom');
    expect(found).toBeDefined();
    expect(found!.kind).toBe('error');
    expect(found!.url).toBe('src/x.ts');
    expect(found!.line).toBe(10);
  });
});
