/**
 * Context Menu — right-click menu for the terminal.
 */

import { useEffect, useRef } from 'react';
import { PhosphorIcon } from './PhosphorIcon';
import {
  FolderOpenIcon,
  CopyIcon as Copy01Icon,
  FileCodeIcon,
  ClipboardIcon,
  XIcon as Cancel01Icon,
  EraserIcon as Eraser01Icon,
  TerminalIcon,
  ColumnsIcon as LayoutTwoColumnIcon,
  RowsIcon as LayoutTwoRowIcon,
  SlidersHorizontalIcon,
} from '@phosphor-icons/react';
import { useStore } from '../store';

export interface ContextMenuPosition {
  x: number;
  y: number;
  text: string;
}

interface ContextMenuProps {
  position: ContextMenuPosition;
  onClose: () => void;
  /**
   * Split the FOCUSED pane to the right. The caller passes the pane that was
   * right-clicked, so the label describes what actually happens rather than
   * "append a column at the far right".
   */
  splitRight?: () => void;
  /** Split the focused pane below it. */
  splitDown?: () => void;
  /** Give every pane an equal share of the dock. */
  rebalanceSplits?: () => void;
  onCloseSplit?: () => void;
  onCloseTerminal?: () => void;
  onClearTerminal?: () => void;
  onNewTerminal?: () => void;
  hasSplit?: boolean;
  /** True when the pane cap is reached, so the split items say so and stop. */
  splitLimitReached?: boolean;
}

export default function ContextMenu({
  position, onClose,
  splitRight, splitDown, rebalanceSplits, onCloseSplit,
  onCloseTerminal, onClearTerminal, onNewTerminal,
  hasSplit, splitLimitReached,
}: ContextMenuProps) {
  const ref = useRef<HTMLDivElement>(null);
  const setCurrentDir = useStore((s) => s.setCurrentDir);
  const openFile = useStore((s) => s.openFile);
  const addNotification = useStore((s) => s.addNotification);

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

  const hasPath = position.text.length > 0 && /[/\\]/.test(position.text);

  const handleCopy = () => {
    const sel = window.getSelection()?.toString() || position.text;
    if (sel) {
      navigator.clipboard.writeText(sel);
      addNotification('Copied', 'info');
    }
    onClose();
  };

  const handlePaste = async () => {
    const text = await navigator.clipboard.readText();
    if (text) {
      // Exactly ONE dispatch - TerminalPanel's 'haru:paste-text' listener is
      // the single write path into the PTY. (A second dispatch here used to
      // double every pasted string.)
      window.dispatchEvent(new CustomEvent('haru:paste-text', { detail: { text } }));
    }
    onClose();
  };

  const menuX = Math.min(position.x, window.innerWidth - 230);
  const menuY = Math.min(position.y, window.innerHeight - 360);

  const menuStyle: React.CSSProperties = {
    position: 'fixed',
    top: menuY,
    left: menuX,
    zIndex: 9999,
    minWidth: 210,
    background: 'var(--bg-panel)',
    border: '1px solid var(--border-strong)',
    borderRadius: 10,
    boxShadow: 'var(--elevation-modal), var(--dock-ring)',
    padding: 5,
    animation: 'menu-in 0.12s var(--ease-out)',
  };

  return (
    <div ref={ref} style={menuStyle} role="menu">
      {/* Path-specific actions */}
      {hasPath && (
        <>
          <div style={{
            padding: '5px 12px', fontSize: 'var(--font-3xs)', color: 'var(--text-faint)',
            fontFamily: 'var(--font-mono)', borderBottom: '1px solid var(--border)',
            marginBottom: 4, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap',
          }}>
            {position.text.length > 36 ? '…' + position.text.slice(-34) : position.text}
          </div>
          <MenuItem icon={<PhosphorIcon icon={FolderOpenIcon} size={14} strokeWidth={1.5} color="currentColor" />} label="Reveal in File Tree" onClick={() => {
            const path = position.text;
            const parts = path.replace(/\\/g, '/').split('/');
            if (!path.endsWith('/') && !path.endsWith('\\')) parts.pop();
            setCurrentDir(parts.join('/') || path);
            onClose();
          }} />
          <MenuItem icon={<PhosphorIcon icon={Copy01Icon} size={14} strokeWidth={1.5} color="currentColor" />} label="Copy Path" onClick={() => {
            navigator.clipboard.writeText(position.text);
            addNotification('Path copied', 'info');
            onClose();
          }} />
          <MenuItem icon={<PhosphorIcon icon={FileCodeIcon} size={14} strokeWidth={1.5} color="currentColor" />} label="Open in Editor" onClick={() => { openFile(position.text); onClose(); }} />
          <Divider />
        </>
      )}

      {/* Clipboard */}
      <MenuItem icon={<PhosphorIcon icon={Copy01Icon} size={14} strokeWidth={1.5} color="currentColor" />} label="Copy" shortcut="Ctrl+C" onClick={handleCopy} />
      <MenuItem icon={<PhosphorIcon icon={ClipboardIcon} size={14} strokeWidth={1.5} color="currentColor" />} label="Paste" shortcut="Ctrl+V" onClick={handlePaste} />
      <MenuItem icon={<PhosphorIcon icon={Eraser01Icon} size={14} strokeWidth={1.5} color="currentColor" />} label="Clear Terminal" shortcut="Ctrl+L" onClick={() => { onClearTerminal?.(); onClose(); }} />
      <Divider />

      {/* Terminal management */}
      <MenuItem icon={<PhosphorIcon icon={TerminalIcon} size={14} strokeWidth={1.5} color="currentColor" />} label="New Terminal" shortcut="Ctrl+Shift+T" onClick={() => { onNewTerminal?.(); onClose(); }} />
      {/* The pane glyphs, not a table's: this splits a terminal PANE. Both
          directions are offered because the split tree is a real tree - a
          `col` group stacks panes, a `row` group lays them side by side. */}
      <MenuItem
        icon={<PhosphorIcon icon={LayoutTwoColumnIcon} size={14} strokeWidth={1.5} color="currentColor" />}
        label={splitLimitReached ? 'Split right (pane limit reached)' : 'Split right'}
        disabled={splitLimitReached}
        onClick={() => { splitRight?.(); onClose(); }}
      />
      <MenuItem
        icon={<PhosphorIcon icon={LayoutTwoRowIcon} size={14} strokeWidth={1.5} color="currentColor" />}
        label={splitLimitReached ? 'Split down (pane limit reached)' : 'Split down'}
        disabled={splitLimitReached}
        onClick={() => { splitDown?.(); onClose(); }}
      />
      {hasSplit && (
        <MenuItem
          icon={<PhosphorIcon icon={SlidersHorizontalIcon} size={14} strokeWidth={1.5} color="currentColor" />}
          label="Even out the panes"
          onClick={() => { rebalanceSplits?.(); onClose(); }}
        />
      )}
      {hasSplit && (
        <MenuItem icon={<PhosphorIcon icon={Cancel01Icon} size={14} strokeWidth={1.5} color="currentColor" />} label="Close All Splits" onClick={() => { onCloseSplit?.(); onClose(); }} />
      )}

      <Divider />
      <MenuItem icon={<PhosphorIcon icon={Cancel01Icon} size={14} strokeWidth={1.75} color="currentColor" />} label="Close Terminal" shortcut="Ctrl+Shift+W" danger onClick={() => { onCloseTerminal?.(); onClose(); }} />
    </div>
  );
}

function Divider() {
  return <div style={{ height: 1, background: 'var(--border)', margin: '4px 8px' }} />;
}

function MenuItem({ icon, label, shortcut, onClick, danger, disabled }: { icon: React.ReactNode; label: string; shortcut?: string; onClick: () => void; danger?: boolean; disabled?: boolean }) {
  return (
    <button
      onClick={onClick}
      role="menuitem"
      aria-disabled={disabled || undefined}
      disabled={disabled}
      style={{
        display: 'flex', alignItems: 'center', gap: 10, width: '100%',
        padding: '8px 12px', borderRadius: 7, border: 'none',
        background: 'transparent', color: danger ? 'var(--error)' : 'var(--text-main)',
        fontSize: 'var(--font-sm)', cursor: disabled ? 'default' : 'pointer', textAlign: 'left',
        opacity: disabled ? 0.45 : 1,
        transition: 'background 0.08s',
      }}
      onMouseEnter={(e) => { if (!disabled) e.currentTarget.style.background = danger ? 'color-mix(in srgb, var(--error) 10%, transparent)' : 'var(--overlay-hover)'; }}
      onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; }}
    >
      <span style={{ color: danger ? 'var(--error)' : 'var(--text-dim)', flexShrink: 0, display: 'flex' }}>{icon}</span>
      <span style={{ flex: 1 }}>{label}</span>
      {shortcut && <span className="haru-kbd">{shortcut}</span>}
    </button>
  );
}


