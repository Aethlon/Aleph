import { percent, px, type LayoutPreset } from '../types';

/**
 * Agent-window (ADE) shell geometry.
 *
 * The ADE's rail is a CSS-owned fixed column, so the only resizable region is
 * the thread workspace: conversation on the left, activity dock on the right.
 * The dock width is still persisted by `agent-window/prefs.ts` (`reviewWidth`)
 * today; this preset is the typed description the persistence codec migrates
 * that value into, and the shape the next slice wires into `ConversationView`.
 */
export const ADE_WORKSPACE_REGION = 'haru-thread-workspace';
export const ADE_CHAT_PANEL = 'haru-thread-chat';
export const ADE_WORKSPACE_PANEL = 'haru-thread-workspace';

export const ADE_WORKSPACE_PANEL_SIZE = {
  defaultWidth: 720,
  minWidth: 320,
  maxWidth: 1400,
} as const;

export const ADE_LAYOUT: LayoutPreset = {
  id: 'haru-ade',
  surface: 'agent',
  version: 1,
  regions: [
    {
      id: ADE_WORKSPACE_REGION,
      orientation: 'horizontal',
      panels: [
        {
          id: ADE_CHAT_PANEL,
          label: 'Conversation',
          minSize: percent(28),
        },
        {
          id: ADE_WORKSPACE_PANEL,
          label: 'Activity dock',
          defaultSize: px(ADE_WORKSPACE_PANEL_SIZE.defaultWidth),
          minSize: px(ADE_WORKSPACE_PANEL_SIZE.minWidth),
          maxSize: px(ADE_WORKSPACE_PANEL_SIZE.maxWidth),
        },
      ],
    },
  ],
};
