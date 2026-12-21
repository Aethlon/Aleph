// Keyboard shortcut provider.
//
// It binds the chords declared by the command registry once, in the capture
// phase, and runs the matching command. The AppShell still owns the IDE's
// historical dispatcher; this provider is the shared contract new surfaces
// (and tests) use, and it never hard-codes a command list - the registry is the
// only source.

import {
  createContext,
  useContext,
  useEffect,
  useMemo,
  type ReactNode,
} from 'react';
import {
  commandRegistry,
  isCommandEnabled,
  type CommandRegistry,
  type HaruCommand,
} from './commandRegistry';
import { chordMatches, type ChordEvent } from './shortcuts';

/** Overrides keyed by command id or by persisted shortcut key. */
export type ShortcutOverrides = Readonly<Record<string, string>>;

export interface KeyboardShortcutContextValue {
  registry: CommandRegistry;
  /** Effective chord for a command, honouring overrides. */
  shortcutFor: (command: HaruCommand) => string | undefined;
  /** Effective chord for a command id. */
  shortcutForId: (commandId: string) => string | undefined;
}

const KeyboardShortcutContext = createContext<KeyboardShortcutContextValue | null>(null);

export function resolveCommandShortcut(
  command: HaruCommand,
  overrides?: ShortcutOverrides,
): string | undefined {
  const override =
    overrides?.[command.id] ??
    (command.shortcutKey ? overrides?.[command.shortcutKey] : undefined);
  return override ?? command.shortcut;
}

/** True for an input/textarea/select/contenteditable target. */
export function isEditableTarget(target: EventTarget | null): boolean {
  const element = target as HTMLElement | null;
  if (!element) return false;
  const tag = element.tagName?.toLowerCase();
  return (
    tag === 'input' ||
    tag === 'textarea' ||
    tag === 'select' ||
    element.isContentEditable === true
  );
}

export interface KeyboardShortcutProviderProps {
  children: ReactNode;
  registry?: CommandRegistry;
  /** Live user rebinding; keyed by command id or shortcut key. */
  overrides?: ShortcutOverrides;
  enabled?: boolean;
  target?: Window | Document | HTMLElement;
  /** Called after a command runs, e.g. to close a palette. */
  onRun?: (command: HaruCommand) => void;
}

export function KeyboardShortcutProvider({
  children,
  registry = commandRegistry,
  overrides,
  enabled = true,
  target,
  onRun,
}: KeyboardShortcutProviderProps) {
  const value = useMemo<KeyboardShortcutContextValue>(
    () => ({
      registry,
      shortcutFor: (command) => resolveCommandShortcut(command, overrides),
      shortcutForId: (commandId) => {
        const command = registry.get(commandId);
        return command ? resolveCommandShortcut(command, overrides) : undefined;
      },
    }),
    [registry, overrides],
  );

  useEffect(() => {
    if (!enabled) return;
    const node: Window | Document | HTMLElement = target ?? window;

    const handleKeyDown = (event: Event) => {
      const keyboard = event as KeyboardEvent;
      // Typing in a field stays typing unless a modifier is held.
      if (
        isEditableTarget(keyboard.target) &&
        !keyboard.ctrlKey &&
        !keyboard.metaKey &&
        !keyboard.altKey &&
        keyboard.key !== 'Escape'
      ) {
        return;
      }

      for (const command of registry.list()) {
        if (command.hidden || !isCommandEnabled(command)) continue;
        const chord = resolveCommandShortcut(command, overrides);
        if (!chord) continue;
        if (!chordMatches(keyboard as ChordEvent, chord)) continue;

        keyboard.preventDefault();
        keyboard.stopPropagation();
        void command.run();
        onRun?.(command);
        return;
      }
    };

    node.addEventListener('keydown', handleKeyDown, true);
    return () => node.removeEventListener('keydown', handleKeyDown, true);
  }, [enabled, target, registry, overrides, onRun]);

  return (
    <KeyboardShortcutContext.Provider value={value}>
      {children}
    </KeyboardShortcutContext.Provider>
  );
}

export function useKeyboardShortcuts(): KeyboardShortcutContextValue {
  const value = useContext(KeyboardShortcutContext);
  if (!value) {
    throw new Error('useKeyboardShortcuts must be used inside <KeyboardShortcutProvider>');
  }
  return value;
}

/** Effective chord for one command, or undefined outside a provider. */
export function useKeyboardShortcut(commandId: string): string | undefined {
  const value = useContext(KeyboardShortcutContext);
  return value?.shortcutForId(commandId);
}
