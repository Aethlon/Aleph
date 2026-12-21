import {
  Fragment,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from 'react';
import {
  ArrowDownIcon,
  ArrowUpIcon,
  CaretDownIcon,
  CaretRightIcon,
  CheckIcon,
  FileIcon,
  FolderIcon,
  FolderOpenIcon,
  MagnifyingGlassIcon,
  XIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import type { ScmPrChangedFile } from '../../lib/api/scm';
import './pr-file-navigator.css';

interface FileNode {
  kind: 'file';
  key: string;
  name: string;
  path: string;
  file: ScmPrChangedFile;
}

interface DirNode {
  kind: 'dir';
  key: string;
  label: string;
  name: string;
  children: TreeNode[];
  fileCount: number;
  additions: number;
  deletions: number;
}

type TreeNode = FileNode | DirNode;

interface RawDir {
  name: string;
  key: string;
  dirs: Map<string, RawDir>;
  files: ScmPrChangedFile[];
}

interface BuiltTree {
  tree: TreeNode[];
  ancestorsByPath: Map<string, string[]>;
  allDirKeys: string[];
}

function buildFileTree(files: ScmPrChangedFile[]): BuiltTree {
  const root: RawDir = { name: '', key: '', dirs: new Map(), files: [] };
  for (const file of files) {
    const parts = file.path.split('/').filter(Boolean);
    parts.pop();
    let dir = root;
    const acc: string[] = [];
    for (const part of parts) {
      acc.push(part);
      let child = dir.dirs.get(part);
      if (!child) {
        child = { name: part, key: acc.join('/'), dirs: new Map(), files: [] };
        dir.dirs.set(part, child);
      }
      dir = child;
    }
    dir.files.push(file);
  }

  const ancestorsByPath = new Map<string, string[]>();
  const allDirKeys: string[] = [];

  const finalize = (raw: RawDir, ancestorKeys: string[]): TreeNode[] => {
    const nodes: TreeNode[] = [];
    const dirs = [...raw.dirs.values()].sort((a, b) => a.name.localeCompare(b.name));
    for (const child of dirs) {
      // Compress single-child directory chains into one compact row, the way
      // Linear's review tree does (src/agent-window/scm instead of three rows).
      let label = child.name;
      let cur = child;
      while (cur.files.length === 0 && cur.dirs.size === 1) {
        const only = [...cur.dirs.values()][0];
        label = `${label}/${only.name}`;
        cur = only;
      }
      const key = cur.key;
      const childAncestors = [...ancestorKeys, key];
      allDirKeys.push(key);
      const children = finalize(cur, childAncestors);
      let fileCount = 0;
      let additions = 0;
      let deletions = 0;
      for (const node of children) {
        if (node.kind === 'file') {
          fileCount += 1;
          additions += node.file.additions;
          deletions += node.file.deletions;
        } else {
          fileCount += node.fileCount;
          additions += node.additions;
          deletions += node.deletions;
        }
      }
      nodes.push({
        kind: 'dir',
        key,
        label,
        name: cur.name,
        children,
        fileCount,
        additions,
        deletions,
      });
    }

    const fileNodes: FileNode[] = raw.files
      .map((file) => {
        const parts = file.path.split('/').filter(Boolean);
        const name = parts[parts.length - 1] ?? file.path;
        return { kind: 'file' as const, key: file.path, name, path: file.path, file };
      })
      .sort((a, b) => a.name.localeCompare(b.name) || a.path.localeCompare(b.path));

    for (const node of fileNodes) {
      ancestorsByPath.set(node.path, ancestorKeys);
      nodes.push(node);
    }
    return nodes;
  };

  return { tree: finalize(root, []), ancestorsByPath, allDirKeys };
}

function escapeRegExp(value: string) {
  return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function highlightText(text: string, tokens: string[]): ReactNode {
  if (tokens.length === 0) return text;
  const pattern = tokens
    .filter(Boolean)
    .map(escapeRegExp)
    .sort((a, b) => b.length - a.length)
    .join('|');
  if (!pattern) return text;
  const regex = new RegExp(`(${pattern})`, 'ig');
  const parts = text.split(regex);
  if (parts.length === 1) return text;
  return parts.map((part, index) =>
    index % 2 === 1 ? (
      <mark key={index} className="haru-pr-files-mark">
        {part}
      </mark>
    ) : (
      <Fragment key={index}>{part}</Fragment>
    ),
  );
}

function statusLetter(status: string) {
  const normalized = status.trim().toLowerCase();
  if (!normalized) return 'M';
  if (normalized.startsWith('a') || normalized.includes('add')) return 'A';
  if (normalized.startsWith('d') || normalized.includes('delet') || normalized.includes('remov')) {
    return 'D';
  }
  if (normalized.startsWith('r') || normalized.includes('renam')) return 'R';
  if (normalized.startsWith('c') || normalized.includes('cop')) return 'C';
  return 'M';
}

function folderLabel(label: string, tokens: string[]) {
  const parts = label.split('/');
  return (
    <span className="haru-pr-files-dir-label">
      {parts.map((part, index) => (
        <Fragment key={index}>
          {index > 0 ? <span className="haru-pr-files-sep">/</span> : null}
          <span
            className={
              index === parts.length - 1
                ? 'haru-pr-files-dir-name'
                : 'haru-pr-files-dir-ancestor'
            }
          >
            {highlightText(part, tokens)}
          </span>
        </Fragment>
      ))}
    </span>
  );
}

function isEditableShortcutTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  const tag = target.tagName;
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') return true;
  return Boolean(
    target.closest(
      '.monaco-editor, .cm-editor, [contenteditable="true"], [contenteditable=""], [role="textbox"], [role="combobox"]',
    ),
  );
}

function isDialogOpen(): boolean {
  const active = document.activeElement;
  if (
    active instanceof Element &&
    active.closest('[role="dialog"], [aria-modal="true"], dialog[open]')
  ) {
    return true;
  }
  const dialogs = document.querySelectorAll<HTMLElement>(
    '[role="dialog"][aria-modal="true"], dialog[open]',
  );
  for (const dialog of Array.from(dialogs)) {
    if (dialog.hidden || dialog.getAttribute('aria-hidden') === 'true') continue;
    const style = window.getComputedStyle(dialog);
    if (style.display === 'none' || style.visibility === 'hidden') continue;
    return true;
  }
  return false;
}

/**
 * J / K file navigation for the PR diff. Bound once by the PR detail surface
 * and skipped while typing in an editor/input or while a dialog is open.
 */
export function usePrFileShortcuts({
  enabled,
  onPrev,
  onNext,
}: {
  enabled: boolean;
  onPrev: () => void;
  onNext: () => void;
}) {
  const handlersRef = useRef({ onPrev, onNext });
  handlersRef.current = { onPrev, onNext };

  useEffect(() => {
    if (!enabled) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing) return;
      if (event.ctrlKey || event.metaKey || event.altKey) return;
      const key = event.key.toLowerCase();
      if (key !== 'j' && key !== 'k') return;
      if (
        isEditableShortcutTarget(event.target) ||
        isEditableShortcutTarget(document.activeElement)
      ) {
        return;
      }
      if (isDialogOpen()) return;
      event.preventDefault();
      if (key === 'j') handlersRef.current.onNext();
      else handlersRef.current.onPrev();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [enabled]);
}

export interface PrFileNavigatorProps {
  files: ScmPrChangedFile[];
  selectedPath: string | null;
  viewedPaths: ReadonlySet<string>;
  onSelectFile: (path: string) => void;
  onSetViewed: (path: string, viewed: boolean) => void;
  onPrevFile?: () => void;
  onNextFile?: () => void;
  variant?: 'panel' | 'sidebar';
  showHints?: boolean;
  emptyLabel?: string;
  ariaLabel?: string;
  className?: string;
}

export function PrFileNavigator({
  files,
  selectedPath,
  viewedPaths,
  onSelectFile,
  onSetViewed,
  onPrevFile,
  onNextFile,
  variant = 'panel',
  showHints,
  emptyLabel = 'No changed files',
  ariaLabel = 'Changed files',
  className,
}: PrFileNavigatorProps) {
  const [query, setQuery] = useState('');
  const tokens = useMemo(
    () => query.trim().toLowerCase().split(/\s+/).filter(Boolean),
    [query],
  );
  const fullTreeData = useMemo(() => buildFileTree(files), [files]);
  const filteredFiles = useMemo(() => {
    if (tokens.length === 0) return files;
    return files.filter((file) => {
      const haystack = `${file.path} ${file.previousPath ?? ''}`.toLowerCase();
      return tokens.every((token) => haystack.includes(token));
    });
  }, [files, tokens]);
  const filteredTreeData = useMemo(
    () => (tokens.length === 0 ? fullTreeData : buildFileTree(filteredFiles)),
    [tokens.length, filteredFiles, fullTreeData],
  );
  const displayTree = filteredTreeData.tree;
  const searching = tokens.length > 0;

  const [expanded, setExpanded] = useState<Set<string>>(
    () => new Set(fullTreeData.allDirKeys),
  );
  const knownDirsRef = useRef<Set<string>>(new Set(fullTreeData.allDirKeys));
  const rowRefs = useRef<Map<string, HTMLButtonElement>>(new Map());

  // Expand directories that appear after a refresh without re-opening folders
  // the reviewer collapsed themselves.
  useEffect(() => {
    const fresh = fullTreeData.allDirKeys.filter((key) => !knownDirsRef.current.has(key));
    knownDirsRef.current = new Set(fullTreeData.allDirKeys);
    if (fresh.length === 0) return;
    setExpanded((current) => {
      const next = new Set(current);
      for (const key of fresh) next.add(key);
      return next;
    });
  }, [fullTreeData]);

  // Search results always open their matching folders so no hit stays hidden.
  useEffect(() => {
    if (!searching) return;
    const keys = filteredTreeData.allDirKeys;
    if (keys.length === 0) return;
    setExpanded((current) => {
      if (keys.every((key) => current.has(key))) return current;
      const next = new Set(current);
      for (const key of keys) next.add(key);
      return next;
    });
  }, [searching, filteredTreeData]);

  // Selecting a file (click, J/K, sidebar) opens its collapsed ancestors.
  useEffect(() => {
    if (!selectedPath) return;
    const ancestors = fullTreeData.ancestorsByPath.get(selectedPath);
    if (!ancestors || ancestors.length === 0) return;
    setExpanded((current) => {
      if (ancestors.every((key) => current.has(key))) return current;
      const next = new Set(current);
      for (const key of ancestors) next.add(key);
      return next;
    });
  }, [selectedPath, fullTreeData]);

  useEffect(() => {
    if (!selectedPath) return;
    const node = rowRefs.current.get(selectedPath);
    if (!node) return;
    if (typeof node.scrollIntoView !== 'function') return;
    const reduceMotion =
      typeof window.matchMedia === 'function' &&
      window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    node.scrollIntoView({ block: 'nearest', behavior: reduceMotion ? 'auto' : 'smooth' });
  }, [selectedPath, expanded, displayTree, query]);

  const rows = useMemo(() => {
    const list: Array<{ type: 'dir'; node: DirNode; depth: number } | { type: 'file'; node: FileNode; depth: number }> = [];
    const walk = (nodes: TreeNode[], depth: number) => {
      for (const node of nodes) {
        if (node.kind === 'dir') {
          list.push({ type: 'dir', node, depth });
          if (expanded.has(node.key)) walk(node.children, depth + 1);
        } else {
          list.push({ type: 'file', node, depth });
        }
      }
    };
    walk(displayTree, 0);
    return list;
  }, [displayTree, expanded]);

  const viewedCount = useMemo(() => {
    let count = 0;
    for (const file of files) {
      if (viewedPaths.has(file.path)) count += 1;
    }
    return count;
  }, [files, viewedPaths]);
  const progress = files.length > 0 ? Math.round((viewedCount / files.length) * 100) : 0;
  const selectedIndex = selectedPath
    ? files.findIndex((file) => file.path === selectedPath)
    : -1;
  const positionLabel =
    selectedIndex >= 0 ? `${selectedIndex + 1} / ${files.length}` : `– / ${files.length}`;
  const hasNav = Boolean(onPrevFile || onNextFile);
  const hintsVisible = showHints ?? variant === 'panel';

  const toggleDir = (key: string) => {
    setExpanded((current) => {
      const next = new Set(current);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  return (
    <div
      className={`haru-pr-files${className ? ` ${className}` : ''}`}
      data-variant={variant}
    >
      <div className="haru-pr-files-search">
        <PhosphorIcon
          icon={MagnifyingGlassIcon}
          size={12}
          strokeWidth={1.7}
          color="currentColor"
          className="haru-pr-files-search-icon"
        />
        <input
          type="text"
          role="searchbox"
          className="haru-pr-files-search-input"
          placeholder="Search files by path…"
          aria-label={`Search ${ariaLabel.toLowerCase()} by path`}
          value={query}
          spellCheck={false}
          autoComplete="off"
          onChange={(event) => setQuery(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === 'Escape' && query) {
              event.preventDefault();
              event.stopPropagation();
              setQuery('');
            }
          }}
        />
        {query ? (
          <button
            type="button"
            className="haru-pr-files-search-clear"
            aria-label="Clear file search"
            onClick={() => setQuery('')}
          >
            <PhosphorIcon icon={XIcon} size={10} strokeWidth={1.8} color="currentColor" />
          </button>
        ) : null}
      </div>

      <div className="haru-pr-files-meta">
        <div className="haru-pr-files-progress">
          <span className="haru-pr-files-progress-label">
            {viewedCount} / {files.length} viewed
          </span>
          <span className="haru-pr-files-progress-track" aria-hidden="true">
            <span
              className="haru-pr-files-progress-fill"
              style={{ width: `${progress}%` }}
            />
          </span>
        </div>
        {hasNav ? (
          <div className="haru-pr-files-nav">
            <button
              type="button"
              className="haru-pr-files-nav-btn"
              aria-label="Previous file"
              title="Previous file (K)"
              disabled={files.length === 0 || !onPrevFile}
              onClick={() => onPrevFile?.()}
            >
              <PhosphorIcon icon={ArrowUpIcon} size={11} strokeWidth={1.8} color="currentColor" />
            </button>
            <span className="haru-pr-files-position" aria-live="polite">
              {positionLabel}
            </span>
            <button
              type="button"
              className="haru-pr-files-nav-btn"
              aria-label="Next file"
              title="Next file (J)"
              disabled={files.length === 0 || !onNextFile}
              onClick={() => onNextFile?.()}
            >
              <PhosphorIcon icon={ArrowDownIcon} size={11} strokeWidth={1.8} color="currentColor" />
            </button>
          </div>
        ) : null}
      </div>

      {searching ? (
        <div className="haru-pr-files-search-status">
          {filteredFiles.length} of {files.length} file{files.length === 1 ? '' : 's'}
        </div>
      ) : null}

      {files.length === 0 ? (
        <div className="haru-pr-files-empty">{emptyLabel}</div>
      ) : rows.length === 0 ? (
        <div className="haru-pr-files-empty">
          <span>No files match “{query.trim()}”</span>
          <button
            type="button"
            className="haru-pr-files-empty-action"
            onClick={() => setQuery('')}
          >
            Clear search
          </button>
        </div>
      ) : (
        <div className="haru-pr-files-tree" role="tree" aria-label={ariaLabel}>
          {rows.map((row) => {
            if (row.type === 'dir') {
              const { node, depth } = row;
              const isExpanded = expanded.has(node.key);
              return (
                <button
                  key={`dir:${node.key}`}
                  type="button"
                  role="treeitem"
                  aria-expanded={isExpanded}
                  aria-level={depth + 1}
                  className="haru-pr-files-row haru-pr-files-dir-row"
                  style={{ paddingLeft: 6 + depth * 11 }}
                  title={node.key}
                  onClick={() => toggleDir(node.key)}
                >
                  <span className="haru-pr-files-chevron" aria-hidden="true">
                    <PhosphorIcon
                      icon={isExpanded ? CaretDownIcon : CaretRightIcon}
                      size={10}
                      strokeWidth={1.8}
                      color="currentColor"
                    />
                  </span>
                  <span className="haru-pr-files-folder-icon" aria-hidden="true">
                    <PhosphorIcon
                      icon={isExpanded ? FolderOpenIcon : FolderIcon}
                      size={12}
                      strokeWidth={1.6}
                      color="currentColor"
                    />
                  </span>
                  {folderLabel(node.label, tokens)}
                  <span className="haru-pr-files-dir-count">{node.fileCount}</span>
                </button>
              );
            }

            const { node, depth } = row;
            const selected = selectedPath === node.path;
            const viewed = viewedPaths.has(node.path);
            const letter = statusLetter(node.file.status);
            return (
              <div
                key={`file:${node.path}`}
                className={`haru-pr-files-file-item${selected ? ' is-selected' : ''}${viewed ? ' is-viewed' : ''}`}
              >
                <button
                  type="button"
                  role="treeitem"
                  aria-level={depth + 1}
                  aria-selected={selected}
                  aria-current={selected ? 'true' : undefined}
                  ref={(el) => {
                    if (el) rowRefs.current.set(node.path, el);
                    else rowRefs.current.delete(node.path);
                  }}
                  className="haru-pr-files-row haru-pr-files-file-row"
                  style={{ paddingLeft: 6 + depth * 11 }}
                  title={node.path}
                  onClick={() => onSelectFile(node.path)}
                >
                  <span className="haru-pr-files-file-icon" aria-hidden="true">
                    <PhosphorIcon icon={FileIcon} size={12} strokeWidth={1.6} color="currentColor" />
                  </span>
                  <span className="haru-pr-files-name">
                    {highlightText(node.name, tokens)}
                  </span>
                  <span
                    className="haru-pr-files-status"
                    data-status={letter}
                    title={node.file.status || undefined}
                  >
                    {letter}
                  </span>
                  <span className="haru-pr-files-stat add">+{node.file.additions}</span>
                  <span className="haru-pr-files-stat del">−{node.file.deletions}</span>
                </button>
                <button
                  type="button"
                  role="checkbox"
                  aria-checked={viewed}
                  aria-label={
                    viewed
                      ? `Mark ${node.path} as unviewed`
                      : `Mark ${node.path} as viewed`
                  }
                  title={viewed ? 'Mark unviewed' : 'Mark viewed'}
                  className="haru-pr-files-check"
                  onClick={() => onSetViewed(node.path, !viewed)}
                >
                  <span className="haru-pr-files-check-box" aria-hidden="true">
                    <PhosphorIcon icon={CheckIcon} size={9} strokeWidth={2} color="currentColor" />
                  </span>
                </button>
              </div>
            );
          })}
        </div>
      )}

      {hintsVisible ? (
        <div className="haru-pr-files-hints" aria-hidden="true">
          <span className="haru-pr-files-hint">
            <kbd className="haru-kbd">J</kbd>
            <kbd className="haru-kbd">K</kbd>
            <span>next / prev file</span>
          </span>
        </div>
      ) : null}
    </div>
  );
}
