/**
 * `@haru/commands` - the shared command registry and keyboard shortcuts.
 *
 * Import it relatively (`../packages/commands`); there is no `@/` alias and no
 * separate npm package yet. The legacy `lib/commands/registry` path is a
 * re-export shim over this package.
 */

export * from './commandRegistry';
export * from './shortcuts';
export {
  KeyboardShortcutProvider,
  useKeyboardShortcuts,
  useKeyboardShortcut,
  resolveCommandShortcut,
  isEditableTarget,
  type KeyboardShortcutContextValue,
  type KeyboardShortcutProviderProps,
  type ShortcutOverrides,
} from './keyboard';
export {
  COMMANDS_PACKAGE_REGISTRY,
  commandsRegistryEntry,
  type PackageEntryStatus,
  type PackageRegistryEntry,
} from './registry';
