import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { motion } from 'framer-motion';
import { Virtuoso, type VirtuosoHandle } from 'react-virtuoso';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  FolderIcon as Folder01Icon,
} from '@phosphor-icons/react';
import type { FileNode } from '../../store/types';
import { MaterialFolderIcon, MaterialFileIcon } from './MaterialIcons';

export interface FileTreeDraftNode {
  parentPath: string | null;
  isDir: boolean;
  defaultName?: string;
}

interface FileTreeProps {
  nodes: FileNode[];
  expandedPaths: string[];
  onToggle: (path: string) => void;
  onSelect: (path: string) => void;
  selectedPath?: string;
  onContextMenu?: (e: React.MouseEvent, node: FileNode) => void;
  draftNode?: FileTreeDraftNode | null;
  onDraftCommit?: (name: string) => void;
  onDraftCancel?: () => void;
  renamingPath?: string;
  onRenameCommit?: (path: string, newName: string) => void;
  onRenameCancel?: () => void;
}

interface FlatRow {
  node: FileNode;
  depth: number;
}

type TreeRow =
  | ({ kind: 'node' } & FlatRow)
  | { kind: 'draft'; depth: number };

const DRAFT_ROW_KEY = '__haru_file_tree_draft__';

function sortNodes(list: FileNode[]): FileNode[] {
  return [...list].sort((a, b) => {
    if (a.is_dir && !b.is_dir) return -1;
    if (!a.is_dir && b.is_dir) return 1;
    return a.name.localeCompare(b.name);
  });
}

export function flattenFileTree(nodes: FileNode[], expandedPaths: string[]): FlatRow[] {
  const rows: FlatRow[] = [];
  const walk = (list: FileNode[], depth: number) => {
    for (const node of sortNodes(list)) {
      rows.push({ node, depth });
      if (node.is_dir && node.children && expandedPaths.includes(node.absolute_path)) {
        walk(node.children, depth + 1);
      }
    }
  };
  walk(nodes, 0);
  return rows;
}

function siblingBeforeDraft(sibling: FileNode, isDir: boolean, name: string): boolean {
  if (sibling.is_dir !== isDir) return sibling.is_dir;
  return sibling.name.localeCompare(name) < 0;
}

function rowsWithDraft(rows: FlatRow[], draft: FileTreeDraftNode): TreeRow[] {
  const name = draft.defaultName ?? '';

  let i = 0;
  let parentDepth = -1;
  if (draft.parentPath !== null) {
    while (i < rows.length && rows[i].node.absolute_path !== draft.parentPath) i++;
    if (i >= rows.length) {
      return [
        ...rows.map((r) => ({ kind: 'node' as const, node: r.node, depth: r.depth })),
        { kind: 'draft' as const, depth: 0 },
      ];
    }
    parentDepth = rows[i].depth;
    i++;
  }

  let insertAt = rows.length;
  while (i < rows.length) {
    const row = rows[i];
    if (row.depth <= parentDepth) break;
    if (row.depth === parentDepth + 1) {
      if (siblingBeforeDraft(row.node, draft.isDir, name)) {
        insertAt = i + 1;
        let j = i + 1;
        while (j < rows.length && rows[j].depth > parentDepth + 1) j++;
        i = j;
        continue;
      }
      insertAt = i;
      break;
    }
    i++;
  }

  const out: TreeRow[] = [];
  for (let k = 0; k < rows.length; k++) {
    if (k === insertAt) out.push({ kind: 'draft', depth: parentDepth + 1 });
    out.push({ kind: 'node', node: rows[k].node, depth: rows[k].depth });
  }
  if (insertAt >= rows.length) out.push({ kind: 'draft', depth: parentDepth + 1 });
  return out;
}

/* ─── SVG Icons ──────────────────────────────────────────────────────────── */

const ChevronIcon = ({ expanded }: { expanded: boolean }) => (
  <motion.svg
    width="16" height="16" viewBox="0 0 12 12" fill="none"
    className="haru-file-chevron"
    animate={{ rotate: expanded ? 90 : 0 }}
    transition={{ duration: 0.18, ease: [0.16, 1, 0.3, 1] }}
    style={{ flexShrink: 0 }}
  >
    <path
      d="M4.5 2.5L7.5 6L4.5 9.5"
      stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round"
    />
  </motion.svg>
);

/* --- Waterfall connector lines -------------------------------------------- */

function RowConnectors({ depth }: { depth: number }) {
  if (depth <= 0) return null;
  return (
    <div style={{
      position: 'absolute', left: 0, top: 0, bottom: 0,
      width: `${(depth - 1) * 18 + 10}px`, pointerEvents: 'none',
    }}>
      {Array.from({ length: depth }, (_, i) => (
        <div key={i} style={{
          position: 'absolute',
          left: `${i * 18 + 10}px`,
          top: 0,
          bottom: 0,
          width: 1,
          background: 'var(--border-subtle)',
        }} />
      ))}
    </div>
  );
}

interface FileTreeRowProps {
  node: FileNode;
  depth: number;
  /** Index into the flattened row list, so the keyboard can find this row again. */
  index: number;
  /** True for the single row that is in the tree's tab order. */
  tabStop: boolean;
  expandedPaths: string[];
  onToggle: (path: string) => void;
  onSelect: (path: string) => void;
  selectedPath?: string;
  onFocusPath: (path: string) => void;
  onContextMenu?: (e: React.MouseEvent, node: FileNode) => void;
}

/**
 * `AppShell.tsx` -> `{ stem: 'AppShell', ext: '.tsx' }`.
 *
 * The extension is rendered separately so it survives a truncated name: a file
 * called `a-really-long-module-name-for-the-sidebar-workspace-controller.tsx`
 * still shows `.tsx` at the right edge, in monospace, which is what tells you
 * what kind of file it is without a second line.
 */
function splitName(name: string): { stem: string; ext: string } {
  const dot = name.lastIndexOf('.');
  // `dot <= 0` keeps dotfiles whole: `.gitignore` has no extension.
  if (dot <= 0) return { stem: name, ext: '' };
  return { stem: name.slice(0, dot), ext: name.slice(dot) };
}

/** Counts over 99 all read as "a lot", and the chip stops resizing. */
function countLabel(count: number): string {
  return count > 99 ? '99+' : String(count);
}

const FileTreeRow = memo(function FileTreeRow({
  node, depth, index, tabStop, expandedPaths, onToggle, onSelect, selectedPath,
  onFocusPath, onContextMenu,
}: FileTreeRowProps) {
  const isExpanded = expandedPaths.includes(node.absolute_path);
  const isSelected = selectedPath === node.absolute_path;
  const { stem, ext } = splitName(node.name);

  const handleClick = () => {
    if (node.is_dir) {
      onToggle(node.absolute_path);
    } else {
      onSelect(node.absolute_path);
    }
  };

  const handleContextMenu = (e: React.MouseEvent) => {
    if (!onContextMenu) return;
    e.preventDefault();
    e.stopPropagation();
    onContextMenu(e, node);
  };

  return (
    <div style={{ position: 'relative' }}>
      <RowConnectors depth={depth} />

      {/* Row content. Hover, selection and focus all come from `.haru-row` in
          workspace.css, so this row is the same size, the same wash and the
          same focus ring as a symbol row or a history row. */}
      <div
        className="haru-row haru-file-row"
        role="treeitem"
        aria-level={depth + 1}
        aria-selected={isSelected}
        aria-expanded={node.is_dir ? isExpanded : undefined}
        data-tree-index={index}
        data-directory={node.is_dir || undefined}
        tabIndex={tabStop ? 0 : -1}
        title={node.absolute_path}
        onClick={handleClick}
        onFocus={() => onFocusPath(node.absolute_path)}
        onContextMenu={handleContextMenu}
        style={{
          paddingLeft: `${depth * 16 + 6}px`,
          cursor: 'pointer',
          letterSpacing: '-0.01em',
        }}
      >
        {/* Chevron or spacer for directories */}
        {node.is_dir ? (
          <ChevronIcon expanded={isExpanded} />
        ) : (
          <span style={{ width: 16, flexShrink: 0 }} />
        )}

        {/* Icon */}
        <span className="haru-row-icon">
          {node.is_dir ? (
            <MaterialFolderIcon name={node.name} expanded={isExpanded} />
          ) : (
            <MaterialFileIcon name={node.name} />
          )}
        </span>

        {/* Name */}
        <span className="haru-row-label">
          {stem}
          {ext ? <span className="haru-row-label-mono">{ext}</span> : null}
        </span>

        {/* Child count for directories */}
        {node.is_dir && node.children && node.children.length > 0 && (
          <span className="haru-badge">{countLabel(node.children.length)}</span>
        )}
      </div>
    </div>
  );
});

/* --- Inline editable row -------------------------------------------------- */

interface NameInputRowProps {
  depth: number;
  /** Row index in the flattened list, so the tree's keyboard can reach the input. */
  index: number;
  initialValue: string;
  icon: React.ReactNode;
  onCommit: (name: string) => void;
  onCancel: () => void;
}

function NameInputRow({ depth, index, initialValue, icon, onCommit, onCancel }: NameInputRowProps) {
  const [value, setValue] = useState(initialValue);
  const inputRef = useRef<HTMLInputElement>(null);
  const settledRef = useRef(false);

  useEffect(() => {
    const el = inputRef.current;
    if (!el) return;
    el.focus();
    const dot = initialValue.lastIndexOf('.');
    el.setSelectionRange(0, dot > 0 ? dot : initialValue.length);
  }, [initialValue]);

  const commit = () => {
    if (settledRef.current) return;
    settledRef.current = true;
    const trimmed = value.trim();
    if (!trimmed) onCancel();
    else onCommit(trimmed);
  };

  const cancel = () => {
    if (settledRef.current) return;
    settledRef.current = true;
    onCancel();
  };

  return (
    <div style={{ position: 'relative' }}>
      <RowConnectors depth={depth} />
      <div style={{
        display: 'flex',
        alignItems: 'center',
        gap: 8,
        minHeight: 'var(--row-h)',
        padding: '0 0.375rem',
        paddingLeft: `${depth * 16 + 6}px`,
        margin: '0.0625rem 0.375rem',
        borderRadius: 'var(--row-radius)',
        position: 'relative',
      }}
        data-tree-index={index}
      >
        {icon}
        <input
          ref={inputRef}
          value={value}
          onChange={(e) => setValue(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter') {
              e.preventDefault();
              commit();
            } else if (e.key === 'Escape') {
              e.preventDefault();
              cancel();
            }
          }}
          onBlur={cancel}
          spellCheck={false}
          autoComplete="off"
          style={{
            flex: 1,
            minWidth: 0,
            fontSize: 'var(--font-sm)',
            fontFamily: 'var(--font-sans)',
            fontWeight: 500,
            color: 'var(--text-main)',
            background: 'var(--bg-base)',
            border: '1px solid var(--accent)',
            borderRadius: 4,
            padding: '2px 6px',
            outline: 'none',
            letterSpacing: '-0.01em',
          }}
        />
      </div>
    </div>
  );
}

/* ─── Main FileTree ─── */
export default function FileTree({
  nodes, expandedPaths, onToggle, onSelect, selectedPath,
  onContextMenu, draftNode, onDraftCommit, onDraftCancel,
  renamingPath, onRenameCommit, onRenameCancel,
}: FileTreeProps) {
  const flatRows = useMemo(() => flattenFileTree(nodes, expandedPaths), [nodes, expandedPaths]);
  const rows = useMemo(
    () => (draftNode ? rowsWithDraft(flatRows, draftNode) : flatRows.map((r) => ({ kind: 'node' as const, node: r.node, depth: r.depth }))),
    [flatRows, draftNode],
  );

  /* -- keyboard: one tab stop, arrows move the cursor, Enter opens --------- */
  const virtuosoRef = useRef<VirtuosoHandle>(null);
  const treeRef = useRef<HTMLDivElement>(null);
  // The row the keyboard last touched. Null means "no opinion yet", which leaves
  // the tab stop on the selected file, or on the first row.
  const [focusPath, setFocusPath] = useState<string | null>(null);
  const tabStopPath =
    focusPath
    ?? selectedPath
    ?? (rows[0]?.kind === 'node' ? rows[0].node.absolute_path : null);

  const focusRow = useCallback((index: number) => {
    const clamped = Math.max(0, Math.min(index, rows.length - 1));
    const row = rows[clamped];
    if (!row) return;
    if (row.kind === 'node') setFocusPath(row.node.absolute_path);
    // Focus the row that is already in the DOM; if the keyboard jumped past the
    // rendered window, scroll first and pick it up on the next frame.
    const focusHost = () => {
      const host = treeRef.current?.querySelector<HTMLElement>(`[data-tree-index="${clamped}"]`);
      (host?.matches('input') ? host : host?.querySelector('input') ?? host)?.focus();
    };
    focusHost();
    virtuosoRef.current?.scrollToIndex({ index: clamped });
    requestAnimationFrame(focusHost);
  }, [rows]);

  const activate = useCallback((node: FileNode) => {
    if (node.is_dir) onToggle(node.absolute_path);
    else onSelect(node.absolute_path);
  }, [onToggle, onSelect]);

  const onKeyDown = (e: React.KeyboardEvent) => {
    // The row the key came from, not the row React last re-rendered: a click
    // and a keystroke can land in the same tick, and the keyboard must never
    // act on a row the user is not looking at.
    const host = (e.target as HTMLElement).closest<HTMLElement>('[data-tree-index]');
    const from = host?.getAttribute('data-tree-index');
    const at = from === null || from === undefined ? 0 : Number(from);
    const row = rows[at];
    if (!row || row.kind !== 'node') return;
    const node = row.node;
    const depth = row.depth;
    const expanded = expandedPaths.includes(node.absolute_path);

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
        // Closed folder opens; an open one steps to its first child, so a
        // keyboard user never has to jump the cursor onto the chevron.
        e.preventDefault();
        if (node.is_dir && !expanded) onToggle(node.absolute_path);
        else if (node.is_dir && rows[at + 1]?.kind === 'node' && rows[at + 1].depth > depth) focusRow(at + 1);
        break;
      case 'ArrowLeft': {
        // Open folder closes; a nested row steps out to its parent.
        e.preventDefault();
        if (node.is_dir && expanded) {
          onToggle(node.absolute_path);
          break;
        }
        const parentIndex = rows.findIndex(
          (r) => r.kind === 'node' && r.depth === depth - 1 && r.node.absolute_path !== node.absolute_path,
        );
        if (parentIndex >= 0) focusRow(parentIndex);
        break;
      }
      case 'Enter':
      case ' ':
        e.preventDefault();
        activate(node);
        break;
      default:
    }
  };

  if (rows.length === 0) {
    // An empty folder is a place, not an error: say what is here and what can
    // be done to it instead of printing four grey words in the middle.
    return (
      <div className="haru-empty">
        <span className="haru-empty-icon">
          <PhosphorIcon icon={Folder01Icon} size={24} strokeWidth={1.5} color="currentColor" />
        </span>
        <span className="haru-empty-sentence">This folder is empty.</span>
        <span className="haru-empty-hint">
          Right-click here for new file and new folder, or pick one from the context menu.
        </span>
      </div>
    );
  }

  return (
    <div
      ref={treeRef}
      className="haru-file-tree"
      role="tree"
      aria-label="Project files"
      onKeyDown={onKeyDown}
      style={{ height: '100%', minHeight: 0 }}
    >
      <Virtuoso
        ref={virtuosoRef}
        data={rows}
        computeItemKey={(_, row) => (row.kind === 'draft' ? DRAFT_ROW_KEY : row.node.absolute_path)}
        itemContent={(index, row) => {
          if (row.kind === 'draft') {
            return (
              <NameInputRow
                key={DRAFT_ROW_KEY}
                depth={row.depth}
                index={index}
                initialValue={draftNode?.defaultName ?? ''}
                icon={draftNode?.isDir
                  ? <MaterialFolderIcon name="" expanded={false} />
                  : <MaterialFileIcon name={draftNode?.defaultName ?? ''} />}
                onCommit={(name) => onDraftCommit?.(name)}
                onCancel={() => onDraftCancel?.()}
              />
            );
          }
          if (renamingPath !== undefined && renamingPath === row.node.absolute_path) {
            return (
              <NameInputRow
                depth={row.depth}
                index={index}
                initialValue={row.node.name}
                icon={row.node.is_dir
                  ? <MaterialFolderIcon name={row.node.name} expanded={false} />
                  : <MaterialFileIcon name={row.node.name} />}
                onCommit={(name) => onRenameCommit?.(row.node.absolute_path, name)}
                onCancel={() => onRenameCancel?.()}
              />
            );
          }
          return (
            <FileTreeRow
              node={row.node}
              depth={row.depth}
              index={index}
              tabStop={row.node.absolute_path === tabStopPath}
              expandedPaths={expandedPaths}
              onToggle={onToggle}
              onSelect={onSelect}
              selectedPath={selectedPath}
              onFocusPath={setFocusPath}
              onContextMenu={onContextMenu}
            />
          );
        }}
        style={{ height: '100%' }}
      />
    </div>
  );
}
