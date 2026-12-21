import { describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import { MotionProvider, useMotionPreference, useMotionScale, useMotionSpeed } from '../preferences';
import { ReducedMotionBoundary } from '../ReducedMotionBoundary';

vi.mock('framer-motion', async (importOriginal) => {
  const actual = await importOriginal<typeof import('framer-motion')>();
  return { ...actual, useReducedMotion: () => false };
});

function Probe() {
  const preference = useMotionPreference();
  return (
    <span data-testid="probe">
      {preference.speed}:{preference.reduced ? 'reduced' : 'motion'}:{preference.scale}
    </span>
  );
}

describe('motion preferences', () => {
  it('defaults to full motion with no provider', () => {
    render(<Probe />);
    expect(screen.getByTestId('probe')).toHaveTextContent('crazy:motion:1');
  });

  it('maps the speed preference to a duration scale', () => {
    const { rerender } = render(
      <MotionProvider speed="smooth">
        <Probe />
      </MotionProvider>,
    );
    expect(screen.getByTestId('probe')).toHaveTextContent('smooth:motion:0.85');

    rerender(
      <MotionProvider speed="none">
        <Probe />
      </MotionProvider>,
    );
    expect(screen.getByTestId('probe')).toHaveTextContent('none:reduced:0');
  });

  it('exposes the narrow hooks', () => {
    function Narrow() {
      return (
        <span data-testid="narrow">
          {useMotionSpeed()}:{useMotionScale()}
        </span>
      );
    }
    render(
      <MotionProvider speed="smooth">
        <Narrow />
      </MotionProvider>,
    );
    expect(screen.getByTestId('narrow')).toHaveTextContent('smooth:0.85');
  });

  it('forces reduced motion inside ReducedMotionBoundary', () => {
    render(
      <MotionProvider speed="crazy">
        <ReducedMotionBoundary>
          <Probe />
        </ReducedMotionBoundary>
      </MotionProvider>,
    );
    expect(screen.getByTestId('probe')).toHaveTextContent('none:reduced:0');
  });
});
