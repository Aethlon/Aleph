import { describe, expect, it } from 'vitest';
import { MOTION_REGISTRY, motionRegistryEntry } from '../registry';

const CANONICAL = [
  'MotionProvider',
  'ReducedMotionBoundary',
  'Fade',
  'Slide',
  'Scale',
  'Collapse',
  'Presence',
  'AnimateHeight',
  'LayoutTransition',
  'SharedIndicator',
  'Stagger',
  'Shimmer',
  'Pulse',
  'Loader',
  'ProgressDots',
  'AnimatedNumber',
  'AnimatedIcon',
  'AnimatedCursor',
  'CursorTrail',
  'SelectionHighlight',
  'LatticeLoader',
];

describe('motion registry', () => {
  it('covers the canonical inventory exactly', () => {
    expect(MOTION_REGISTRY.map((entry) => entry.name).sort()).toEqual([...CANONICAL].sort());
  });

  it('uses only known statuses and always names a file', () => {
    for (const entry of MOTION_REGISTRY) {
      expect(['exists', 'alias', 'missing']).toContain(entry.status);
      expect(entry.file.length).toBeGreaterThan(0);
    }
  });

  it('looks an entry up by name', () => {
    expect(motionRegistryEntry('Loader')?.status).toBe('exists');
    expect(motionRegistryEntry('ProgressDots')?.status).toBe('alias');
    expect(motionRegistryEntry('LatticeLoader')?.status).toBe('alias');
    expect(motionRegistryEntry('Shimmer')?.status).toBe('alias');
    expect(motionRegistryEntry('nope')).toBeUndefined();
  });
});
