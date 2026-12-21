import { describe, expect, it } from 'vitest';
import {
  collapse,
  fade,
  fadeUp,
  scaleIn,
  slideIn,
  staggerContainer,
} from '../variants';
import { DURATION, EASE, transitions } from '../transitions';

function transitionOf(state: unknown): { duration?: number } | undefined {
  return (state as { transition?: { duration?: number } } | undefined)?.transition;
}

describe('motion transitions', () => {
  it('keeps every duration inside the 240ms budget', () => {
    for (const duration of Object.values(DURATION)) {
      expect(duration).toBeLessThanOrEqual(0.24);
    }
  });

  it('uses the canonical HARU easing', () => {
    expect(EASE.standard).toEqual([0.16, 1, 0.3, 1]);
  });

  it('builds named tweens from the canonical scale', () => {
    expect(transitions.base).toMatchObject({
      type: 'tween',
      duration: DURATION.base,
      ease: EASE.standard,
    });
    expect(transitions.exit).toMatchObject({
      type: 'tween',
      duration: DURATION.fast,
      ease: EASE.exit,
    });
  });
});

describe('motion variants', () => {
  it('fades from hidden to visible and back out', () => {
    expect(fade.hidden).toMatchObject({ opacity: 0 });
    expect(fade.visible).toMatchObject({ opacity: 1 });
    expect(fade.exit).toMatchObject({ opacity: 0 });
  });

  it('slides up from a small offset', () => {
    expect(fadeUp.hidden).toMatchObject({ opacity: 0, y: 8 });
    expect(fadeUp.visible).toMatchObject({ opacity: 1, y: 0 });
  });

  it('collapses height to zero and expands to auto', () => {
    expect(collapse.hidden).toMatchObject({ height: 0, opacity: 0 });
    expect(collapse.visible).toMatchObject({ height: 'auto', opacity: 1 });
    expect(collapse.exit).toMatchObject({ height: 0, opacity: 0 });
  });

  it('exposes a stagger container using the fast duration', () => {
    expect(staggerContainer.visible).toMatchObject({
      transition: { staggerChildren: DURATION.fast },
    });
  });

  it('keeps every variant transition within the motion budget', () => {
    for (const variant of [fade, fadeUp, scaleIn, slideIn, collapse]) {
      for (const state of Object.values(variant)) {
        const duration = transitionOf(state)?.duration;
        if (duration !== undefined) expect(duration).toBeLessThanOrEqual(0.24);
      }
    }
  });
});
