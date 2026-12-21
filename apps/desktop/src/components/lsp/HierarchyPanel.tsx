// The hierarchy panel - call hierarchy and type hierarchy for the file on screen.
//
// Where it lives, and why not beside the outline:
//
//   The outline is a sidebar panel because it answers "what is in THIS file" -
//   one file, one tree, no cross-file jumping, and it fits the 260-520px rail.
//   A hierarchy is the opposite: every row is a position in a DIFFERENT file, so
//   the primary action on a row is to leave the panel and navigate. A panel whose
//   main verb is "go somewhere else" wants the whole stage, the way `view:memory`
//   does - and HARU already has exactly one mechanism for "a panel in the
//   workbench centre": a `view:<id>` tab. So this is
//   `openViewTab('hierarchy', 'Hierarchy')`, registered in
//   `viewTabs/builtinViews.tsx` alongside the other two. That buys the tab strip,
//   Ctrl+W, splits and maximize for free, and adds no third navigation mechanism.
//
// The panel is per-FILE, like the outline, not per-cursor: `view:hierarchy`
// follows the active text tab the way the outline does, and the caret inside it
// is only the DEFAULT root. A user who wants a different symbol picks one from
// the file's own outline (the shared `useDocumentSymbols` cache the breadcrumb
// chain uses), which is what `focusSymbol` is for.
//
// The three states that matter, in the words the style guide asks for - icon,
// one sentence, one action:
//
//   - UNSUPPORTED. No `callHierarchyProvider` / `typeHierarchyProvider`, or a
//     server that answered "method not found". One sentence, and NO retry, because
//     retrying cannot change the answer. This is the state that must never render
//     as a blank panel or a spinner that never stops.
//   - EMPTY. The server answered that there is no symbol at the caret. A result,
//     and worded as one.
//   - ERROR. The request failed transiently, with a Retry.
//
// Every row is `file:line` labelled and click-navigable through the two
// mechanisms the rest of the app already uses: `openSlidePanel` to put the file in
// a tab, then the `haru:goto-line` event for the position. A row also expands -
// the same row is both "go here" and "show me its callers", which is what makes
// "expand further" work without a mode switch.
import { memo, useCallback, useEffect, useMemo, useState, type ReactNode } from 'react';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  ArrowRightIcon as ArrowRight01Icon,
  XIcon as Cancel01Icon,
  FunctionIcon,
  TreeStructureIcon as HierarchySquare03Icon,
  ArrowClockwiseIcon as Refresh01Icon,
} from '@phosphor-icons/react';
import { useStore } from '../../store';
import { useHierarchy } from '../../hooks/useHierarchy';
import { useDocumentSymbols, type DocumentSymbolNode } from '../../hooks/useDocumentSymbols';
import { monaco, pathToUri } from '../../lib/editor/monacoSetup';
import {
  callSiteLine,
  directionLabel,
  directionsFor,
  isExpandable,
  type HierarchyDirection,
  type HierarchyKind,
  type HierarchyNode,
} from '../../lib/lsp/hierarchy';
import { pathFromUri } from '../editor/findUsages';
import { Loader } from '../../packages/motion';

/** `…/parent/file.ext` - two segments, which is all a row has room for. */
function fileLabel(path: string): string {
  const parts = path.replace(/\\/g, '/').split('/');
  return parts.length <= 2 ? path : `…/${parts.slice(-2).join('/')}`;
}

/** The 1-based line a node's own name is on. */
function nodeLine(node: HierarchyNode): number {
  const line = node.item.selectionRange?.start?.line;
  return (typeof line === 'number' ? line : 0) + 1;
}

/** The 1-based column a node's own name is at. */
function nodeColumn(node: HierarchyNode): number {
  const column = node.item.selectionRange?.start?.character;
  return (typeof column === 'number' ? column : 0) + 1;
}

/** The 1-based caret position of the focused editor, or (1, 1) with no editor. */
function useCaretPosition(path: string): { line: number; column: number } {
  const uri = useMemo(() => (path ? pathToUri(path) : ''), [path]);
  const [position, setPosition] = useState({ line: 1, column: 1 });

  useEffect(() => {
    if (!uri) return;
    const read = () => {
      const editor = monaco.editor
        .getEditors()
        .find((e) => e.hasTextFocus() && e.getModel()?.uri.toString() === uri);
      const next = editor?.getPosition();
      const line = next?.lineNumber ?? 1;
      const column = next?.column ?? 1;
      setPosition((prev) => (prev.line === line && prev.column === column ? prev : { line, column }));
    };
    read();
    // Monaco publishes no global cursor event, so the editors are polled by
    // subscription - the same resolution `useMonacoCursorLine` uses, with the
    // column added because `prepareCallHierarchy` needs a position and not a line.
    const disposables = monaco.editor.getEditors().flatMap((editor) => [
      editor.onDidChangeCursorPosition(read),
      editor.onDidFocusEditorText(read),
    ]);
    // Focus can leave for the panel itself and come back, and the caret does not
    // move while it is away - so `focusin` is the signal that re-reads it.
    document.addEventListener('focusin', read);
    return () => {
      for (const disposable of disposables) disposable.dispose();
      document.removeEventListener('focusin', read);
    };
  }, [uri]);

  return position;
}

/** Every symbol of the file, flattened to a pickable list. */
function flatSymbols(nodes: DocumentSymbolNode[], out: DocumentSymbolNode[] = []): DocumentSymbolNode[] {
  for (const node of nodes) {
    if (!node?.range?.start || !node.name) continue;
    out.push(node);
    if (node.children?.length) flatSymbols(node.children, out);
  }
  return out;
}

/** The range shapes `DocumentSymbolNode` carries. */
interface SymbolRangeLike {
  start?: { line?: number; character?: number };
  end?: { line?: number; character?: number };
}

/**
 * A `DocumentSymbolNode` range as the `LspRange` a hierarchy item needs.
 *
 * A document symbol's `end` is optional (it is declared that way on
 * `DocumentSymbolNode`), so a node that carries only a start becomes a
 * zero-height range at that line rather than a range full of `undefined`.
 */
function toRange(range: SymbolRangeLike | undefined): {
  start: { line: number; character: number };
  end: { line: number; character: number };
} {
  const line = range?.start?.line ?? 0;
  const character = range?.start?.character ?? 0;
  return {
    start: { line, character },
    end: { line: range?.end?.line ?? line, character: range?.end?.character ?? character },
  };
}

/**
 * The chain of keys from the root down to `row`.
 *
 * Derived from the flat row order by depth rather than carried in each row, so a
 * row cannot claim a path that does not lead to it - which is the one invariant
 * the cycle guard depends on.
 */
function pathToKeyPath(rows: HierarchyNode[], row: HierarchyNode): string[] {
  const out: string[] = [];
  let index = rows.indexOf(row);
  let depth = row.depth;
  while (index >= 0 && depth >= 0) {
    const candidate = rows[index];
    if (candidate.depth <= depth) {
      out.unshift(candidate.key);
      if (candidate.depth === 0) break;
      depth = candidate.depth - 1;
    }
    index -= 1;
  }
  return out;
}

function HierarchyPanelInner() {
  const activeTabPath = useStore((s) => s.slidePanelActiveTab);
  const activeKind = useStore((s) => s.slidePanelTabs.find((t) => t.path === s.slidePanelActiveTab)?.kind);
  const openSlidePanel = useStore((s) => s.openSlidePanel);

  // The same rule the outline uses (`AppShell`: a `view:` tab has no path on
  // disk), so the hierarchy follows the file the user is looking at and not the
  // panel itself.
  const path = activeKind === 'text' && activeTabPath ? activeTabPath : null;
  const caret = useCaretPosition(path ?? '');
  const { tree, loading, kind, setKind, direction, setDirection, focusSymbol, toggle, retry, rows } = useHierarchy(
    path ?? '',
    caret.line,
    caret.column,
  );
  const { symbols } = useDocumentSymbols(path ?? '', Boolean(path));
  const [pickerOpen, setPickerOpen] = useState(false);
  const pickable = useMemo(() => flatSymbols(symbols), [symbols]);

  /**
   * Navigate to a node: open its file, then jump.
   *
   * `openSlidePanel` is awaited even when the file is already open - it is the one
   * call that puts a file in a pane - and the jump is dispatched either way,
   * because a failure there still means the file may already be showing.
   */
  const reveal = useCallback(
    async (node: HierarchyNode) => {
      const target = pathFromUri(node.item.uri);
      if (!target) return;
      try {
        await openSlidePanel(target);
      } catch {
        /* already open, or the pane is full - the jump below still lands */
      }
      window.dispatchEvent(
        new CustomEvent('haru:goto-line', {
          detail: { path: target, line: nodeLine(node), column: nodeColumn(node) },
        }),
      );
    },
    [openSlidePanel],
  );

  /**
   * Root the tree on a symbol the user picked rather than the caret's.
   *
   * The document-symbol list is already in the file's own LSP coordinates, which
   * are the coordinates `prepareCallHierarchy` takes - so the only thing that
   * could get this wrong is a `+1`, and there is none here.
   */
  const pick = useCallback(
    (node: DocumentSymbolNode) => {
      if (!node.range?.start || !node.name) return;
      const range = toRange(node.range);
      focusSymbol({
        name: node.name,
        kind: node.kind ?? 12,
        detail: node.detail,
        uri: pathToUri(path ?? ''),
        range,
        // `selectionRange` is the name inside the declaration, which is the
        // position a jump should land on; the whole range is the fallback.
        selectionRange: node.selectionRange?.start ? toRange(node.selectionRange) : range,
      });
      setPickerOpen(false);
    },
    [focusSymbol, path],
  );

  const body = !path ? (
    <State
      icon={<PhosphorIcon icon={FunctionIcon} size={22} strokeWidth={1.3} color="var(--text-dim)" />}
      sentence="Open a file to see who calls its symbols and what they call."
    />
  ) : tree.unsupported ? (
    <State
      icon={<PhosphorIcon icon={Cancel01Icon} size={22} strokeWidth={1.3} color="var(--text-dim)" />}
      sentence={
        kind === 'call'
          ? 'The language server for this file does not support call hierarchy.'
          : 'The language server for this file does not support type hierarchy.'
      }
    />
  ) : tree.error ? (
    <State
      tone="error"
      icon={<PhosphorIcon icon={Cancel01Icon} size={22} strokeWidth={1.3} color="var(--error)" />}
      sentence={tree.error}
      action={
        <button type="button" className="editor-action-btn" onClick={retry} title="Ask the language server again">
          <PhosphorIcon icon={Refresh01Icon} size={11} strokeWidth={1.6} color="currentColor" />
          <span>Retry</span>
        </button>
      }
    />
  ) : tree.nodes.length === 0 ? (
    <State
      busy={loading}
      icon={
        loading ? (
          <Loader size={4} gap={3} style={{ color: 'var(--accent)' }} />
        ) : (
          <PhosphorIcon icon={FunctionIcon} size={22} strokeWidth={1.3} color="var(--text-faint)" />
        )
      }
      sentence={
        loading
          ? 'Asking the language server'
          : `No symbol at the caret of ${path.split(/[/\\]/).pop() ?? path}. Put the cursor on a function or a type.`
      }
      action={
        pickable.length > 0 ? (
          <button
            type="button"
            className="editor-action-btn"
            onClick={() => setPickerOpen(true)}
            title="Pick a symbol in this file"
          >
            <span>Pick a symbol</span>
          </button>
        ) : undefined
      }
    />
  ) : (
    <div style={{ flex: 1, minHeight: 0, overflow: 'auto', padding: '6px 6px' }} role="tree" aria-label="Symbol hierarchy">
      {pickerOpen && (
        <SymbolPicker symbols={pickable} onPick={pick} onClose={() => setPickerOpen(false)} />
      )}
      {rows.map((row) => (
        <HierarchyRow
          key={`${row.key}#${row.depth}`}
          row={row}
          path={pathToKeyPath(rows, row)}
          direction={direction}
          onToggle={toggle}
          onReveal={reveal}
        />
      ))}
    </div>
  );

  return (
    <div
      data-testid="hierarchy-panel"
      style={{
        display: 'flex', flexDirection: 'column', height: '100%', minHeight: 0,
        background: 'var(--bg-base)',
      }}
    >
      <div
        style={{
          display: 'flex', alignItems: 'center', gap: 6, padding: '6px 12px',
          flexShrink: 0, borderBottom: '1px solid var(--border-subtle)',
        }}
      >
        <PhosphorIcon icon={HierarchySquare03Icon} size={13} strokeWidth={1.6} color="var(--text-dim)" />
        <span style={{ fontSize: 'var(--font-2xs)', color: 'var(--text-main)' }}>Hierarchy</span>
        <div style={{ flex: 1, minWidth: 0 }} />
        <Switch
          options={(['call', 'type'] as const).map((option) => ({
            value: option as string,
            label: option === 'call' ? 'Calls' : 'Types',
            title: option === 'call' ? 'Call hierarchy' : 'Type hierarchy',
          }))}
          selected={kind}
          onChange={(value) => setKind(value as HierarchyKind)}
        />
        <Switch
          options={directionsFor(kind).map((option) => ({
            value: option,
            label: directionLabel(option),
            title: `Show ${directionLabel(option).toLowerCase()}`,
          }))}
          selected={direction}
          onChange={(value) => setDirection(value as HierarchyDirection)}
        />
        <button
          type="button"
          className="editor-action-btn"
          onClick={() => setPickerOpen((open) => !open)}
          title="Pick a different symbol in this file"
          aria-label="Pick a different symbol in this file"
          aria-pressed={pickerOpen}
        >
          <PhosphorIcon icon={FunctionIcon} size={13} strokeWidth={1.5} color="currentColor" />
        </button>
      </div>
      {body}
    </div>
  );
}

export const HierarchyPanel = memo(HierarchyPanelInner);
export default HierarchyPanel;

/** Guide §5: icon + one sentence (+ one action). Never a spinner of its own. */
function State({
  icon,
  sentence,
  action,
  tone,
  busy,
}: {
  icon: ReactNode;
  sentence: string;
  action?: ReactNode;
  tone?: 'error';
  busy?: boolean;
}) {
  return (
    <div
      role="status"
      style={{
        flex: 1, minHeight: 0, display: 'flex', flexDirection: 'column',
        alignItems: 'center', justifyContent: 'center', gap: 10,
        padding: '32px 20px', textAlign: 'center',
      }}
    >
      <span style={{ color: tone === 'error' ? 'var(--error)' : 'var(--text-dim)', display: 'flex' }}>{icon}</span>
      <span style={{ fontSize: 'var(--font-xs)', color: 'var(--text-main)', maxWidth: 340, lineHeight: 1.5 }}>
        {sentence}
      </span>
      {busy && <Loader size={4} gap={3} style={{ color: 'var(--accent)' }} />}
      {action}
    </div>
  );
}

/** A segmented control: the family switch and the direction switch are the same. */
function Switch({
  options,
  selected,
  onChange,
}: {
  options: { value: string; label: string; title: string }[];
  selected: string;
  onChange: (value: string) => void;
}) {
  return (
    <div style={{ display: 'flex', gap: 2, padding: 2, borderRadius: 'var(--radius-sm)', background: 'var(--overlay-hover)' }}>
      {options.map((option) => (
        <button
          key={option.value}
          type="button"
          onClick={() => onChange(option.value)}
          aria-pressed={selected === option.value}
          title={option.title}
          style={{
            fontFamily: 'var(--font-ui)', fontSize: 'var(--font-3xs)',
            padding: '2px 8px', borderRadius: 'var(--radius-sm)', cursor: 'pointer', border: 'none',
            background: selected === option.value ? 'var(--overlay-active)' : 'transparent',
            color: selected === option.value ? 'var(--text-main)' : 'var(--text-dim)',
          }}
        >
          {option.label}
        </button>
      ))}
    </div>
  );
}

/**
 * One row: name, where it is, and an expander when it has one.
 *
 * Two targets on one row, because that is the interaction: the label navigates and
 * the chevron expands. A recursive row keeps the name clickable and loses the
 * chevron, which is how "this function calls itself" reads without a hang.
 */
function HierarchyRow({
  row,
  path,
  direction,
  onToggle,
  onReveal,
}: {
  row: HierarchyNode;
  path: string[];
  direction: HierarchyDirection;
  onToggle: (path: readonly string[]) => void;
  onReveal: (node: HierarchyNode) => Promise<void>;
}) {
  const expandable = isExpandable(row);
  const expanded = expandable && row.state === 'done';
  const site = callSiteLine(row);
  const showSite = site !== null && direction !== 'supertypes' && direction !== 'subtypes';
  const file = fileLabel(pathFromUri(row.item.uri));
  return (
    <div
      role="treeitem"
      aria-level={row.depth + 1}
      aria-expanded={expandable ? expanded : undefined}
      data-hierarchy-key={row.key}
      data-recursive={row.recursive ? 'true' : undefined}
      style={{
        display: 'flex', alignItems: 'center', gap: 5, minHeight: 24,
        paddingLeft: 6 + row.depth * 14, paddingRight: 8,
        borderRadius: 'var(--radius-sm)', whiteSpace: 'nowrap',
      }}
      onMouseEnter={(e) => { e.currentTarget.style.background = 'var(--bg-hover)'; }}
      onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; }}
    >
      {expandable ? (
        <button
          type="button"
          onClick={() => onToggle(path)}
          disabled={row.state === 'loading'}
          title={expanded ? 'Collapse' : `Show ${directionLabel(direction).toLowerCase()}`}
          aria-label={expanded ? 'Collapse' : `Show ${directionLabel(direction).toLowerCase()}`}
          style={{
            display: 'flex', flexShrink: 0, padding: 1, borderRadius: 3, cursor: 'pointer',
            border: 'none', background: 'transparent', color: 'var(--text-faint, var(--text-dim))',
          }}
        >
          {row.state === 'loading' ? (
            <Loader size={3} gap={2} style={{ color: 'var(--accent)' }} />
          ) : (
            <PhosphorIcon
              icon={ArrowRight01Icon}
              size={11}
              strokeWidth={1.75}
              style={{ transform: expanded ? 'rotate(90deg)' : 'none', transition: 'transform 120ms ease' }}
            />
          )}
        </button>
      ) : (
        <span
          style={{ width: 15, flexShrink: 0 }}
          title={row.recursive ? 'Recursive — already shown above' : 'Depth limit reached'}
        />
      )}
      <button
        type="button"
        onClick={() => void onReveal(row)}
        title={`${row.item.uri}:${nodeLine(row)}`}
        style={{
          display: 'flex', alignItems: 'center', gap: 5, minWidth: 0, flex: 1,
          border: 'none', background: 'transparent', cursor: 'pointer', padding: 0, textAlign: 'left',
        }}
      >
        <PhosphorIcon icon={FunctionIcon} size={12} strokeWidth={1.5} color="var(--info, var(--accent))" />
        <span
          style={{
            fontSize: 'var(--font-xs)', fontFamily: 'var(--font-mono)',
            color: row.recursive ? 'var(--text-dim)' : 'var(--text-main)',
            overflow: 'hidden', textOverflow: 'ellipsis',
          }}
        >
          {row.item.name}
        </span>
        {row.recursive && (
          <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--warning, var(--text-dim))' }}>recursive</span>
        )}
        {row.truncated && (
          <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-faint, var(--text-dim))' }}>depth limit</span>
        )}
        <span style={{ flex: 1, minWidth: 0 }} />
        <span
          style={{
            fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono)',
            color: 'var(--text-faint, var(--text-dim))',
            overflow: 'hidden', textOverflow: 'ellipsis',
          }}
        >
          {showSite ? `${file}:${site}` : file}
        </span>
      </button>
    </div>
  );
}

/** The symbol picker: the file's own outline, as a way to choose a root. */
function SymbolPicker({
  symbols,
  onPick,
  onClose,
}: {
  symbols: DocumentSymbolNode[];
  onPick: (node: DocumentSymbolNode) => void;
  onClose: () => void;
}) {
  return (
    <div
      role="listbox"
      aria-label="Symbols in this file"
      style={{
        marginBottom: 6, maxHeight: 220, overflow: 'auto', padding: 4,
        borderRadius: 'var(--radius-input)', border: '1px solid var(--border-subtle)', background: 'var(--bg-surface)',
      }}
    >
      {symbols.length === 0 ? (
        <div style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', padding: '6px 8px' }}>
          This file has no symbols yet.
        </div>
      ) : (
        symbols.map((node, index) => (
          <button
            key={`${node.name}-${index}`}
            type="button"
            role="option"
            aria-selected={false}
            onClick={() => onPick(node)}
            style={{
              display: 'block', width: '100%', textAlign: 'left', cursor: 'pointer',
              border: 'none', background: 'transparent', borderRadius: 'var(--radius-sm)', padding: '3px 8px',
              fontFamily: 'var(--font-mono)', fontSize: 'var(--font-3xs)', color: 'var(--text-muted)',
            }}
            onMouseEnter={(e) => { e.currentTarget.style.background = 'var(--overlay-hover)'; }}
            onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; }}
          >
            {node.name}
          </button>
        ))
      )}
      <button
        type="button"
        onClick={onClose}
        style={{
          marginTop: 4, fontSize: 'var(--font-3xs)', cursor: 'pointer', border: 'none',
          background: 'transparent', color: 'var(--text-dim)', padding: '2px 8px',
        }}
      >
        Close
      </button>
    </div>
  );
}

