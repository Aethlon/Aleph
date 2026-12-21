import { useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { AdjacencyView } from '../lib/api/vantaViewer';

/**
 * The dependency matrix: rows are source files (or symbols), columns are targets,
 * and a cell's weight is how many relationships VANTA recorded between the pair.
 *
 * ## The alignment problem this is built around
 *
 * A matrix is only readable if the axis label above a column is *provably* over
 * that column. The obvious implementation — a grid of labels, then a canvas
 * positioned beside it — gets that wrong the moment the gutter, the cell size or
 * the label height disagrees by a pixel, and the symptom is a whole axis that
 * looks plausible and points at the wrong files. That is worse than no labels.
 *
 * So both the header and the body are children of **one** grid that carries the
 * same explicit `grid-template-columns`. There is no positioning to keep in sync
 * and no transform to drift: if a cell is under a header, they are in the same
 * column of the same grid.
 *
 * ## Why the square is a canvas
 *
 * It renders everything, so the square can be 400x400 — 160,000 cells. As DOM that
 * is 160,000 elements competing for layout and the tab is unusable before it is
 * useful. On a canvas it is one element, and only the rows on screen are filled.
 *
 * ## Sparse on the wire, dense on screen
 *
 * Only non-zero cells travel from the backend — shipping the zeros is what makes a
 * matrix payload unusable at scale — and the canvas draws the rest from the same
 * sparse map. An empty cell and a barely-coupled pair stay visually distinct,
 * because they are different facts.
 */

/** Width of the row-label gutter, and of the header above it. */
const GUTTER = 208;
/** Tallest header cell, so the body can be offset by exactly this. */
const HEADER = 132;

export type MatrixLevel = 'files' | 'symbols';

export interface AdjacencyMatrixProps {
  matrix: AdjacencyView | null;
  level: MatrixLevel;
  selected: number | null;
  onSelect: (index: number | null) => void;
}

/**
 * The last two segments of a path.
 *
 * A bare filename is not enough: this repository has `mod.rs` in a dozen
 * directories and twenty `index.rs`, so the first column of labels read
 * `mod.rs / mod.rs / mod.rs` and a reader could not tell which was which. Two
 * segments is the shortest form that is unique often enough to be worth the
 * pixels; the full path is in the tooltip.
 */
function label2(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  if (parts.length <= 2) return path;
  return `${parts[parts.length - 2]}/${parts[parts.length - 1]}`;
}

export default function AdjacencyMatrix({
  matrix,
  level,
  selected,
  onSelect,
}: AdjacencyMatrixProps) {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [scrollTop, setScrollTop] = useState(0);
  const [cell, setCell] = useState(level === 'files' ? 14 : 16);

  const side = matrix?.rows ?? 0;
  const maxWeight = matrix?.max_weight ?? 1;
  const axis = matrix?.axis ?? [];

  /**
   * One slot per cell, keyed by `row * side + col`.
   *
   * A flat index rather than a `${row}:${col}` string because the paint loop
   * reads it once per visible cell per frame, and a string key there is an
   * allocation per pixel.
   */
  const cells = useMemo(() => {
    const map = new Map<number, number>();
    for (const c of matrix?.cells ?? []) map.set(c.row * side + c.col, c.weight);
    return map;
  }, [matrix, side]);

  /** What a row reaches, and what reaches it — the question a row click answers. */
  const rowDetail = useMemo(() => {
    if (selected === null || side === 0) return { out: 0, in: 0 };
    let out = 0;
    let inCount = 0;
    for (let i = 0; i < side; i += 1) {
      if ((cells.get(selected * side + i) ?? 0) > 0) out += 1;
      if ((cells.get(i * side + selected) ?? 0) > 0) inCount += 1;
    }
    return { out, in: inCount };
  }, [cells, selected, side]);

  const strongest = useMemo(() => {
    if (selected === null || side === 0) return [];
    const links: { other: number; weight: number; out: boolean }[] = [];
    for (let i = 0; i < side; i += 1) {
      const o = cells.get(selected * side + i) ?? 0;
      const n = cells.get(i * side + selected) ?? 0;
      if (o > 0) links.push({ other: i, weight: o, out: true });
      if (n > 0) links.push({ other: i, weight: n, out: false });
    }
    return links.sort((a, b) => b.weight - a.weight).slice(0, 40);
  }, [cells, selected, side]);

  /**
   * Paint in a layout effect, not a passive one: the first paint has to happen
   * before the browser paints the frame, or the square is blank on open and the
   * reader concludes there is no data.
   */
  useLayoutEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas || side === 0) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    const dpr = window.devicePixelRatio || 1;
    const size = side * cell;
    canvas.width = Math.ceil(size * dpr);
    canvas.height = Math.ceil(size * dpr);
    canvas.style.width = `${size}px`;
    canvas.style.height = `${size}px`;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, size, size);

    // Only the rows on screen. At 400 rows that is the difference between
    // 160,000 rects and a few hundred.
    const viewport = scrollRef.current?.clientHeight ?? 600;
    const first = Math.max(0, Math.floor(scrollTop / cell) - 32);
    const last = Math.min(side, Math.ceil((scrollTop + viewport) / cell) + 32);

    for (let row = first; row < last; row += 1) {
      for (let col = 0; col < side; col += 1) {
        const weight = cells.get(row * side + col);
        if (!weight) continue;
        const t = Math.min(1, weight / Math.max(1, maxWeight));
        ctx.fillStyle = `color-mix(in srgb, var(--accent) ${Math.round(20 + t * 80)}%, var(--bg-card))`;
        ctx.fillRect(col * cell, row * cell, cell - 1, cell - 1);
      }
    }

    // The selection is an outline, not a tint: a tint would fight the heat ramp
    // for the same channel, and a 400-row square has no other landmark.
    if (selected !== null && selected < side) {
      ctx.strokeStyle = 'var(--accent)';
      ctx.lineWidth = 2;
      ctx.strokeRect(1, selected * cell + 1, size - 2, cell - 2);
      ctx.strokeRect(selected * cell + 1, 1, cell - 2, size - 2);
    }
  }, [cells, cell, maxWeight, scrollTop, selected, side]);

  if (!matrix || axis.length === 0) {
    return (
      <p className="p-6 text-[11px] leading-[1.6] text-[var(--text-tertiary)]">
        Nothing to compare yet. A cell is a pair that shares at least one recorded relationship.
      </p>
    );
  }

  const noun = level === 'files' ? 'files' : 'symbols';
  const grid = { gridTemplateColumns: `${GUTTER}px repeat(${side}, ${cell}px)` };
  const viewport = 600;
  const first = Math.max(0, Math.floor(scrollTop / cell) - 32);
  const last = Math.min(side, first + Math.ceil(viewport / cell) + 64);

  return (
    <div className="flex h-full min-h-0 flex-col" data-testid="adjacency-matrix">
      <div className="flex items-baseline gap-3 border-b border-[var(--border-subtle)] px-4 py-2 text-[10px] text-[var(--text-faint)]">
        <span data-testid="matrix-coverage">
          {side} {noun}
        </span>
        <span>{matrix.cells.length.toLocaleString()} relationships</span>
        <span className="flex items-center gap-1">
          weak
          {[20, 60, 100].map((pct) => (
            <span
              key={pct}
              className="inline-block h-2 w-14 rounded-[2px]"
              style={{ background: `color-mix(in srgb, var(--accent) ${pct}%, var(--bg-card))` }}
            />
          ))}
          strong
        </span>
        {matrix.truncated && (
          <span className="text-[var(--warning)]">truncated</span>
        )}
        <label className="ml-auto flex items-center gap-1.5">
          <span>cell</span>
          <input
            type="range"
            min={8}
            max={28}
            value={cell}
            onChange={(e) => setCell(Number(e.target.value))}
            className="w-24 accent-[var(--accent)]"
          />
        </label>
      </div>

      <div className="flex min-h-0 flex-1">
        {/* One scroll container: the header scrolls away with the body, which is
            what keeps the two in step. A sticky header on a separate element
            needs its own width to be kept in sync, and that is the drift this
            layout exists to remove. */}
        <div
          ref={scrollRef}
          onScroll={(e) => setScrollTop(e.currentTarget.scrollTop)}
          className="min-h-0 flex-1 overflow-auto"
        >
          {/* Header and body are two rows of ONE grid. Same template, same
              columns, so a label cannot drift off its column. */}
          <div className="grid" style={grid}>
            <div className="sticky left-0 top-0 z-20 bg-[var(--bg-surface)]" />
            {axis.map((label, i) => (
              <button
                key={`h:${i}`}
                type="button"
                title={label}
                onClick={() => onSelect(i)}
                style={{ height: HEADER }}
                className="sticky top-0 z-10 flex justify-center overflow-hidden bg-[var(--bg-surface)] pt-1"
              >
                <span
                  className="whitespace-nowrap text-[9px] text-[var(--text-tertiary)]"
                  style={{ writingMode: 'vertical-rl', transform: 'rotate(180deg)' }}
                >
                  {label2(label)}
                </span>
              </button>
            ))}

            {/* Row labels: the only DOM in the body, and only what is on screen. */}
            <div className="sticky left-0 z-10 bg-[var(--bg-surface)]" style={{ gridColumn: 1 }}>
              <div style={{ marginTop: -first * cell }}>
                {Array.from({ length: Math.max(0, last - first) }, (_, i) => {
                  const index = first + i;
                  return (
                    <button
                      key={index}
                      type="button"
                      title={axis[index]}
                      onClick={() => onSelect(index)}
                      style={{ height: cell }}
                      className={
                        selected === index
                          ? 'flex w-full items-center justify-end truncate bg-[var(--accent-soft)] pl-2 pr-2 text-right text-[10px] text-[var(--accent-fg)]'
                          : 'flex w-full items-center justify-end truncate pl-2 pr-2 text-right text-[10px] text-[var(--text-tertiary)] hover:bg-[var(--bg-hover)]'
                      }
                    >
                      {label2(axis[index])}
                    </button>
                  );
                })}
              </div>
            </div>

            {/* The square occupies every remaining cell of row 2. */}
            <canvas
              ref={canvasRef}
              role="img"
              aria-label={`${side} by ${side} dependency matrix over ${noun}`}
              className="cursor-crosshair"
              style={{ gridColumn: `2 / span ${side}`, gridRow: 2 }}
              onClick={(event) => {
                const rect = event.currentTarget.getBoundingClientRect();
                const col = Math.floor((event.clientX - rect.left) / cell);
                const row = Math.floor((event.clientY - rect.top) / cell);
                onSelect(row >= 0 && row < side ? row : col);
              }}
            />
          </div>
        </div>

        {/* What the selection means. Without this a cell click selects a number
            and the reader still has to go and look up what it was. */}
        <aside className="w-[300px] shrink-0 overflow-y-auto border-l border-[var(--border-subtle)] px-3 py-3">
          {selected === null || !axis[selected] ? (
            <p className="text-[10px] leading-[1.6] text-[var(--text-tertiary)]">
              Click a row, a column, or a cell. Rows are what reach out, columns are
              what reach in.
            </p>
          ) : (
            <>
              <h3 className="break-all font-mono text-[11px]">{axis[selected]}</h3>
              <dl className="mt-2 space-y-1 text-[10px]">
                <div className="flex justify-between">
                  <dt className="text-[var(--text-tertiary)]">reaches</dt>
                  <dd className="font-mono">{rowDetail.out}</dd>
                </div>
                <div className="flex justify-between">
                  <dt className="text-[var(--text-tertiary)]">reached by</dt>
                  <dd className="font-mono">{rowDetail.in}</dd>
                </div>
              </dl>
              {strongest.length > 0 && (
                <>
                  <p className="mt-3 text-[9px] uppercase tracking-[0.06em] text-[var(--text-faint)]">
                    Strongest links
                  </p>
                  <ul className="mt-1 space-y-0.5">
                    {strongest.map((link) => (
                      <li
                        key={`${link.out ? 'o' : 'i'}:${link.other}`}
                        className="flex items-baseline gap-1.5 text-[10px]"
                      >
                        <span className="shrink-0 text-[var(--text-faint)]">
                          {link.out ? '→' : '←'}
                        </span>
                        <span className="min-w-0 flex-1 truncate text-[var(--text-tertiary)]">
                          {label2(axis[link.other] ?? '')}
                        </span>
                        <span className="shrink-0 font-mono text-[var(--text-faint)]">
                          {link.weight}
                        </span>
                      </li>
                    ))}
                  </ul>
                </>
              )}
            </>
          )}
        </aside>
      </div>
    </div>
  );
}