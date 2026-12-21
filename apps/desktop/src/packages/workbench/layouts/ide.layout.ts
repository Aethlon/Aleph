import { px, type LayoutPreset, type RegionSpec } from '../types';

/**
 * IDE shell geometry.
 *
 * These numbers used to live only in `layouts/toolPanel.ts` and inline in
 * `AppShell`. They are the preset now; `toolPanel.ts` re-exports the tool-panel
 * subset so there is still one source of truth.
 */
export const IDE_TOOL_PANEL = {
  railWidth: 60,
  defaultWidth: 312,
  minWidth: 228,
  maxWidth: 760,
} as const;

export const IDE_CHAT_PANEL = {
  defaultWidth: 400,
  minWidth: 380,
  maxWidth: 760,
} as const;

export const IDE_TERMINAL_PANEL = {
  defaultHeight: 200,
  minHeight: 136,
} as const;

export const IDE_EDITOR_MIN_HEIGHT = 120;

export const IDE_MAIN_REGION = 'haru-main-layout';
export const IDE_CENTER_REGION = 'haru-center-layout';

export const IDE_MAIN_REGION_SPEC: RegionSpec = {
  id: IDE_MAIN_REGION,
  orientation: 'horizontal',
  panels: [
    {
      id: 'tool-panel',
      label: 'Tool panel',
      defaultSize: px(IDE_TOOL_PANEL.defaultWidth),
      minSize: px(IDE_TOOL_PANEL.minWidth),
      maxSize: px(IDE_TOOL_PANEL.maxWidth),
      collapsible: true,
      collapsedSize: px(IDE_TOOL_PANEL.railWidth),
    },
    { id: 'center', label: 'Editor' },
    {
      id: 'chat-panel',
      label: 'Chat',
      defaultSize: px(IDE_CHAT_PANEL.defaultWidth),
      minSize: px(IDE_CHAT_PANEL.minWidth),
      maxSize: px(IDE_CHAT_PANEL.maxWidth),
      collapsible: true,
      collapsedSize: px(0),
    },
  ],
};

export const IDE_CENTER_REGION_SPEC: RegionSpec = {
  id: IDE_CENTER_REGION,
  orientation: 'vertical',
  panels: [
    {
      id: 'editor-stage',
      label: 'Editor stage',
      minSize: px(IDE_EDITOR_MIN_HEIGHT),
      collapsible: true,
      collapsedSize: px(0),
    },
    {
      id: 'terminal-panel',
      label: 'Terminal',
      defaultSize: px(IDE_TERMINAL_PANEL.defaultHeight),
      minSize: px(IDE_TERMINAL_PANEL.minHeight),
      collapsible: true,
      collapsedSize: px(0),
    },
  ],
};

export const IDE_LAYOUT: LayoutPreset = {
  id: 'haru-ide',
  surface: 'ide',
  version: 1,
  regions: [IDE_MAIN_REGION_SPEC, IDE_CENTER_REGION_SPEC],
};
