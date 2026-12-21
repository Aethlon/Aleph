// --- Composer core - reusable @mentions / slash-actions / model picker ------

export type {
  ComposerAction,
  ComposerActionRunContext,
  ComposerActionSource,
  ComposerContext,
  ComposerModelOption,
  ComposerMention,
} from './types';

export {
  detectComposerTriggers,
  useMentions,
} from './useMentions';
export type {
  ComposerTriggers,
  ContextPill,
  MentionFileResult,
  MentionsController,
  UseMentionsOptions,
} from './useMentions';

export {
  BUILTIN_COMPOSER_ACTIONS,
  registerComposerAction,
  slashItemMatches,
  unregisterComposerAction,
  useSlashActions,
} from './useSlashActions';
export type {
  SlashActionsController,
  UseSlashActionsOptions,
} from './useSlashActions';

export { default as ModelPicker, ActiveDot, smooth, snap } from './ModelPicker';
export { default as ThinkingPicker } from './ThinkingPicker';
export type { ModelPickerProps } from './ModelPicker';
export { ensureScheduleSlashAction } from './scheduleSlash';
