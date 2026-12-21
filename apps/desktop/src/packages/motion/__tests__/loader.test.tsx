import { beforeAll, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import { Loader } from '../primitives/Loader';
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

describe('Loader dots', () => {
  it('renders three dots with the default status semantics', () => {
    const { container } = render(<Loader />);
    const status = screen.getByRole('status');
    expect(status).toHaveClass('haru-progress-dots');
    expect(status).toHaveAttribute('aria-label', 'Working');
    expect(status).toHaveAttribute('data-tone', 'accent');
    expect(container.querySelectorAll('i')).toHaveLength(3);
  });

  it('accepts a numeric dot size and gap', () => {
    const { container } = render(<Loader variant="dots" size={6} gap={5} />);
    const dot = container.querySelector('i') as HTMLElement;
    expect(dot.style.width).toBe('6px');
    expect(dot.style.height).toBe('6px');
    expect((container.querySelector('.haru-progress-dots') as HTMLElement).style.gap).toBe('5px');
  });

  it('maps a failed status to the error tone', () => {
    render(<Loader variant="dots" status="failed" />);
    expect(screen.getByRole('status')).toHaveAttribute('data-tone', 'error');
  });
});

describe('Loader lattice', () => {
  it('renders 49 cells for the requested status', () => {
    const { container } = render(<Loader variant="lattice" status="success" size="md" label="done" />);
    expect(screen.getByRole('img', { name: 'done' })).toBeInTheDocument();
    expect(container.querySelectorAll('.haru-lattice-cell')).toHaveLength(49);
    expect(container.querySelector('.haru-lattice')).toHaveAttribute('data-status', 'success');
    expect(container.querySelector('.haru-lattice')).toHaveAttribute('data-size', 'md');
  });

  it('renders the failed/subagent state', () => {
    const { container } = render(<Loader variant="lattice" status="failed" subagent />);
    const root = container.querySelector('.haru-lattice');
    expect(root).toHaveAttribute('data-status', 'failed');
    expect(root).toHaveAttribute('data-variant', 'subagent');
  });

  it('honours an explicit tone', () => {
    const { container } = render(<Loader variant="lattice" status="working" tone="warning" />);
    const root = container.querySelector('.haru-lattice') as HTMLElement;
    expect(root.style.getPropertyValue('--lattice-tone')).toBe('var(--warning)');
  });
});

describe('Loader progress', () => {
  it('reports a determinate value', () => {
    const { container } = render(<Loader variant="progress" value={0.5} label="Upload" />);
    const bar = screen.getByRole('progressbar', { name: 'Upload' });
    expect(bar).toHaveAttribute('aria-valuenow', '50');
    const fill = container.querySelector('.haru-loader-progress-fill') as HTMLElement;
    expect(fill.style.width).toBe('50%');
    expect(fill).not.toHaveAttribute('data-indeterminate');
  });

  it('renders indeterminate without a value', () => {
    const { container } = render(<Loader variant="progress" />);
    expect(screen.getByRole('progressbar', { name: 'Loading' })).not.toHaveAttribute('aria-valuenow');
    expect(container.querySelector('.haru-loader-progress-fill')).toHaveAttribute('data-indeterminate', 'true');
  });

  it('maps an error status to the error tone', () => {
    render(<Loader variant="progress" status="failed" value={1} />);
    expect(screen.getByRole('progressbar')).toHaveAttribute('data-tone', 'error');
  });
});

describe('Loader motion preference', () => {
  it('marks every variant as reduced and drops the progress transition', () => {
    const dots = render(
      <MotionProvider reduced>
        <Loader variant="dots" />
      </MotionProvider>,
    );
    expect(dots.container.querySelector('.haru-progress-dots')).toHaveAttribute('data-reduced', 'true');
    dots.unmount();

    const lattice = render(
      <MotionProvider reduced>
        <Loader variant="lattice" />
      </MotionProvider>,
    );
    expect(lattice.container.querySelector('.haru-lattice')).toHaveAttribute('data-reduced', 'true');
    lattice.unmount();

    const progress = render(
      <MotionProvider reduced>
        <Loader variant="progress" value={0.4} />
      </MotionProvider>,
    );
    expect((progress.container.querySelector('.haru-loader-progress-fill') as HTMLElement).style.transitionDuration).toBe('0ms');
  });

  it('exposes the motion-speed scale to the CSS animations', () => {
    const { container } = render(
      <MotionProvider speed="smooth">
        <Loader variant="dots" />
      </MotionProvider>,
    );
    const root = container.querySelector('.haru-progress-dots') as HTMLElement;
    expect(root.style.getPropertyValue('--loader-motion-scale')).toBe('0.85');
  });
});
