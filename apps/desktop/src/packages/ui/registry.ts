/**
 * `@haru/ui` component registry.
 *
 * One row per inventory name. This is pure data: it never imports a
 * component, so the ADE can read it without pulling the primitive surface
 * into its boot chunk. `file` is relative to `packages/ui/`.
 *
 * Status contract:
 *  - `exists`  the canonical implementation lives at `file`.
 *  - `alias`   the name is served by another entry (`aliasOf`); no second copy.
 *  - `missing` no implementation. The name is listed in `MISSING.md` instead
 *              of being created as an empty stub.
 */
export type RegistryKind = 'primitive' | 'pattern';

export type RegistryStatus = 'exists' | 'alias' | 'missing';

export type UpstreamSource =
  | 'haru'
  | 'radix'
  | 'shadcn'
  | 'react'
  | 'react-resizable-panels'
  | 'native';

export interface RegistryEntry {
  name: string;
  kind: RegistryKind;
  /** Canonical file relative to packages/ui, or null when missing/alias-only. */
  file: string | null;
  upstream: UpstreamSource;
  status: RegistryStatus;
  /** For `alias`: the entry that actually implements the behaviour. */
  aliasOf?: string;
  note?: string;
}

export const UI_REGISTRY: readonly RegistryEntry[] = [
  // ── Primitives: moved from components/ui ────────────────────────────────
  { name: 'Button', kind: 'primitive', file: 'primitives/button.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Badge', kind: 'primitive', file: 'primitives/Badge.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Card', kind: 'primitive', file: 'primitives/Card.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Input', kind: 'primitive', file: 'primitives/Input.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Progress', kind: 'primitive', file: 'primitives/progress.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Tooltip', kind: 'primitive', file: 'primitives/tooltip.tsx', upstream: 'haru', status: 'exists' },
  { name: 'HoverCard', kind: 'primitive', file: 'primitives/hover-card.tsx', upstream: 'haru', status: 'exists' },
  { name: 'DropdownMenu', kind: 'primitive', file: 'primitives/DropdownMenu.tsx', upstream: 'haru', status: 'exists' },
  { name: 'ContextMenu', kind: 'primitive', file: 'primitives/ContextMenu.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Separator', kind: 'primitive', file: 'primitives/separator.tsx', upstream: 'radix', status: 'exists' },
  { name: 'Popover', kind: 'primitive', file: 'primitives/popover.tsx', upstream: 'radix', status: 'exists' },
  { name: 'ScrollArea', kind: 'primitive', file: 'primitives/scroll-area.tsx', upstream: 'radix', status: 'exists' },
  { name: 'Resizable', kind: 'primitive', file: 'primitives/resizable.tsx', upstream: 'react-resizable-panels', status: 'exists' },
  { name: 'Select', kind: 'primitive', file: 'primitives/Select.tsx', upstream: 'radix', status: 'exists' },
  { name: 'Item', kind: 'primitive', file: 'primitives/item.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Marker', kind: 'primitive', file: 'primitives/marker.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Collapsible', kind: 'primitive', file: 'primitives/collapsible.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Checkpoint', kind: 'primitive', file: 'primitives/checkpoint.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Trace', kind: 'primitive', file: 'primitives/trace.tsx', upstream: 'haru', status: 'exists' },
  { name: 'ButtonGroup', kind: 'primitive', file: 'primitives/button-group.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Spinner', kind: 'primitive', file: 'primitives/Spinner.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Tabs', kind: 'primitive', file: 'primitives/Tabs.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Modal', kind: 'primitive', file: 'primitives/Modal.tsx', upstream: 'haru', status: 'exists' },
  { name: 'ProgressTracker', kind: 'primitive', file: 'primitives/ProgressTracker.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Table', kind: 'primitive', file: 'primitives/table.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Sonner', kind: 'primitive', file: 'primitives/sonner.tsx', upstream: 'shadcn', status: 'exists' },
  { name: 'Toast', kind: 'primitive', file: null, upstream: 'shadcn', status: 'alias', aliasOf: 'Sonner' },
  { name: 'Toaster', kind: 'primitive', file: null, upstream: 'shadcn', status: 'alias', aliasOf: 'Sonner' },
  { name: 'ImageLightbox', kind: 'primitive', file: 'primitives/ImageLightbox.tsx', upstream: 'haru', status: 'exists' },

  // ── Primitives: implemented in this package ─────────────────────────────
  { name: 'IconButton', kind: 'primitive', file: 'primitives/IconButton.tsx', upstream: 'haru', status: 'exists' },
  { name: 'ToggleButton', kind: 'primitive', file: 'primitives/ToggleButton.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Textarea', kind: 'primitive', file: 'primitives/Textarea.tsx', upstream: 'native', status: 'exists' },
  { name: 'SearchInput', kind: 'primitive', file: 'primitives/SearchInput.tsx', upstream: 'native', status: 'exists' },
  { name: 'NumberInput', kind: 'primitive', file: 'primitives/NumberInput.tsx', upstream: 'native', status: 'exists' },
  { name: 'Checkbox', kind: 'primitive', file: 'primitives/Checkbox.tsx', upstream: 'native', status: 'exists' },
  { name: 'RadioGroup', kind: 'primitive', file: 'primitives/RadioGroup.tsx', upstream: 'native', status: 'exists' },
  { name: 'Switch', kind: 'primitive', file: 'primitives/Switch.tsx', upstream: 'native', status: 'exists' },
  { name: 'Combobox', kind: 'primitive', file: 'primitives/Combobox.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Slider', kind: 'primitive', file: 'primitives/Slider.tsx', upstream: 'native', status: 'exists' },
  { name: 'Avatar', kind: 'primitive', file: 'primitives/Avatar.tsx', upstream: 'haru', status: 'exists' },
  { name: 'AlertDialog', kind: 'primitive', file: 'primitives/AlertDialog.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Drawer', kind: 'primitive', file: 'primitives/Drawer.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Accordion', kind: 'primitive', file: 'primitives/Accordion.tsx', upstream: 'native', status: 'exists' },
  { name: 'Skeleton', kind: 'primitive', file: 'primitives/Skeleton.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Portal', kind: 'primitive', file: 'primitives/Portal.tsx', upstream: 'react', status: 'exists' },
  { name: 'VisuallyHidden', kind: 'primitive', file: 'primitives/VisuallyHidden.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Menubar', kind: 'primitive', file: 'primitives/Menubar.tsx', upstream: 'haru', status: 'exists' },
  { name: 'AspectRatio', kind: 'primitive', file: 'primitives/AspectRatio.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Calendar', kind: 'primitive', file: 'primitives/Calendar.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Carousel', kind: 'primitive', file: 'primitives/Carousel.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Chart', kind: 'primitive', file: 'primitives/Chart.tsx', upstream: 'haru', status: 'exists' },
  { name: 'DatePicker', kind: 'primitive', file: 'primitives/DatePicker.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Form', kind: 'primitive', file: 'primitives/Form.tsx', upstream: 'haru', status: 'exists' },
  { name: 'InputOTP', kind: 'primitive', file: 'primitives/InputOTP.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Label', kind: 'primitive', file: 'primitives/Label.tsx', upstream: 'haru', status: 'exists' },
  { name: 'NavigationMenu', kind: 'primitive', file: 'primitives/NavigationMenu.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Pagination', kind: 'primitive', file: 'primitives/Pagination.tsx', upstream: 'haru', status: 'exists' },
  { name: 'ToggleGroup', kind: 'primitive', file: 'primitives/ToggleGroup.tsx', upstream: 'haru', status: 'exists' },

  // ── Primitive aliases (shadcn/Radix vocabulary -> canonical name) ───────
  { name: 'Dialog', kind: 'primitive', file: null, upstream: 'haru', status: 'alias', aliasOf: 'Modal' },
  { name: 'Sheet', kind: 'primitive', file: null, upstream: 'haru', status: 'alias', aliasOf: 'Drawer' },
  { name: 'Toggle', kind: 'primitive', file: null, upstream: 'haru', status: 'alias', aliasOf: 'ToggleButton' },
  { name: 'Command', kind: 'primitive', file: null, upstream: 'haru', status: 'alias', aliasOf: 'CommandMenu' },
  { name: 'Range', kind: 'primitive', file: null, upstream: 'native', status: 'alias', aliasOf: 'Slider' },

  // ── Patterns ────────────────────────────────────────────────────────────
  { name: 'PageHeader', kind: 'pattern', file: 'patterns/PageHeader.tsx', upstream: 'haru', status: 'exists' },
  { name: 'SectionHeader', kind: 'pattern', file: 'patterns/SectionHeader.tsx', upstream: 'haru', status: 'exists' },
  { name: 'PanelHeader', kind: 'pattern', file: 'patterns/PanelHeader.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Toolbar', kind: 'pattern', file: 'patterns/Toolbar.tsx', upstream: 'haru', status: 'exists' },
  { name: 'ActionBar', kind: 'pattern', file: 'patterns/ActionBar.tsx', upstream: 'haru', status: 'exists' },
  { name: 'SettingRow', kind: 'pattern', file: 'patterns/SettingRow.tsx', upstream: 'haru', status: 'exists' },
  { name: 'SettingGroup', kind: 'pattern', file: 'patterns/SettingGroup.tsx', upstream: 'haru', status: 'exists' },
  { name: 'EmptyState', kind: 'pattern', file: 'patterns/EmptyState.tsx', upstream: 'haru', status: 'exists' },
  { name: 'ErrorState', kind: 'pattern', file: 'patterns/ErrorState.tsx', upstream: 'haru', status: 'exists' },
  { name: 'LoadingState', kind: 'pattern', file: 'patterns/LoadingState.tsx', upstream: 'haru', status: 'exists' },
  { name: 'StateBlock', kind: 'pattern', file: 'patterns/StateBlock.tsx', upstream: 'haru', status: 'exists' },
  { name: 'StatusChip', kind: 'pattern', file: 'patterns/StatusChip.tsx', upstream: 'haru', status: 'exists' },
  { name: 'StatusDot', kind: 'pattern', file: 'patterns/StatusDot.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Breadcrumbs', kind: 'pattern', file: 'patterns/Breadcrumbs.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Breadcrumb', kind: 'pattern', file: null, upstream: 'haru', status: 'alias', aliasOf: 'Breadcrumbs' },
  { name: 'ConfirmDialog', kind: 'pattern', file: 'patterns/ConfirmDialog.tsx', upstream: 'haru', status: 'exists' },
  { name: 'SearchField', kind: 'pattern', file: 'patterns/SearchField.tsx', upstream: 'haru', status: 'exists' },
  { name: 'CommandMenu', kind: 'pattern', file: 'patterns/CommandMenu.tsx', upstream: 'haru', status: 'exists' },
  { name: 'FilterBar', kind: 'pattern', file: 'patterns/FilterBar.tsx', upstream: 'haru', status: 'exists' },
  { name: 'ListItem', kind: 'pattern', file: 'patterns/ListItem.tsx', upstream: 'haru', status: 'exists' },
  { name: 'DescriptionList', kind: 'pattern', file: 'patterns/DescriptionList.tsx', upstream: 'haru', status: 'exists' },
  { name: 'PropertyRow', kind: 'pattern', file: 'patterns/PropertyRow.tsx', upstream: 'haru', status: 'exists' },
  { name: 'PropertyGroup', kind: 'pattern', file: 'patterns/PropertyGroup.tsx', upstream: 'haru', status: 'exists' },
  { name: 'InlineEdit', kind: 'pattern', file: 'patterns/InlineEdit.tsx', upstream: 'haru', status: 'exists' },
  { name: 'CopyButton', kind: 'pattern', file: 'patterns/CopyButton.tsx', upstream: 'haru', status: 'exists' },
  { name: 'FileBadge', kind: 'pattern', file: 'patterns/FileBadge.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Dropzone', kind: 'pattern', file: 'patterns/Dropzone.tsx', upstream: 'haru', status: 'exists' },
  { name: 'NotificationBanner', kind: 'pattern', file: 'patterns/NotificationBanner.tsx', upstream: 'haru', status: 'exists' },
  { name: 'ErrorBoundary', kind: 'pattern', file: 'patterns/ErrorBoundary.tsx', upstream: 'react', status: 'exists' },
  { name: 'VirtualList', kind: 'pattern', file: 'patterns/VirtualList.tsx', upstream: 'haru', status: 'exists' },
  { name: 'DataTable', kind: 'pattern', file: 'patterns/DataTable.tsx', upstream: 'haru', status: 'exists' },
  { name: 'ContextChip', kind: 'pattern', file: 'patterns/ContextChip.tsx', upstream: 'haru', status: 'exists' },
  { name: 'Kbd', kind: 'pattern', file: 'patterns/Kbd.tsx', upstream: 'haru', status: 'exists' },
  { name: 'ThemeSwatches', kind: 'pattern', file: 'patterns/ThemeSwatches.tsx', upstream: 'haru', status: 'exists' },
];

const BY_NAME = new Map(UI_REGISTRY.map((entry) => [entry.name, entry]));

export function getRegistryEntry(name: string): RegistryEntry | undefined {
  return BY_NAME.get(name);
}

export function registryByStatus(status: RegistryStatus): RegistryEntry[] {
  return UI_REGISTRY.filter((entry) => entry.status === status);
}

export function registryByKind(kind: RegistryKind): RegistryEntry[] {
  return UI_REGISTRY.filter((entry) => entry.kind === kind);
}

export const REGISTRY_COUNTS = {
  total: UI_REGISTRY.length,
  exists: registryByStatus('exists').length,
  alias: registryByStatus('alias').length,
  missing: registryByStatus('missing').length,
  primitives: registryByKind('primitive').length,
  patterns: registryByKind('pattern').length,
} as const;
