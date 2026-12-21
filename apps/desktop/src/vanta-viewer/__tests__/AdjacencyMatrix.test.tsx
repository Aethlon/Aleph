import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import AdjacencyMatrix from '../AdjacencyMatrix';
import type { AdjacencyView } from '../../lib/api/vantaViewer';

/**
 * The matrix paints its square on a `<canvas>`, so what is testable here is the
 * contract around it rather than the pixels: how much of the axis is offered, what
 * the footer says about the selected row, and that the reader can reach any row
 * rather than only a sample.
 *
 * The earlier version of this file asserted on per-cell buttons. That was a
 * correct assertion for a DOM grid and the wrong thing to keep: rendering a cell
 * per node is what made the view unusable on a real repository, and a test that
 * requires 160,000 elements is a test that forbids the fix.
 */

/** jsdom has no 2d context, so the canvas is stubbed to record what it was told. */
const fillRects: { x: number; y: number; w: number; h: number; fill: string }[] = [];
let strokeCalls = 0;

function stubContext(): void {
  HTMLCanvasElement.prototype.getContext = vi.fn(() => {
    // A real ctx: `fillStyle` is read back at the moment of the `fillRect`, so the
    // stub reads it off the same object the component wrote to rather than from a
    // captured copy that would always be the empty string.
    const ctx = {
      setTransform: () => undefined,
      clearRect: () => undefined,
      fillRect(this: { fillStyle: string }, x: number, y: number, w: number, h: number) {
        fillRects.push({ x, y, w, h, fill: this.fillStyle });
      },
      strokeRect: () => {
        strokeCalls += 1;
      },
      fillStyle: '',
      strokeStyle: '',
      lineWidth: 1,
    };
    return ctx;
  }) as unknown as typeof HTMLCanvasElement.prototype.getContext;
}

const MATRIX: AdjacencyView = {
  axis: ['src/a.rs', 'src/b.rs', 'src/c.rs'],
  axis_files: ['src/a.rs', 'src/b.rs', 'src/c.rs'],
  rows: 3,
  cells: [
    { row: 0, col: 1, weight: 3 },
    { row: 2, col: 0, weight: 1 },
  ],
  max_weight: 3,
  total_symbols: 1200,
  truncated: false,
};

beforeEach(() => {
  fillRects.length = 0;
  strokeCalls = 0;
  stubContext();
});

describe('adjacency matrix', () => {
  it('says so when there is nothing to compare', () => {
    render(<AdjacencyMatrix matrix={null} level="files" selected={null} onSelect={() => undefined} />);
    expect(screen.getByText(/Nothing to compare yet/i)).toBeInTheDocument();
  });

  it('offers the whole axis, not a sample of it', () => {
    render(<AdjacencyMatrix matrix={MATRIX} level="files" selected={null} onSelect={() => undefined} />);
    // The complaint this view was rebuilt for was "it only renders a few things".
    expect(screen.getByTestId('matrix-coverage')).toHaveTextContent('3 files');
    expect(screen.getByText('2 relationships')).toBeInTheDocument();
  });

  it('paints exactly the cells the index reported, and no others', () => {
    render(<AdjacencyMatrix matrix={MATRIX} level="files" selected={null} onSelect={() => undefined} />);
    // Two non-zero cells in, two rects out. An empty cell is drawn by *not*
    // drawing it, so the count is the sparse payload's size.
    expect(fillRects).toHaveLength(2);
  });

  it('scales the heat ramp against the heaviest cell, not absolutely', () => {
    render(<AdjacencyMatrix matrix={MATRIX} level="files" selected={null} onSelect={() => undefined} />);
    const opaque = (fill: string) => Number(/(\d+)%/.exec(fill)?.[1] ?? 0);
    const sorted = [...fillRects].sort((a, b) => opaque(b.fill) - opaque(a.fill));
    expect(opaque(sorted[0].fill)).toBe(100);
    expect(opaque(sorted[1].fill)).toBeLessThan(100);
  });

  it('outlines the selected row and column rather than tinting the ramp', () => {
    render(<AdjacencyMatrix matrix={MATRIX} level="files" selected={1} onSelect={() => undefined} />);
    // A tint would compete with the heat scale; the selection has to be an outline.
    expect(strokeCalls).toBeGreaterThan(0);
  });

  it('reports the selected row and how far it reaches, both ways', () => {
    render(<AdjacencyMatrix matrix={MATRIX} level="files" selected={0} onSelect={() => undefined} />);
    // The path appears on both axes plus the detail panel, so the panel heading is
    // picked out by heading role rather than by text.
    expect(screen.getByRole('heading', { name: 'src/a.rs' })).toBeInTheDocument();
    // Both directions, because "reaches 1 other file" on its own does not say
    // whether anything reaches *this* file — which is the more useful number.
    expect(screen.getByText('reaches')).toBeInTheDocument();
    expect(screen.getByText('reached by')).toBeInTheDocument();
  });

  it('lists the strongest links for the selection', () => {
    render(<AdjacencyMatrix matrix={MATRIX} level="files" selected={0} onSelect={() => undefined} />);
    expect(screen.getByText('Strongest links')).toBeInTheDocument();
    // Row 0 reaches column 1, and column 0 is reached by row 2.
    expect(screen.getByText('→')).toBeInTheDocument();
    expect(screen.getByText('←')).toBeInTheDocument();
  });

  it('selects a row when its label is clicked', async () => {
    const user = userEvent.setup();
    const picked: (number | null)[] = [];
    render(
      <AdjacencyMatrix
        matrix={MATRIX}
        level="files"
        selected={null}
        onSelect={(i) => picked.push(i)}
      />,
    );
    // Both axes carry the label as their title, and both are interactive. The
    // header row comes first in document order, so the last match is the row.
    const matches = screen.getAllByTitle('src/c.rs');
    await user.click(matches[matches.length - 1]);
    expect(picked).toEqual([2]);
  });

  it('flags a window that does not cover the whole repository', () => {
    render(
      <AdjacencyMatrix
        matrix={{ ...MATRIX, truncated: true }}
        level="symbols"
        selected={null}
        onSelect={() => undefined}
      />,
    );
    expect(screen.getByText('truncated')).toBeInTheDocument();
    expect(screen.getByTestId('matrix-coverage')).toHaveTextContent('3 symbols');
  });

  it('describes the level it is showing, because rows and columns swap meaning', () => {
    const { rerender } = render(
      <AdjacencyMatrix matrix={MATRIX} level="files" selected={null} onSelect={() => undefined} />,
    );
    // The empty-state aside explains the direction once the reader has something
    // selected, so the level is asserted through the noun instead.
    expect(screen.getByTestId('matrix-coverage')).toHaveTextContent('files');
    rerender(
      <AdjacencyMatrix matrix={MATRIX} level="symbols" selected={null} onSelect={() => undefined} />,
    );
    expect(screen.getByTestId('matrix-coverage')).toHaveTextContent('symbols');
  });
});