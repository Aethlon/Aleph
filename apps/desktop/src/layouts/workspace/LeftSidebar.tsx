import { memo } from 'react';
import type { Icon as IconSvgElement } from '@phosphor-icons/react';
import {
  FolderIcon as Folder01Icon,
  GitBranchIcon,
  GearIcon as Settings02Icon,
} from '@phosphor-icons/react';
import { useStore } from '../../store';
import type { KeyboardShortcuts } from '../../store/types';
import {
  ActivityBar,
  ActivityBarGroup,
  type ActivityBarItem,
} from '../../packages/workbench';

/**
 * The full set of side views the shell can open. The rail itself is deliberately
 * minimal (Files + Git, plus Settings at the bottom); the other members stay in
 * the union so restored tabs, deep links, commands and shortcuts still resolve
 * even though they have no rail entry.
 */
export type SidebarItem =
  | 'files'
  | 'git'
  | 'artifacts'
  | 'memory'
  | 'agents'
  | 'history'
  | 'debug'
  | 'insight'
  | 'database'
  | 'docker'
  // Opens the standalone VANTA inspector window rather than a dock panel, so it
  // is handled before the dock switch in AppShell. Kept in the union so
  // restored tabs and commands still resolve.
  | 'vanta';

interface LeftSidebarProps {
  /** The open side view, or null while the card is collapsed. */
  active: SidebarItem | null;
  onSelect: (item: SidebarItem) => void;
  /** Opens Settings. Rendered as the last rail item so the chrome stays in one place. */
  onOpenSettings?: () => void;
}

/** The entire primary rail: just the file tree and the git view. */
const PRIMARY_ITEMS: { id: SidebarItem; icon: IconSvgElement; label: string }[] = [
  { id: 'files', icon: Folder01Icon, label: 'Explore files' },
  { id: 'git', icon: GitBranchIcon, label: 'Git changes' },
];

/** Which chord opens each rail entry, for the tooltip's `.haru-kbd` hint. */
const SHORTCUT_FOR: Partial<Record<SidebarItem, keyof KeyboardShortcuts>> = {
  files: 'toggleFileTree',
  git: 'toggleGit',
};

/**
 * `ctrl+shift+b` -> `Ctrl Shift B`.
 *
 * Read from the store rather than hardcoded so a rebinding shows the chord the
 * user actually has: a tooltip that advertises a shortcut that no longer works
 * is worse than one with no hint at all.
 */
function formatChord(chord: string | undefined): string | null {
  if (!chord) return null;
  const words = chord
    .split('+')
    .filter(Boolean)
    .map((part) => {
      const key = part.toLowerCase();
      if (key === 'ctrl' || key === 'cmd' || key === 'command' || key === 'meta') return 'Ctrl';
      if (key === 'shift') return 'Shift';
      if (key === 'alt' || key === 'option') return 'Alt';
      return part.length === 1 ? part.toUpperCase() : part.charAt(0).toUpperCase() + part.slice(1);
    });
  return words.length > 0 ? words.join(' ') : null;
}

function LeftSidebar({ active, onSelect, onOpenSettings }: LeftSidebarProps) {
  const shortcuts = useStore((s) => s.shortcuts);
  // Unsaved buffers, not a file count: the file count changes on its own as the
  // indexer works, so a number on the rail that flickers for no reason teaches
  // the user to ignore it. This one only moves when they have something to save.
  const dirtyCount = useStore((s) => s.dirtyFiles?.length ?? 0);

  const hint = (key: keyof KeyboardShortcuts | undefined): string | null =>
    formatChord(key ? shortcuts?.[key] : undefined);

  const views: ActivityBarItem[] = PRIMARY_ITEMS.map((item) => ({
    id: item.id,
    icon: item.icon,
    label: item.label,
    pressed: active === item.id,
    onSelect: () => onSelect(item.id),
    hint: hint(SHORTCUT_FOR[item.id]),
    badge:
      item.id === 'files' && dirtyCount > 0
        ? { count: dirtyCount, hint: dirtyCount === 1 ? 'unsaved file' : 'unsaved files' }
        : null,
  }));

  const bottomEntries: ActivityBarItem[] = onOpenSettings
    ? [
        {
          id: 'settings',
          icon: Settings02Icon,
          label: 'Settings',
          pressed: false,
          onSelect: onOpenSettings,
        },
      ]
    : [];

  return (
    <ActivityBar ariaLabel="Activity rail">
      <ActivityBarGroup label="Views" items={views} />

      {/* Settings stays last (and alone): one stable destination for chrome controls. */}
      {bottomEntries.length > 0 ? (
        <div className="haru-sidebar-footer">
          <ActivityBarGroup label="Workspace" items={bottomEntries} />
        </div>
      ) : null}
    </ActivityBar>
  );
}

export default memo(LeftSidebar);
