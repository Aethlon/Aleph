// The hierarchy hook: one hierarchy, one request at a time.
//
// Follows the `useDocumentSymbols` shape - a debounce, an explicit loading flag,
// an `error` that separates "no server" from "the request failed", and no cache
// of its own - because the panel above it needs the same three states, and
// deciding them in two places is how a spinner ends up permanent.
//
// What differs from the outline is the SHAPE of the work. An outline is one
// request whose whole answer arrives at once. A hierarchy is one request per
// node, on demand, so this hook owns which symbol the tree is rooted at, which
// direction each level is asked in, and the one thing that must never go wrong:
// a recursive function.
//
// The cycle guard itself lives in `lib/lsp/hierarchy.ts`. This hook's share of
// that contract is that it never auto-expands: a level is fetched only because
// someone clicked its row, so an answer containing the node it was asked about
// arrives as a recursive leaf and the chain stops there.
//
// Every level request is a `pending` SLOT IN STATE rather than a floating
// promise, which is what makes the three hard cases fall out instead of needing
// special handling:
//
//   - A slow answer for a node the user has since collapsed is dropped, because
//     the effect checks that the node is still where the slot says it is.
//   - A second click while a request is in flight is a no-op, not a second
//     request, because the slot is occupied.
//   - An unmount mid-request writes nothing, because the cleanup bumps the
//     generation counter every writer checks.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { getLspClient } from '../lib/lsp/lspClient';
import { extForName, pathToUri } from '../lib/editor/editorPaths';
import {
  applyLevel,
  collapseNode,
  defaultDirection,
  directionsFor,
  emptyTree,
  flatten,
  isExpandable,
  markLoading,
  nodeAt,
  rootNode,
  type HierarchyDirection,
  type HierarchyKind,
  type HierarchyNode,
  type HierarchyTree,
} from '../lib/lsp/hierarchy';
import type { HierarchyAnswer, HierarchySymbol } from '../lib/lsp/lspClient';

/** How long after the caret settles the root question is asked. */
const ROOT_DEBOUNCE_MS = 250;

/** A level request in flight, identified by the node it was asked for. */
interface PendingLevel {
  /** The chain of keys from the root down to the node, inclusive. */
  path: string[];
  /** Bumped per request, so a late answer can be told from a current one. */
  generation: number;
}

/** What a caller can do with the tree. */
export interface UseHierarchyResult {
  tree: HierarchyTree;
  /** The root question or a level question is in flight. */
  loading: boolean;
  kind: HierarchyKind;
  setKind: (kind: HierarchyKind) => void;
  direction: HierarchyDirection;
  setDirection: (direction: HierarchyDirection) => void;
  /** Re-root on a symbol the user picked, instead of the caret's. */
  focusSymbol: (item: HierarchySymbol | null) => void;
  /** Expand or collapse the node at `path`. */
  toggle: (path: readonly string[]) => void;
  /** Ask the root question again after a failure. */
  retry: () => void;
  /** Every node, root first, depth-first - for a list renderer. */
  rows: HierarchyNode[];
}

/**
 * The hierarchy for the symbol under the caret in `path`.
 *
 * `line`/`column` are 1-based as monaco counts them, because every caller of this
 * hook holds a monaco position, and converting at the boundary here would be a
 * conversion the caller then has to undo.
 */
export function useHierarchy(path: string, line: number, column: number): UseHierarchyResult {
  const [kind, setKindState] = useState<HierarchyKind>('call');
  const [direction, setDirectionState] = useState<HierarchyDirection>(() => defaultDirection('call'));
  const [tree, setTree] = useState<HierarchyTree>(() => emptyTree('call', defaultDirection('call')));
  /** An explicit root, when the user picked one instead of using the caret. */
  const [picked, setPicked] = useState<HierarchySymbol | null>(null);
  const [pending, setPending] = useState<PendingLevel | null>(null);
  const [rootLoading, setRootLoading] = useState(false);
  const [nonce, setNonce] = useState(0);

  const name = useMemo(() => path.split(/[/\\]/).pop() ?? path, [path]);
  const ext = useMemo(() => extForName(name), [name]);
  const uri = useMemo(() => (path ? pathToUri(path) : ''), [path]);

  /**
   * Bumped whenever the tree's identity changes - file, caret, family,
   * direction, picked root. Every in-flight answer is stamped with the value it
   * was requested under and dropped when it no longer matches, which is what
   * makes "the user moved on while the server was thinking" a non-event.
   */
  const generationRef = useRef(0);
  /** The slot already asked, as `generation:path` - see the level effect. */
  const askedRef = useRef('');
  const invalidate = useCallback(() => {
    generationRef.current += 1;
    setPending(null);
    askedRef.current = '';
    return generationRef.current;
  }, []);

  // Moving to another file drops the picked symbol: it belongs to a file the user
  // has left, and a hierarchy rooted in it answers questions about code that is
  // no longer on screen.
  useEffect(() => {
    setPicked(null);
  }, [path]);

  // -- the root question ----------------------------------------------------
  useEffect(() => {
    const generation = invalidate();
    if (!uri || !ext) return;
    const client = getLspClient();
    if (!client.isRunning(ext)) {
      setTree({
        ...emptyTree(kind, direction),
        error: `No language server is running for .${ext} files.`,
      });
      return;
    }
    // A server that has already refused this family is not asked again. Only a
    // request that came back "method not found" gets here - a server that merely
    // declared no `callHierarchyProvider` is `unknown`, because its `initialize`
    // reply may simply not have been readable when the probe ran, and refusing
    // to ask a capable server is worse than spending one round trip.
    const support = kind === 'call' ? client.callHierarchySupport(ext) : client.typeHierarchySupport(ext);
    if (support === 'missing') {
      setTree({ ...emptyTree(kind, direction), unsupported: true });
      return;
    }

    const timer = setTimeout(() => {
      setRootLoading(true);
      const position = { line: line - 1, character: column - 1 };
      const ask = picked
        ? Promise.resolve<HierarchyAnswer<HierarchySymbol>>({ ok: true, items: [picked] })
        : kind === 'call'
          ? client.prepareCallHierarchy(ext, uri, position.line, position.character)
          : client.prepareTypeHierarchy(ext, uri, position.line, position.character);
      void ask.then((answer) => {
        if (generationRef.current !== generation) return;
        setRootLoading(false);
        if (!answer.ok) {
          setTree({
            ...emptyTree(kind, direction),
            unsupported: answer.reason === 'unsupported',
            error: answer.reason === 'failed' ? 'The language server did not answer.' : null,
          });
          return;
        }
        const first = answer.items[0];
        // No symbol at the caret is a result, not a failure, and not the
        // unsupported state either: an empty tree with nothing to show.
        setTree(first ? { ...emptyTree(kind, direction), nodes: [rootNode(first)] } : emptyTree(kind, direction));
      });
    }, ROOT_DEBOUNCE_MS);
    return () => clearTimeout(timer);
  }, [uri, ext, line, column, kind, direction, picked, nonce, invalidate]);

  // -- one level, on demand -------------------------------------------------
  //
  // Driven from `pending` rather than fired inside `toggle`, so the request is
  // part of the render lifecycle: a click arriving while another level is in
  // flight is ignored rather than racing it, and an unmount cancels it.
  useEffect(() => {
    if (!pending || !tree.nodes.length || !ext) return;
    const parent = nodeAt(tree.nodes, pending.path);
    if (!parent) {
      setPending(null);
      return;
    }
    const client = getLspClient();
    const { generation } = pending;
    const stamp = `${generation}:${pending.path.join('/')}`;
    // One request per slot, not one per render. `markLoading` replaces the tree,
    // which re-runs this effect with the same slot still occupied; without this
    // latch every one of those renders would ask again, which is how a single
    // click becomes a dozen requests for the same node.
    if (askedRef.current === stamp) return;
    askedRef.current = stamp;
    const ask =
      kind === 'call'
        ? direction === 'incoming'
          ? client.callHierarchyIncomingCalls(ext, parent.item)
          : client.callHierarchyOutgoingCalls(ext, parent.item)
        : direction === 'supertypes'
          ? client.typeHierarchySupertypes(ext, parent.item)
          : client.typeHierarchySubtypes(ext, parent.item);
    void ask.then((answer) => {
      if (generationRef.current !== generation) return;
      setPending(null);
      // `applyLevel` no-ops when the node has moved or gone, so a late answer for
      // a collapsed or re-rooted node is dropped rather than grafted somewhere it
      // does not belong.
      setTree((prev) => applyLevel(prev, pending.path, answer));
    });
  }, [pending, tree.nodes, ext, kind, direction]);

  useEffect(() => {
    return () => {
      invalidate();
    };
  }, [invalidate]);

  const setKind = useCallback((next: HierarchyKind) => {
    invalidate();
    setKindState(next);
    setDirectionState(defaultDirection(next));
    setPicked(null);
    setTree(emptyTree(next, defaultDirection(next)));
  }, [invalidate]);

  const setDirection = useCallback(
    (next: HierarchyDirection) => {
      if (!directionsFor(kind).includes(next)) return;
      invalidate();
      setDirectionState(next);
      // Switching direction drops every expansion. The children under an incoming
      // row are callers and those under an outgoing row are callees, so keeping
      // both would render a function inside its own callees.
      setTree(emptyTree(kind, next));
      setPicked(null);
    },
    [kind, invalidate],
  );

  const focusSymbol = useCallback(
    (item: HierarchySymbol | null) => {
      invalidate();
      setPicked(item);
      setTree((prev) => (item ? { ...prev, nodes: [rootNode(item)] } : prev));
    },
    [invalidate],
  );

  const retry = useCallback(() => {
    setNonce((n) => n + 1);
  }, []);

  /**
   * Expand or collapse the node at `path`.
   *
   * The root is a node like any other, so this one function serves both levels; a
   * special case for the root would be a second code path that could disagree
   * with the first about what a cycle is.
   *
   * `isExpandable` is the same predicate the row's chevron uses, so a recursive
   * or depth-capped node cannot be expanded by clicking it, by keyboard, or by
   * anything else that reaches this function.
   */
  const toggle = useCallback(
    (path: readonly string[]) => {
      if (path.length === 0) return;
      const node = nodeAt(tree.nodes, path);
      if (!node || !isExpandable(node)) return;
      if (node.state === 'loading') return;
      if (node.state === 'done') {
        setTree((prev) => collapseNode(prev, path));
        return;
      }
      setTree((prev) => ({ ...prev, nodes: markLoading(prev.nodes, path) }));
      setPending({ path: [...path], generation: generationRef.current });
    },
    [tree.nodes],
  );

  const rows = useMemo(() => flatten(tree), [tree]);
  const loading = rootLoading || pending !== null;

  return { tree, loading, kind, setKind, direction, setDirection, focusSymbol, toggle, retry, rows };
}