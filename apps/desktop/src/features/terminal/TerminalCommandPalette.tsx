// The dock command palette - an overlay over the dock with a search field and
// the filtered rows.
//
// It is a PALETTE, not a menu: it is opened by typing, the query narrows it,
// and the whole list is keyboard-driven. The rows come from `commandPalette.ts`
// (which owns which commands exist and how they rank); this file owns the
// chrome, the keys, and turning a chosen row into an action.
//
// Where the actions land is `TerminalPanel`'s job - it already owns the tab
// strip, the context menu and every terminal action, so the palette dispatches
// and the panel listens. That keeps the two components independent: the palette
// has no store import at all.
//
// Chrome follows the style guide: dock card surface, no drawn borders for
// hover (alpha washes only), Hugeicons glyphs, `var(--*)` tokens exclusively,
// and a 200ms fade on the overlay.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  CaretUpIcon as ArrowUp01Icon,
  CaretDownIcon as ArrowDown01Icon,
  ColumnsIcon as LayoutTwoColumnIcon,
  RowsIcon as LayoutTwoRowIcon,
  SlidersHorizontalIcon,
  SlidersIcon as SlidersVerticalIcon,
  PlusIcon as Add01Icon,
  XIcon as Cancel01Icon,
  TrashIcon as Delete01Icon,
  EraserIcon as Eraser01Icon,
  SquareIcon,
  ArrowRightIcon as ArrowRight01Icon,
  ArrowLeftIcon as ArrowLeft01Icon,
  MagnifyingGlassIcon as Search01Icon,
  PlayIcon,
} from '@phosphor-icons/react';
import {
  PALETTE_GROUP_LABELS,
  actionableIndex,
  buildPaletteActions,
  clampPaletteResults,
  filterPalette,
  moveSelection,
  type PaletteAction,
  type PaletteContext,
  type PaletteIcon,
} from './commandPalette';

/** Fired with the chosen row. `TerminalPanel` is the listener. */
export const PALETTE_RUN_EVENT = 'haru:terminal-palette-run';
/** Open the palette. Anything may dispatch this - the dock button does. */
export const PALETTE_OPEN_EVENT = 'haru:terminal-palette-open';

export interface PaletteRunDetail {
  run: unknown;
  id: string;
}

const ICONS: Record<PaletteIcon, typeof LayoutTwoColumnIcon> = {
  'split-right': LayoutTwoColumnIcon,
  'split-down': LayoutTwoRowIcon,
  'even-out': SlidersHorizontalIcon,
  'even-out-all': SlidersVerticalIcon,
  new: Add01Icon,
  'close-pane': Delete01Icon,
  'close-all': Cancel01Icon,
  kill: SquareIcon,
  clear: Eraser01Icon,
  focus: ArrowRight01Icon,
  'next-tab': ArrowRight01Icon,
  'prev-tab': ArrowLeft01Icon,
  search: Search01Icon,
  settings: SlidersHorizontalIcon,
  run: PlayIcon,
};

/** Group heading state, so a query that crosses groups keeps the headings. */
interface PaletteRow {
  kind: 'group' | 'action';
  key: string;
  label?: string;
  action?: PaletteAction;
}

function toRows(actions: PaletteAction[]): PaletteRow[] {
  const rows: PaletteRow[] = [];
  let current = '';
  for (const action of actions) {
    if (action.group !== current) {
      current = action.group;
      rows.push({
        kind: 'group',
        key: `group:${current}`,
        label: PALETTE_GROUP_LABELS[action.group],
      });
    }
    rows.push({ kind: 'action', key: action.id, action });
  }
  return rows;
}

export function TerminalCommandPalette({
  open,
  context,
  onClose,
}: {
  open: boolean;
  context: PaletteContext;
  onClose: () => void;
}) {
  const [query, setQuery] = useState('');
  const [selected, setSelected] = useState(0);
  const inputRef = useRef<HTMLInputElement>(null);
  const listRef = useRef<HTMLDivElement>(null);

  const all = useMemo(() => buildPaletteActions(context), [context]);
  const results = useMemo(() => clampPaletteResults(filterPalette(all, query)), [all, query]);

  useEffect(() => {
    if (!open) return;
    setQuery('');
    setSelected(0);
    // Focus after paint, so the webview has the field in the tree first.
    const timer = setTimeout(() => inputRef.current?.focus(), 0);
    return () => clearTimeout(timer);
  }, [open]);

  // A query that narrows the list must not leave the selection past its end -
  // Enter would then run a row the user cannot see.
  useEffect(() => {
    setSelected((current) => (current >= results.length ? Math.max(0, results.length - 1) : current));
  }, [results.length]);

  const choose = useCallback(
    (index: number) => {
      const at = actionableIndex(results, index);
      if (at === -1 || at === null) return;
      const action = results[at];
      if (!action) return;
      window.dispatchEvent(
        new CustomEvent<PaletteRunDetail>(PALETTE_RUN_EVENT, { detail: { run: action.run, id: action.id } }),
      );
      onClose();
    },
    [results, onClose],
  );

  const onKeyDown = useCallback(
    (event: React.KeyboardEvent) => {
      if (event.key === 'ArrowDown') {
        event.preventDefault();
        setSelected((current) => moveSelection(current, 1, results.length));
        return;
      }
      if (event.key === 'ArrowUp') {
        event.preventDefault();
        setSelected((current) => moveSelection(current, -1, results.length));
        return;
      }
      if (event.key === 'Home') {
        event.preventDefault();
        setSelected(0);
        return;
      }
      if (event.key === 'End') {
        event.preventDefault();
        setSelected(Math.max(0, results.length - 1));
        return;
      }
      if (event.key === 'Enter') {
        event.preventDefault();
        choose(selected);
        return;
      }
      if (event.key === 'Escape') {
        event.preventDefault();
        onClose();
      }
    },
    [results.length, selected, choose, onClose],
  );

  // Keep the selected row in view without stealing the caret from the input.
  useEffect(() => {
    const list = listRef.current;
    if (!list) return;
    const row = list.querySelector<HTMLElement>('[data-palette-selected="true"]');
    // Guarded: `scrollIntoView` is a browser API, and a host without it (a
    // stripped webview, a test DOM) must not take the palette down with it.
    if (typeof row?.scrollIntoView === 'function') row.scrollIntoView({ block: 'nearest' });
  }, [selected, results.length]);

  const rows = toRows(results);
  let actionIndex = -1;

  return (
    <AnimatePresence>
      {open ? (
        <motion.div
          key="haru-terminal-palette"
          role="dialog"
          aria-label="Terminal commands"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={{ duration: 0.16, ease: [0.16, 1, 0.3, 1] }}
          style={{
            position: 'absolute',
            inset: 0,
            zIndex: 40,
            display: 'flex',
            justifyContent: 'center',
            alignItems: 'flex-start',
            paddingTop: 24,
            background: 'var(--overlay-hover)',
          }}
          onMouseDown={(event) => {
            if (event.target === event.currentTarget) onClose();
          }}
        >
          <div
            style={{
              width: 'min(520px, calc(100% - 32px))',
              maxHeight: 'calc(100% - 48px)',
              display: 'flex',
              flexDirection: 'column',
              borderRadius: 'var(--dock-radius)',
              background: 'var(--bg-surface)',
              boxShadow: 'var(--dock-shadow), var(--dock-ring)',
              overflow: 'hidden',
            }}
          >
            <div
              style={{
                display: 'flex',
                alignItems: 'center',
                gap: 8,
                padding: '8px 10px',
                borderBottom: '1px solid var(--dock-ring)',
                flexShrink: 0,
              }}
            >
              <span style={{ display: 'flex', color: 'var(--text-faint)' }}>
                <PhosphorIcon icon={Search01Icon} size={14} strokeWidth={1.6} color="currentColor" />
              </span>
              <input
                ref={inputRef}
                value={query}
                onChange={(event) => setQuery(event.target.value)}
                onKeyDown={onKeyDown}
                placeholder="Find or run a terminal command"
                aria-label="Find or run a terminal command"
                style={{
                  flex: 1,
                  minWidth: 0,
                  background: 'transparent',
                  border: 'none',
                  outline: 'none',
                  color: 'var(--text-main)',
                  fontFamily: 'var(--font-sans)',
                  fontSize: 'var(--font-sm)',
                }}
              />
              <span className="haru-kbd">Esc</span>
            </div>

            <div ref={listRef} style={{ flex: 1, minHeight: 0, overflowY: 'auto', padding: 4 }}>
              {results.length === 0 ? (
                <div
                  style={{
                    padding: '18px 12px',
                    textAlign: 'center',
                    fontFamily: 'var(--font-sans)',
                    fontSize: 'var(--font-xs)',
                    color: 'var(--text-dim)',
                  }}
                >
                  Nothing matches “{query}”.
                </div>
              ) : (
                rows.map((row) => {
                  if (row.kind === 'group') {
                    return (
                      <div
                        key={row.key}
                        style={{
                          padding: '8px 10px 4px',
                          fontFamily: 'var(--font-sans)',
                          fontSize: 'var(--font-3xs)',
                          letterSpacing: '0.04em',
                          textTransform: 'uppercase',
                          color: 'var(--text-faint)',
                        }}
                      >
                        {row.label}
                      </div>
                    );
                  }
                  const action = row.action!;
                  actionIndex += 1;
                  const at = actionIndex;
                  const isSelected = at === selected;
                  const disabled = action.enabled === false;
                  return (
                    <button
                      key={row.key}
                      type="button"
                      data-palette-selected={isSelected ? 'true' : 'false'}
                      data-palette-action={action.id}
                      disabled={disabled}
                      title={disabled ? action.disabledReason : action.detail || action.label}
                      onMouseMove={() => setSelected(at)}
                      onClick={() => choose(at)}
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        gap: 8,
                        width: '100%',
                        padding: '6px 10px',
                        border: 'none',
                        borderRadius: 6,
                        background: isSelected && !disabled ? 'var(--overlay-active)' : 'transparent',
                        color: disabled ? 'var(--text-faint)' : 'var(--text-main)',
                        cursor: disabled ? 'default' : 'pointer',
                        textAlign: 'left',
                        fontFamily: 'var(--font-sans)',
                        fontSize: 'var(--font-xs)',
                        transition: 'background 0.12s cubic-bezier(0.16, 1, 0.3, 1)',
                      }}
                    >
                      <span style={{ display: 'flex', flexShrink: 0, color: 'var(--text-dim)' }}>
                        <PhosphorIcon icon={ICONS[action.icon]} size={13} strokeWidth={1.6} color="currentColor" />
                      </span>
                      <span
                        style={{
                          flex: 1,
                          minWidth: 0,
                          overflow: 'hidden',
                          textOverflow: 'ellipsis',
                          whiteSpace: 'nowrap',
                        }}
                      >
                        {action.label}
                      </span>
                      {action.detail ? (
                        <span
                          style={{
                            fontFamily: 'var(--font-mono)',
                            fontSize: 'var(--font-3xs)',
                            color: 'var(--text-faint)',
                            maxWidth: 190,
                            overflow: 'hidden',
                            textOverflow: 'ellipsis',
                            whiteSpace: 'nowrap',
                            flexShrink: 0,
                          }}
                        >
                          {action.detail}
                        </span>
                      ) : null}
                      {action.hint ? <span className="haru-kbd">{action.hint}</span> : null}
                    </button>
                  );
                })
              )}
            </div>

            <div
              style={{
                display: 'flex',
                alignItems: 'center',
                gap: 10,
                padding: '6px 10px',
                borderTop: '1px solid var(--dock-ring)',
                flexShrink: 0,
              }}
            >
              <span style={{ display: 'flex', color: 'var(--text-faint)' }}>
                <PhosphorIcon icon={ArrowUp01Icon} size={11} strokeWidth={1.7} color="currentColor" />
              </span>
              <span style={{ display: 'flex', color: 'var(--text-faint)' }}>
                <PhosphorIcon icon={ArrowDown01Icon} size={11} strokeWidth={1.7} color="currentColor" />
              </span>
              <span className="haru-kbd">to move</span>
              <span className="haru-kbd">Enter</span>
              <span style={{ fontFamily: 'var(--font-sans)', fontSize: 'var(--font-3xs)', color: 'var(--text-faint)' }}>
                to run
              </span>
              <span style={{ flex: 1 }} />
              <span style={{ fontFamily: 'var(--font-sans)', fontSize: 'var(--font-3xs)', color: 'var(--text-faint)' }}>
                {results.length} of {all.length}
              </span>
            </div>
          </div>
        </motion.div>
      ) : null}
    </AnimatePresence>
  );
}

export default TerminalCommandPalette;
