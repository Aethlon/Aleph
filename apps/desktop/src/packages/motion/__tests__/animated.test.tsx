import { beforeAll, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import { AnimatedNumber } from '../primitives/AnimatedNumber';
import { AnimatedCursor } from '../primitives/AnimatedCursor';
import { CursorTrail } from '../primitives/CursorTrail';
import { MotionProvider } from '../preferences';

vi.mock('framer-motion', async (importOriginal) => {
  const actual = await importOriginal<typeof import('framer-motion')>();
  return { ...actual, useReducedMotion: () => false };
});

beforeAll(() => {
  window.matchMedia = vi.fn().mockImplementation((query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addListener: vi.fn(),
    removeListener: vi.fn(),
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
    dispatchEvent: vi.fn(),
  }));
});

describe('AnimatedNumber', () => {
  it('jumps straight to the value under reduced motion', () => {
    const { rerender } = render(
      <MotionProvider reduced>
        <AnimatedNumber value={1000} />
      </MotionProvider>,
    );
    expect(screen.getByText('1,000')).toBeInTheDocument();

    rerender(
      <MotionProvider reduced>
        <AnimatedNumber value={2500} />
      </MotionProvider>,
    );
    expect(screen.getByText('2,500')).toBeInTheDocument();
  });

  it('accepts a custom formatter', () => {
    render(
      <MotionProvider reduced>
        <AnimatedNumber value={42} format={(value) => `${Math.round(value)} tok`} />
      </MotionProvider>,
    );
    expect(screen.getByText('42 tok')).toBeInTheDocument();
  });
});

describe('cursor effects', () => {
  it('renders the animated cursor and still tracks under reduced motion', () => {
    const { rerender } = render(<AnimatedCursor />);
    expect(screen.getByTestId('haru-animated-cursor')).toBeInTheDocument();

    rerender(
      <MotionProvider reduced>
        <AnimatedCursor />
      </MotionProvider>,
    );
    expect(screen.getByTestId('haru-animated-cursor')).toBeInTheDocument();
  });

  it('accumulates and caps trail points', () => {
    render(<CursorTrail length={3} />);
    for (let index = 0; index < 5; index += 1) {
      fireEvent.pointerMove(window, { clientX: index * 10, clientY: index * 10 });
    }
    expect(screen.getAllByTestId('haru-cursor-trail-dot')).toHaveLength(3);
  });

  it('renders no trail under reduced motion', () => {
    render(
      <MotionProvider reduced>
        <CursorTrail />
      </MotionProvider>,
    );
    expect(screen.queryByTestId('haru-cursor-trail')).not.toBeInTheDocument();
  });
});
