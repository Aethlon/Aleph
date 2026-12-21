import type { ReactNode } from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';

const h = vi.hoisted(() => ({
  reduced: true,
  transitions: [] as unknown[],
  variants: [] as unknown[],
}));

// Framer's DOM props are not DOM attributes, so the mock records the values
// the primitive passes and renders a plain div for everything else.
vi.mock('framer-motion', () => {
  const STRIPPED = new Set([
    'initial',
    'animate',
    'exit',
    'transition',
    'variants',
    'whileHover',
    'whileTap',
  ]);
  const div = ({
    children,
    transition,
    variants,
    ...rest
  }: {
    children?: ReactNode;
    transition?: unknown;
    variants?: unknown;
    [key: string]: unknown;
  }) => {
    h.transitions.push(transition);
    h.variants.push(variants);
    const dom: Record<string, unknown> = {};
    for (const [key, value] of Object.entries(rest)) {
      if (!STRIPPED.has(key)) dom[key] = value;
    }
    return <div {...dom}>{children}</div>;
  };
  return {
    motion: { div },
    AnimatePresence: ({ children }: { children?: ReactNode }) => <>{children}</>,
    useReducedMotion: () => h.reduced,
  };
});

import { transitions } from '../transitions';
import { Collapse } from '../primitives/Collapse';
import { Fade } from '../primitives/Fade';
import { Slide } from '../primitives/Slide';

const last = <T,>(values: T[]): T | undefined => values[values.length - 1];

beforeEach(() => {
  h.reduced = true;
  h.transitions.length = 0;
  h.variants.length = 0;
});

describe('motion primitives', () => {
  it('renders children but skips the animation under reduced motion', () => {
    render(<Fade>quiet</Fade>);
    expect(screen.getByText('quiet')).toBeInTheDocument();
    expect(last(h.transitions)).toEqual({ duration: 0 });
  });

  it('uses the canonical base transition when motion is allowed', () => {
    h.reduced = false;
    render(<Fade>animated</Fade>);
    expect(last(h.transitions)).toEqual(transitions.base);
  });

  it('honours the requested slide direction and distance', () => {
    h.reduced = false;
    render(
      <Slide direction="left" distance={12}>
        slide
      </Slide>,
    );
    expect(last(h.variants)).toMatchObject({
      hidden: { opacity: 0, x: 12 },
      visible: { opacity: 1, x: 0, y: 0 },
    });
  });

  it('clips collapsed content and expands to auto height', () => {
    render(<Collapse>details</Collapse>);
    expect(screen.getByText('details')).toHaveStyle({ overflow: 'hidden' });
    expect(last(h.variants)).toMatchObject({ visible: { height: 'auto' } });
  });
});
