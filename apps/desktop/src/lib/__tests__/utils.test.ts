import { describe, it, expect } from 'vitest';
import { cn } from '../utils';

describe('cn (classname utility)', () => {
  it('joins multiple strings with space', () => {
    expect(cn('foo', 'bar')).toBe('foo bar');
  });

  it('filters out falsy values', () => {
    expect(cn('foo', false, 'bar', null, undefined, 'baz')).toBe('foo bar baz');
  });

  it('filters out empty strings', () => {
    expect(cn('foo', '', 'bar')).toBe('foo bar');
  });

  it('returns empty string when all inputs are falsy', () => {
    expect(cn(false, null, undefined, '')).toBe('');
  });

  it('returns single class unchanged', () => {
    expect(cn('single')).toBe('single');
  });

  it('handles undefined and null gracefully', () => {
    expect(cn(undefined)).toBe('');
    expect(cn(null)).toBe('');
  });

  it('handles conditional class patterns', () => {
    const isActive = true;
    const isDisabled = false;
    expect(cn('base', isActive && 'active', isDisabled && 'disabled')).toBe('base active');
  });

  it('handles number 0 as falsy', () => {
    const falsyZero: string | number = 0;
    // cn() is typed for string|false|null|undefined only; this pins the runtime
    // behaviour when a non-string falsy value slips through.
    expect(cn('base', (falsyZero && 'hidden') as unknown as string)).toBe('base');
  });

  it('handles multiple truthy and falsy mixed', () => {
    expect(cn('a', 0 as unknown as string, 'b', false, 'c')).toBe('a b c');
  });
});
