/**
 * The references list for the symbol under the caret.
 *
 * "Find all references" needs a place to put an ANSWER. monaco already has one
 * (its own references widget, driven by the `ReferenceProvider` that
 * `monacoSetup.registerLspProviders` registers), and that widget is what powers
 * the peek view - but it is unthemed monaco chrome, it cannot be asserted on,
 * and it wants the same bottom dock the blame HUD and the conflict prompt
 * already use. So the list is ours, and it answers from the SAME call the
 * provider makes: `getLspClient().getReferences(ext, uri, line, column)` — no
 * new wire protocol and no new backend command.
 *
 * Docked to the bottom of the editor host rather than floated over the
 * workspace: it describes the file on screen, and the style guide keeps
 * floating mid-screen cards out of the shell.
 *
 * Every result opens the way the rest of the app navigates — `openSlidePanel`
 * to put the file in a tab, then the existing `haru:goto-line` event for the
 * position - so a hit in another pane, a hit in a file that is not open, and a
 * hit in the file already on screen all take one path.
 */
import { memo, useEffect, useMemo, useRef, useState } from 'react';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  ArrowRightIcon as ArrowRight01Icon,
  XIcon as Cancel01Icon,
  ListMagnifyingGlassIcon as SearchList01Icon,
} from '@phosphor-icons/react';
import { useStore } from '../../store';
import { Loader } from '../../packages/motion';
import type { UsageGroup, UsageHit } from './findUsages';

export interface EditorFindUsagesProps {
  /** The file the search started in - its hits are listed first. */
  originPath: string;
  symbol: string;
  groups: UsageGroup[];
  /** The server has not answered yet. */
  loading?: boolean;
  /** The server did not answer - different from "answered: none". */
  failed?: boolean;
  onClose: () => void;
}

/** Cap on the preview text kept in a row. A minified bundle's 40 000-character
 *  line renders as one truncated span either way; keeping it whole would put
 *  the whole file into the DOM per result. */
const PREVIEW_CHARS = 200;

function fileLabel(path: string): string {
  const parts = path.replace(/\\/g, '/').split('/');
  return parts.length <= 2 ? path : `…/${parts.slice(-2).join('/')}`;
}

interface Row {
  group: UsageGroup;
  hit: UsageHit;
  /** Position in the flat order, which is what the keyboard cursor indexes. */
  index: number;
}

function EditorFindUsages({ originPath, symbol, groups, loading = false, failed = false, onClose }: EditorFindUsagesProps) {
  const [selected, setSelected] = useState(0);
  const bodyRef = useRef<HTMLDivElement | null>(null);
  const openSlidePanel = useStore((s) => s.openSlidePanel);

  // Origin first, then a stable alphabetical order, so the same search twice in
  // a row produces the same list and the keyboard cursor keeps meaning the same
  // row. The flat list is built alongside, with a key per hit, so rendering
  // resolves a row's cursor position by lookup instead of by a scan per row.
  const { ordered, rows, total, indexByHit } = useMemo(() => {
    const sorted = [...groups].sort((a, b) => {
      if (a.path === originPath) return b.path === originPath ? a.path.localeCompare(b.path) : -1;
      if (b.path === originPath) return 1;
      return a.path.localeCompare(b.path);
    });
    const flat: Row[] = [];
    const index = new Map<string, number>();
    for (const group of sorted) {
      for (const hit of group.hits) {
        index.set(hitKey(group.path, hit), flat.length);
        flat.push({ group, hit, index: flat.length });
      }
    }
    return { ordered: sorted, rows: flat, total: flat.length, indexByHit: index };
  }, [groups, originPath]);

  const clamped = total === 0 ? 0 : Math.min(selected, total - 1);

  useEffect(() => {
    setSelected(0);
  }, [symbol, originPath]);

  // Keep the keyboard cursor in view: a 300-result list scrolled by arrow keys
  // is unusable without it. Optional because `scrollIntoView` is absent in a
  // bare DOM implementation, and a missing scroll helper must not take the list
  // down with it.
  useEffect(() => {
    bodyRef.current?.querySelector<HTMLElement>('[aria-selected="true"]')?.scrollIntoView?.({ block: 'nearest' });
  }, [clamped, groups, loading]);

  async function reveal(path: string, hit: UsageHit): Promise<void> {
    try {
      await openSlidePanel(path);
    } catch {
      /* already open, or the pane is full - the jump below still lands, because
         `haru:goto-line` is dispatched either way */
    }
    window.dispatchEvent(
      new CustomEvent('haru:goto-line', {
        detail: { path, line: hit.line, column: hit.column },
      }),
    );
  }

  // The key handler is registered once and reads the live list through a ref:
  // re-binding a document-level listener on every result would mean listener
  // churn proportional to the answer, and this list is a singleton for the
  // surface. Arrow keys work while the list is loading too - the row they land
  // on is the one Enter would open - so they are not gated on the answer.
  const liveRef = useRef({ rows, clamped, total, onClose, reveal });
  liveRef.current = { rows, clamped, total, onClose, reveal };

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      const live = liveRef.current;
      if (e.key === 'Escape') {
        e.preventDefault();
        live.onClose();
        return;
      }
      if (live.total === 0) return;
      if (e.key === 'ArrowDown') {
        e.preventDefault();
        setSelected((i) => Math.min(live.total - 1, Math.min(i, live.total - 1) + 1));
        return;
      }
      if (e.key === 'ArrowUp') {
        e.preventDefault();
        setSelected((i) => Math.max(0, Math.min(i, live.total - 1) - 1));
        return;
      }
      if (e.key === 'Enter') {
        e.preventDefault();
        const row = live.rows[live.clamped];
        if (row) void live.reveal(row.group.path, row.hit);
      }
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, []);

  return (
    <div className="haru-usages" role="region" aria-label={`References to ${symbol}`}>
      <div className="haru-usages__header">
        <PhosphorIcon icon={SearchList01Icon} size={13} strokeWidth={1.5} color="var(--text-dim)" />
        <span className="haru-usages__title">
          {loading
            ? 'Finding references to'
            : total === 1
              ? '1 reference to'
              : `${total} references to`}{' '}
          <span className="haru-usages__symbol">{symbol}</span>
        </span>
        <div style={{ flex: 1, minWidth: 0 }} />
        {total > 0 && !loading && (
          <span className="haru-usages__count">
            {clamped + 1}/{total}
          </span>
        )}
        <button
          type="button"
          className="editor-action-btn"
          onClick={onClose}
          title="Close the references list (Esc)"
          aria-label="Close the references list"
        >
          <PhosphorIcon icon={Cancel01Icon} size={13} strokeWidth={1.5} color="currentColor" />
        </button>
      </div>
      <div className="haru-usages__body" ref={bodyRef}>
        {loading ? (
          // A panel that says "no references found" while the request is still in
          // flight is worse than no panel: it answers a question nobody asked
          // yet. The running state is the house ProgressDots, never a spinner.
          <div className="haru-usages__empty" style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <Loader size={3} gap={2} />
            <span>Asking the language server</span>
          </div>
        ) : failed ? (
          // Not the empty answer: the server never answered, and "No references
          // found" would claim a fact nobody established.
          <div className="haru-usages__empty" role="alert">
            The language server is not running for this file, so it did not answer
            this query. Retry once it is running rather than reading this as
            &ldquo;no references&rdquo;.
          </div>
        ) : total === 0 ? (
          <div className="haru-usages__empty">
            No references found. The language server answers this query - while it is not
            running for this file the list reads empty rather than wrong.
          </div>
        ) : (
          ordered.map((group) => (
            <div key={group.path}>
              <div className="haru-usages__file" title={group.path}>
                <PhosphorIcon icon={ArrowRight01Icon} size={9} strokeWidth={2} color="var(--text-faint)" />
                <span className="haru-usages__file-name">{fileLabel(group.path)}</span>
                <span className="haru-usages__count">{group.hits.length}</span>
              </div>
              {group.hits.map((hit) => {
                const index = indexByHit.get(hitKey(group.path, hit)) ?? -1;
                const selectedHere = index === clamped;
                return (
                  <button
                    key={`${hit.line}:${hit.column}`}
                    type="button"
                    className="haru-usages__hit"
                    aria-selected={selectedHere}
                    data-usage-hit={index}
                    tabIndex={selectedHere ? 0 : -1}
                    onClick={() => { setSelected(index); void reveal(group.path, hit); }}
                    title={`${group.path}:${hit.line}`}
                  >
                    <span className="haru-usages__hit-line">{hit.line}</span>
                    <span className="haru-usages__hit-preview">
                      {hit.preview.slice(0, PREVIEW_CHARS)}
                    </span>
                  </button>
                );
              })}
            </div>
          ))
        )}
      </div>
    </div>
  );
}

/** A hit is unique per (file, line, column) - that is what the reference
 *  provider guarantees - so this keys it for the cursor lookup. */
function hitKey(path: string, hit: UsageHit): string {
  return `${path}|${hit.line}|${hit.column}`;
}

export default memo(EditorFindUsages);
