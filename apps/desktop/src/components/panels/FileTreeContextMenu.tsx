/**
 * FileTreeContextMenu - right-click menu for the explorer file tree,
 * plus the delete-confirmation dialog it can trigger.
 */
import { useEffect, useRef } from 'react';
import { motion } from 'framer-motion';
import { PhosphorIcon } from '../PhosphorIcon';
import type { Icon as IconSvgElement } from '@phosphor-icons/react';
import {
  FilePlusIcon as FileAddIcon,
  FolderPlusIcon as FolderAddIcon,
  FolderIcon as FolderTransferIcon,
  PencilSimpleIcon as PencilEdit01Icon,
  TrashIcon as Delete02Icon,
  CopyIcon as Copy01Icon,
  WarningCircleIcon as AlertCircleIcon,
} from '@phosphor-icons/react';
import type { FileNode } from '../../store/types';

const EASE = [0.16, 1, 0.3, 1] as const;

export interface FileTreeMenuState {
  x: number;
  y: number;
  node: FileNode | null;
}

interface FileTreeContextMenuProps {
  position: FileTreeMenuState;
  projectRoot: string;
  onClose: () => void;
  onNewFile: (dirPath: string | null) => void;
  onNewFolder: (dirPath: string | null) => void;
  onRename: (node: FileNode) => void;
  onMove: (node: FileNode) => void;
  onDelete: (node: FileNode) => void;
}

function parentOf(path: string): string | null {
  const idx = Math.max(path.lastIndexOf('\\'), path.lastIndexOf('/'));
  return idx >= 0 ? path.slice(0, idx) : null;
}

function targetDir(node: FileNode | null): string | null {
  if (!node) return null;
  if (node.is_dir) return node.absolute_path;
  return parentOf(node.absolute_path);
}

function normalizeSlashes(p: string): string {
  return p.replace(/\\/g, '/');
}

function relativePath(abs: string, root: string): string {
  const a = normalizeSlashes(abs);
  const r = normalizeSlashes(root).replace(/\/+$/, '');
  if (a === r || r === '') return abs.split(/[\\/]/).pop() || a;
  const prefix = r + '/';
  if (a.startsWith(prefix)) return a.slice(prefix.length);
  return abs;
}

export default function FileTreeContextMenu({
  position, projectRoot, onClose, onNewFile, onNewFolder, onRename, onMove, onDelete,
}: FileTreeContextMenuProps) {
  const ref = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const handleClick = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) onClose();
    };
    const handleKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    document.addEventListener('mousedown', handleClick);
    document.addEventListener('keydown', handleKey);
    return () => {
      document.removeEventListener('mousedown', handleClick);
      document.removeEventListener('keydown', handleKey);
    };
  }, [onClose]);

  const node = position.node;
  const dir = targetDir(node);
  const header = node
    ? relativePath(node.absolute_path, projectRoot)
    : relativePath(projectRoot, projectRoot);

  const menuX = Math.max(8, Math.min(position.x, window.innerWidth - 232));
  const menuY = Math.max(8, Math.min(position.y, window.innerHeight - 280));

  const menuStyle: React.CSSProperties = {
    position: 'fixed',
    top: menuY,
    left: menuX,
    zIndex: 9999,
    minWidth: 212,
    background: 'var(--bg-surface)',
    border: '1px solid var(--border)',
    borderRadius: 10,
    boxShadow: 'var(--elevation-modal)',
    padding: 5,
    color: 'var(--text-main)',
    fontFamily: 'var(--font-sans)',
    animation: 'menu-in 0.12s var(--ease-out)',
  };

  return (
    <div ref={ref} style={menuStyle} role="menu">
      <div style={{
        padding: '5px 12px', fontSize: 'var(--font-3xs)', color: 'var(--text-dim)',
        fontFamily: 'var(--font-mono)', borderBottom: '1px solid var(--border-subtle)',
        marginBottom: 4, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap',
      }}>
        {header}
      </div>

      <MenuItem icon={FileAddIcon} label="New File…" onClick={() => { onClose(); onNewFile(dir); }} />
      <MenuItem icon={FolderAddIcon} label="New Folder…" onClick={() => { onClose(); onNewFolder(dir); }} />

      {node && (
        <>
          <Divider />
          <MenuItem icon={PencilEdit01Icon} label="Rename…" onClick={() => { onClose(); onRename(node); }} />
          <MenuItem icon={FolderTransferIcon} label="Move to Folder…" onClick={() => { onClose(); onMove(node); }} />
          <MenuItem icon={Delete02Icon} label="Delete…" danger onClick={() => { onClose(); onDelete(node); }} />
        </>
      )}

      <Divider />
      <CopyItems path={node?.absolute_path ?? projectRoot} projectRoot={projectRoot} onClose={onClose} />
    </div>
  );
}

/* --- Delete confirmation --------------------------------------------------- */

interface DeleteConfirmDialogProps {  node: FileNode;
  onConfirm: () => void;
  onCancel: () => void;
}

export function DeleteConfirmDialog({ node, onConfirm, onCancel }: DeleteConfirmDialogProps) {
  const buttonBase: React.CSSProperties = {
    padding: '7px 16px',
    borderRadius: 7,
    fontSize: 'var(--font-xs)',
    fontFamily: 'var(--font-sans)',
    fontWeight: 500,
    cursor: 'pointer',
    border: 'none',
    transition: 'background 0.15s ease, color 0.15s ease, border-color 0.15s ease',
  };

  return (
    <motion.div
      initial={{ opacity: 0 }}
      animate={{ opacity: 1 }}
      exit={{ opacity: 0 }}
      transition={{ duration: 0.18, ease: EASE }}
      style={{
        position: 'fixed', inset: 0, zIndex: 600,
        background: 'color-mix(in srgb, var(--bg-deep) 62%, transparent)',
        display: 'flex', alignItems: 'center', justifyContent: 'center',
        padding: 24,
      }}
    >
      <motion.div
        initial={{ opacity: 0, scale: 0.96 }}
        animate={{ opacity: 1, scale: 1 }}
        exit={{ opacity: 0, scale: 0.96 }}
        transition={{ duration: 0.18, ease: EASE }}
        className="haru-dock"
        style={{
          width: '100%', maxWidth: 400,
          background: 'var(--bg-surface)',
          borderRadius: 'var(--dock-radius)',
          boxShadow: 'var(--dock-shadow)',
          padding: 'calc(var(--dock-gap) * 1.5)',
          color: 'var(--text-main)',
          fontFamily: 'var(--font-sans)',
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 10, marginBottom: 10 }}>
          <div style={{
            width: 30, height: 30, borderRadius: 8, flexShrink: 0,
            background: 'color-mix(in srgb, var(--error) 12%, transparent)',
            border: '1px solid color-mix(in srgb, var(--error) 35%, transparent)',
            display: 'flex', alignItems: 'center', justifyContent: 'center',
            color: 'var(--error)',
          }}>
            <PhosphorIcon icon={AlertCircleIcon} size={15} strokeWidth={1.5} color="currentColor" />
          </div>
          <div style={{ fontSize: 'var(--font-md)', fontWeight: 600 }}>
            Delete {node.is_dir ? 'folder' : 'file'}?
          </div>
        </div>

        <div
          style={{
            padding: '7px 10px', marginBottom: 14, borderRadius: 6,
            background: 'var(--bg-deep)', border: '1px solid var(--border-subtle)',
            fontSize: 'var(--font-2xs)', fontFamily: 'var(--font-mono)', color: 'var(--text-muted)',
            whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis',
          }}
          title={node.absolute_path}
        >
          {node.name}
        </div>

        <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', lineHeight: 1.5, marginBottom: 18 }}>
          {node.is_dir
            ? 'The folder and everything inside it will be moved to the system trash.'
            : 'It will be moved to the system trash.'}
        </div>

        <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
          <button
            type="button"
            onClick={onCancel}
            style={{ ...buttonBase, background: 'transparent', border: '1px solid var(--border)', color: 'var(--text-muted)' }}
            onMouseEnter={(e) => { e.currentTarget.style.background = 'var(--overlay-hover)'; e.currentTarget.style.color = 'var(--text-main)'; }}
            onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; e.currentTarget.style.color = 'var(--text-muted)'; }}
          >
            Cancel
          </button>
          <button
            type="button"
            onClick={onConfirm}
            style={{ ...buttonBase, background: 'transparent', border: '1px solid color-mix(in srgb, var(--error) 45%, transparent)', color: 'var(--error)' }}
            onMouseEnter={(e) => { e.currentTarget.style.background = 'color-mix(in srgb, var(--error) 12%, transparent)'; }}
            onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; }}
          >
            Move to trash
          </button>
        </div>
      </motion.div>
    </motion.div>
  );
}

/* --- Menu primitives ------------------------------------------------------- */

function Divider() {
  return <div style={{ height: 1, background: 'var(--border-subtle)', margin: '4px 8px' }} />;
}

function MenuItem({ icon, label, onClick, danger }: { icon: IconSvgElement; label: string; onClick: () => void; danger?: boolean }) {
  const fg = danger ? 'var(--error)' : 'var(--text-main)';
  return (
    <button
      onClick={onClick}
      role="menuitem"
      style={{
        display: 'flex', alignItems: 'center', gap: 10, width: '100%',
        padding: '8px 12px', borderRadius: 7, border: 'none',
        background: 'transparent', color: fg,
        fontSize: 'var(--font-sm)', cursor: 'pointer', textAlign: 'left',
        transition: 'background 0.08s',
      }}
      onMouseEnter={(e) => { e.currentTarget.style.background = danger ? 'color-mix(in srgb, var(--error) 10%, transparent)' : 'var(--overlay-hover)'; }}
      onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; }}
    >
      <span style={{ color: danger ? 'var(--error)' : 'var(--text-muted)', flexShrink: 0, display: 'flex' }}>
        <PhosphorIcon icon={icon} size={15} strokeWidth={1.6} color="currentColor" />
      </span>
      <span style={{ flex: 1 }}>{label}</span>
    </button>
  );
}

function CopyItems({ path, projectRoot, onClose }: { path: string; projectRoot: string; onClose: () => void }) {
  const copy = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      return;
    }
    onClose();
  };
  return (
    <>
      <MenuItem icon={Copy01Icon} label="Copy Path" onClick={() => void copy(path)} />
      <MenuItem icon={Copy01Icon} label="Copy Relative Path" onClick={() => void copy(relativePath(path, projectRoot))} />
    </>
  );
}
