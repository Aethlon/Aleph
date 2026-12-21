// Outline panel - hierarchical document-symbol tree for the active file.
//
// Consumes the shared useDocumentSymbols cache (same data the editor
// breadcrumbs use). Exported so AppShell can mount it wherever it fits
// (activity-rail panel, side tab, etc.). All colors via var(--*) tokens;
// row density matches FileTree (~28px rows).
//
// The project-level half of the file panel's context lives in
// `ProjectContextPanel.tsx` — that one needs the stores, this one must stay
// importable without them (see `__tests__/symbolChainAtLine.test.ts`).
import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  WarningCircleIcon as AlertCircleIcon,
  ArrowRightIcon as ArrowRight01Icon,
  CubeIcon as BoxIcon,
  BracketsCurlyIcon as BracketsIcon,
  CodeIcon,
  CubeIcon,
  DatabaseIcon,
  FunctionIcon,
  CodeIcon as SourceCodeIcon,
  MathOperationsIcon as VariableIcon,
} from '@phosphor-icons/react';
import { useDocumentSymbols, useMonacoCursorLine, type DocumentSymbolNode } from '../../hooks/useDocumentSymbols';
import { Loader } from '../../packages/motion';

type OutlineIconDef = Parameters<typeof PhosphorIcon>[0]['icon'];

export interface OutlinePanelProps {
  /** File path whose symbols should be outlined. */
  path: string;
  /** Jump target - Monaco line/column numbers (1-based). */
  onJump: (line: number, column?: number) => void;
  className?: string;
  /**
   * Optional pre-computed ancestor chain of symbol names (outermost first),
   * e.g. from the breadcrumb helper. When omitted, the active chain is
   * derived internally from `cursorLine` via symbolChainAtLine().
   */
  activeChain?: string[];
  /**
   * Cursor line (1-based Monaco numbering) used when activeChain is absent.
   * Optional: when omitted the panel tracks the focused Monaco editor itself,
   * so the highlight works without any host wiring.
   */
  cursorLine?: number;
  /**
   * Reports how many symbols are listed, so a host can put the number in the
   * shared `.haru-badge` next to its section header. Optional: without it the
   * panel just renders.
   */
  onCountChange?: (count: number) => void;
}

interface FlatRow {
  id: string;
  name: string;
  kind: number;
  line: number; // LSP 0-based start line
  column: number; // LSP 0-based start character
  depth: number;
  hasChildren: boolean;
  detail?: string;
}

/**
 * Names of the symbol chain containing `line` (LSP 0-based), outermost
 * first. Iterative port of the breadcrumb findCrumbChain walk, without the
 * depth cap (outline highlight benefits from full depth).
 */
export function symbolChainAtLine(symbols: DocumentSymbolNode[], line: number): string[] {
  const chain: string[] = [];
  let level = symbols;
  for (;;) {
    const found = level.find((s) => {
      const start = s.range?.start.line;
      const end = s.range?.end?.line ?? start;
      return start !== undefined && end !== undefined && line >= start && line <= end;
    });
    if (!found || typeof found.name !== 'string' || found.name.length === 0) break;
    chain.push(found.name);
    const children = Array.isArray(found.children) ? found.children : [];
    if (children.length === 0) break;
    level = children;
  }
  return chain;
}

function iconForKind(kind: number): OutlineIconDef {
  switch (kind) {
    case 2: // Module
    case 3: // Namespace
      return CubeIcon;
    case 4: // Package
      return BracketsIcon;
    case 5: // Class
      return BoxIcon;
    case 6: // Method
    case 9: // Constructor
      return FunctionIcon;
    case 10: // Property
    case 12: // Variable
    case 13: // Constant
    case 7: // Field
    case 8: // EnumMember
      return VariableIcon;
    case 11: // Enum
      return DatabaseIcon;
    default:
      return CodeIcon;
  }
}

function colorForKind(kind: number): string {
  if (kind === 5 || kind === 10 || kind === 11 || kind === 23) return 'var(--accent-2, var(--info))';
  if (kind === 6 || kind === 9 || kind === 12) return 'var(--info, var(--accent))';
  if (kind === 7 || kind === 8 || kind === 13 || kind === 14) return 'var(--warning, var(--text-muted))';
  return 'var(--text-dim, var(--text-muted))';
}

/** Flatten the symbol tree into visible rows honouring collapsed ids. */
function flattenSymbols(symbols: DocumentSymbolNode[], collapsed: Set<string>): FlatRow[] {
  const rows: FlatRow[] = [];
  const walk = (nodes: DocumentSymbolNode[], depth: number, prefix: string): void => {
    nodes.forEach((s, i) => {
      if (!s || typeof s.name !== 'string' || s.name.length === 0 || !s.range?.start) return;
      const id = `${prefix}${i}`;
      const hasChildren = Array.isArray(s.children) && s.children.length > 0;
      rows.push({
        id,
        name: s.name,
        kind: s.kind ?? 0,
        line: s.range.start.line,
        column: s.range.start.character ?? 0,
        depth,
        hasChildren,
        detail: typeof s.detail === 'string' && s.detail ? s.detail : undefined,
      });
      if (hasChildren && !collapsed.has(id)) walk(s.children!, depth + 1, `${id}.`);
    });
  };
  walk(symbols, 0, '');
  return rows;
}

function OutlinePanelInner({ path, onJump, className, activeChain, cursorLine, onCountChange }: OutlinePanelProps) {
  const { symbols, loading, error } = useDocumentSymbols(path);
  const trackedCursorLine = useMonacoCursorLine(path);
  const [collapsed, setCollapsed] = useState<Set<string>>(() => new Set());
  /** The one row in the outline's tab order; arrows move it. */
  const [cursor, setCursor] = useState(0);

  const toggleCollapse = useCallback((id: string) => {
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  }, []);

  const rows = useMemo(() => flattenSymbols(symbols, collapsed), [symbols, collapsed]);

  // The host's section header shows the count in the shared `.haru-badge`; the
  // panel is the only thing that knows it, so it hands the number up.
  useEffect(() => {
    onCountChange?.(rows.length);
  }, [rows.length, onCountChange]);

  // Active chain: explicit prop wins; otherwise derive from the cursor line —
  // the prop if the host passes one, else the focused editor we track.
  const effectiveCursorLine = cursorLine ?? trackedCursorLine ?? undefined;
  const chain = useMemo(
    () => activeChain ?? (effectiveCursorLine ? symbolChainAtLine(symbols, effectiveCursorLine - 1) : []),
    [activeChain, effectiveCursorLine, symbols],
  );
  // Highlight every member of the chain: match by name AND by being one of
  // the chain's start lines (guards against duplicate names elsewhere).
  const chainLines = useMemo(() => {
    const lines = new Set<number>();
    const collect = (s: DocumentSymbolNode): void => {
      if (chain.includes(s.name ?? '') && s.range?.start) lines.add(s.range.start.line);
      for (const c of s.children ?? []) collect(c);
    };
    for (const s of symbols) collect(s);
    return lines;
  }, [symbols, chain]);

  /* -- keyboard: arrows walk the outline, Enter jumps to the symbol -------- */
  const treeRef = useRef<HTMLDivElement>(null);

  const focusRow = useCallback((index: number) => {
    const clamped = Math.max(0, Math.min(index, rows.length - 1));
    setCursor(clamped);
    treeRef.current?.querySelector<HTMLElement>(`[data-outline-index="${clamped}"]`)?.focus();
  }, [rows.length]);

  const onKeyDown = (e: React.KeyboardEvent) => {
    // The row the key came from, not the last row React re-rendered: a click
    // and a keystroke can land in the same tick, and the outline must act on
    // the row the user is actually looking at.
    const host = (e.target as HTMLElement).closest<HTMLElement>('[data-outline-index]');
    const from = host?.getAttribute('data-outline-index');
    const at = from === null || from === undefined ? Math.min(cursor, rows.length - 1) : Number(from);
    const row = rows[at];
    if (!row) return;
    const collapsedHere = collapsed.has(row.id);
    switch (e.key) {
      case 'ArrowDown':
        e.preventDefault();
        focusRow(at + 1);
        break;
      case 'ArrowUp':
        e.preventDefault();
        focusRow(at - 1);
        break;
      case 'Home':
        e.preventDefault();
        focusRow(0);
        break;
      case 'End':
        e.preventDefault();
        focusRow(rows.length - 1);
        break;
      case 'ArrowRight':
        e.preventDefault();
        if (row.hasChildren && collapsedHere) toggleCollapse(row.id);
        else if (row.hasChildren) focusRow(at + 1);
        break;
      case 'ArrowLeft': {
        e.preventDefault();
        if (row.hasChildren && !collapsedHere) {
          toggleCollapse(row.id);
          break;
        }
        const parentIndex = rows.findIndex((r, i) => i < at && r.depth === row.depth - 1);
        if (parentIndex >= 0) focusRow(parentIndex);
        break;
      }
      case 'Enter':
      case ' ':
        e.preventDefault();
        onJump(row.line + 1, row.column + 1);
        break;
      default:
    }
  };

  if (rows.length === 0) {
    return (
      <div className={className} style={{ height: '100%', overflow: 'auto', display: 'flex', alignItems: 'center', justifyContent: 'center' }}>
        <div className="haru-empty">
          {error ? (
            <>
              <span className="haru-empty-icon" style={{ color: 'var(--error)' }}>
                <PhosphorIcon icon={AlertCircleIcon} size={22} strokeWidth={1.5} color="currentColor" />
              </span>
              <span className="haru-empty-sentence" style={{ color: 'var(--text-main)' }}>No symbols available</span>
              <span className="haru-empty-hint">{error}</span>
            </>
          ) : loading ? (
            <>
              <span className="haru-empty-icon">
                <PhosphorIcon icon={SourceCodeIcon} size={22} strokeWidth={1.5} color="currentColor" />
              </span>
              <Loader variant="dots" size={4} gap={3} style={{ color: 'var(--accent)' }} />
              <span className="haru-empty-hint">
                Reading symbols from the language server…
              </span>
            </>
          ) : (
            <>
              <span className="haru-empty-icon">
                <PhosphorIcon icon={SourceCodeIcon} size={22} strokeWidth={1.5} color="currentColor" />
              </span>
              <span className="haru-empty-sentence">No symbols yet</span>
              <span className="haru-empty-hint">
                Symbols appear once the language server finishes indexing this file.
              </span>
            </>
          )}
        </div>
      </div>
    );
  }

  return (
    <div
      ref={treeRef}
      className={className}
      style={{ height: '100%', overflow: 'auto', padding: '2px 4px', scrollbarWidth: 'thin' }}
      role="tree"
      aria-label="Document outline"
      onKeyDown={onKeyDown}
    >
      {rows.map((row, i) => {
        const active = chainLines.has(row.line) && chain.includes(row.name);
        return (
          <div
            key={row.id}
            className="haru-row"
            role="treeitem"
            aria-level={row.depth + 1}
            aria-expanded={row.hasChildren ? !collapsed.has(row.id) : undefined}
            aria-selected={active}
            data-outline-index={i}
            tabIndex={i === cursor ? 0 : -1}
            title={row.detail ? `${row.name}${row.detail}` : row.name}
            onClick={() => onJump(row.line + 1, row.column + 1)}
            onFocus={() => setCursor(i)}
            style={{ paddingLeft: 4 + row.depth * 12, cursor: 'pointer' }}
          >
            {row.hasChildren ? (
              <span
                className="haru-row-icon"
                role="presentation"
                onClick={(e) => {
                  e.stopPropagation();
                  toggleCollapse(row.id);
                }}
                title={collapsed.has(row.id) ? 'Expand' : 'Collapse'}
              >
                <PhosphorIcon
                  icon={ArrowRight01Icon}
                  size={11}
                  strokeWidth={1.75}
                  style={{ transform: collapsed.has(row.id) ? 'none' : 'rotate(90deg)', transition: 'transform 120ms ease' }}
                />
              </span>
            ) : (
              <span style={{ width: 13, flexShrink: 0 }} />
            )}
            <span className="haru-row-icon">
              <PhosphorIcon icon={iconForKind(row.kind)} size={12} strokeWidth={1.5} color={colorForKind(row.kind)} />
            </span>
            {/* Symbol names are identifiers, so they are set in the mono face -
                the same affordance a file extension gets in the tree. */}
            <span className="haru-row-label haru-row-label-mono">{row.name}</span>
            {row.detail && <span className="haru-row-meta">{row.detail}</span>}
          </div>
        );
      })}
    </div>
  );
}

export const OutlinePanel = memo(OutlinePanelInner);
export default OutlinePanel;
