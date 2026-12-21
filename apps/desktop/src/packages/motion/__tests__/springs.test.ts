import { describe, expect, it } from 'vitest';
import { SPRING, springTransition, springs } from '../springs';

describe('motion springs', () => {
  it('exposes spring presets with positive stiffness and damping', () => {
    for (const preset of Object.values(SPRING)) {
      expect(preset.type).toBe('spring');
      expect(preset.stiffness).toBeGreaterThan(0);
      expect(preset.damping).toBeGreaterThan(0);
      expect(preset.mass).toBeGreaterThan(0);
    }
  });

  it('keeps the historical morph spring values', () => {
    expect(SPRING.morph).toEqual({
      type: 'spring',
      stiffness: 350,
      damping: 35,
      mass: 0.8,
    });
  });

  it('resolves a preset by name, defaulting to soft', () => {
    expect(springTransition()).toBe(SPRING.soft);
    expect(springTransition('snappy')).toBe(SPRING.snappy);
  });

  it('aliases the preset map', () => {
    expect(springs).toBe(SPRING);
  });
});
