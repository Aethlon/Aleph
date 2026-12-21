import { useCallback, useEffect, useState } from 'react';
import { viewerMerkle, hexOf, type MerkleNodeView } from '../lib/api/vantaViewer';
import { Notice } from './OverviewTab';

/**
 * The Merkle tree: a hash per directory folding its children in path order.
 *
 * This is the mechanism that detects a change without re-reading a file, and the
 * property worth seeing is the **early cutoff** — a reformat moves a file's
 * content hash and leaves its AST hash alone, so propagation stops there and
 * nothing downstream is invalidated. The tree here is reconstructed from the
 * store's current hashes rather than diffed across runs, because a diff needs
 * both sides and the engine does not retain them.
 */
export default function MerkleTab({ dir }: { dir: string }) {
  const [tree, setTree] = useState<MerkleNodeView | null>(null);
  const [rootHash, setRootHash] = useState(0);
  const [counts, setCounts] = useState({ files: 0, dirs: 0 });
  const [open, setOpen] = useState<Set<string>>(new Set());
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const view = await viewerMerkle(dir);
      setTree(view.root);
      setRootHash(view.root_hash);
      setCounts({ files: view.file_count, dirs: view.directory_count });
      // Expand the top level only: a 2,000-file tree open at every depth is
      // unusable, and the interesting shape is one or two levels down.
      setOpen(new Set());
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, [dir]);

  useEffect(() => {
    void load();
  }, [load]);

  if (loading) return <Notice text="Rebuilding the tree from stored hashes…" />;
  if (error) return <Notice text={error} tone="error" />;
  if (!tree) return <Notice text="Nothing indexed yet" detail="The tree is built from what the store holds." />;

  const toggle = (path: string) =>
    setOpen((current) => {
      const next = new Set(current);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });

  return (
    <div className="flex h-full min-h-0 flex-col">
      <div className="flex flex-wrap items-baseline gap-x-3 gap-y-1 border-b border-[var(--border-subtle)] px-4 py-2.5 text-[11px]">
        <span className="font-mono text-[10px] text-[var(--text-tertiary)]">
          root <span className="text-[var(--text-main)]">{hexOf(rootHash)}</span>
        </span>
        <span className="text-[var(--text-faint)]">·</span>
        <span>{counts.files} files</span>
        <span>{counts.dirs} directories</span>
        <button
          type="button"
          onClick={() => void load()}
          className="ml-auto rounded-[var(--radius-button)] px-2 py-0.5 text-[var(--text-tertiary)] transition-colors duration-[var(--fast)] hover:bg-[var(--bg-hover)]"
        >
          Refresh
        </button>
      </div>

      <div className="min-h-0 flex-1 overflow-auto p-3">
        <TreeNode node={tree} depth={0} open={open} onToggle={toggle} />
      </div>

      <footer className="border-t border-[var(--border-subtle)] px-4 py-2 text-[9px] leading-[1.5] text-[var(--text-faint)]">
        A directory hash folds its children in path order, so a file that moved changes the tree even when its content is
        identical. A reformat moves the content hash only — which is what stops propagation there.
      </footer>
    </div>
  );
}

function TreeNode({
  node,
  depth,
  open,
  onToggle,
}: {
  node: MerkleNodeView;
  depth: number;
  open: Set<string>;
  onToggle: (path: string) => void;
}) {
  const isFile = node.kind === 'file';
  const expanded = open.has(node.path);
  const hasChildren = node.children.length > 0;

  return (
    <div>
      <div className="flex items-center gap-1.5 rounded-[var(--radius-sm)] px-1 py-[3px]" style={{ paddingLeft: `${depth * 13}px` }}>
        {hasChildren ? (
          <button
            type="button"
            onClick={() => onToggle(node.path)}
            className="w-3 shrink-0 text-[9px] text-[var(--text-tertiary)]"
            aria-label={expanded ? 'Collapse' : 'Expand'}
          >
            {expanded ? '−' : '+'}
          </button>
        ) : (
          <span className="w-3 shrink-0" />
        )}
        <span className="truncate text-[11px] text-[var(--text-main)]">
          {node.path === '' ? '(root)' : (node.path.split('/').pop() ?? node.path)}
        </span>
        {isFile ? (
          <span className="ml-auto shrink-0 font-mono text-[9px] text-[var(--text-faint)]">{hexOf(node.hash).slice(0, 8)}</span>
        ) : (
          <span className="ml-auto flex shrink-0 items-center gap-2">
            <span className="text-[9px] text-[var(--text-faint)]">{node.files} files</span>
            <span className="font-mono text-[9px] text-[var(--text-tertiary)]">{hexOf(node.hash).slice(0, 8)}</span>
          </span>
        )}
      </div>
      {expanded && hasChildren && (
        <div>
          {node.children.map((child) => (
            <TreeNode key={child.path} node={child} depth={depth + 1} open={open} onToggle={onToggle} />
          ))}
        </div>
      )}
    </div>
  );
}
