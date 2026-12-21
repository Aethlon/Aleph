// The one command registry.
//
// Commands are plain data: `run` owns behaviour and may lazily import stores or
// heavy editor code, so this module never pulls a surface into the palette's
// initial bundle. Every command source (HARU's seeds, editor/LSP commands and
// extension commands) registers here, and the palette reads only from here.

import type { ComponentType } from 'react';

export interface CommandIconProps {
  size?: number;
  color?: string;
  strokeWidth?: number;
}

/** Activity-rail panel ids (mirrors layouts/workspace/LeftSidebar SidebarItem). */
export type SidebarPanelId = 'files' | 'git' | 'artifacts' | 'memory' | 'agents' | 'history';

/**
 * The job a command helps with. Derived from the command's subtitle when a
 * registration does not name one, so every command has exactly one category.
 */
export type CommandCategory =
  | 'app'
  | 'appearance'
  | 'agents'
  | 'ai'
  | 'chat'
  | 'database'
  | 'debug'
  | 'devops'
  | 'editor'
  | 'extension'
  | 'general'
  | 'monitoring'
  | 'navigation'
  | 'panels'
  | 'productivity'
  | 'search'
  | 'settings'
  | 'source-control'
  | 'tasks'
  | 'terminal'
  | 'testing'
  | 'view'
  | 'window'
  | 'workspace';

export interface HaruCommand {
  id: string;
  title: string;
  subtitle?: string;
  /** Exactly one job area; filled from the subtitle when omitted. */
  category?: CommandCategory;
  /** Resolved chord shown in the palette/help, e.g. `ctrl+shift+p`. */
  shortcut?: string;
  /** Persisted shortcut key (KeyboardShortcuts) this chord came from. */
  shortcutKey?: string;
  /** Defaults to true; a disabled command stays listed but cannot run. */
  enabled?: () => boolean;
  keywords?: string[];
  icon?: ComponentType<CommandIconProps>;
  mode?: 'global';
  /** Kept registered (and runnable by id) but omitted from palette results. */
  hidden?: boolean;
  run: () => void | Promise<void>;
}

/**
 * Capabilities only the AppShell can provide (it owns local panel state and
 * the theme picker). Wired once via setCommandRuntime() at the palette mount.
 */
export interface CommandRuntimeApi {
  toggleSidePanel?: (item: SidebarPanelId) => void;
  openThemePicker?: () => void;
}

const SUBTITLE_CATEGORIES: readonly [string, CommandCategory][] = [
  ['editor ai', 'ai'],
  ['source control', 'source-control'],
  ['view · agents', 'agents'],
  ['view · editor', 'view'],
  ['search · workspace', 'search'],
  ['run · debug', 'debug'],
  ['editor · lsp', 'editor'],
  ['editor · gitlens', 'editor'],
  ['editor · git', 'editor'],
  ['editor · terminal', 'editor'],
  ['editor · chat', 'editor'],
  ['editor', 'editor'],
  ['panel', 'panels'],
  ['sidebar', 'navigation'],
  ['navigation', 'navigation'],
  ['chat', 'chat'],
  ['terminal', 'terminal'],
  ['workspace', 'workspace'],
  ['tasks', 'tasks'],
  ['preferences', 'settings'],
  ['appearance', 'appearance'],
  ['window', 'window'],
  ['testing', 'testing'],
  ['devops', 'devops'],
  ['database', 'database'],
  ['monitoring', 'monitoring'],
  ['productivity', 'productivity'],
  ['app', 'app'],
];

export function categoryFromSubtitle(subtitle: string | undefined): CommandCategory {
  if (!subtitle) return 'general';
  const lower = subtitle.toLowerCase();
  for (const [prefix, category] of SUBTITLE_CATEGORIES) {
    if (lower.startsWith(prefix)) return category;
  }
  return 'general';
}

function normalizeCommand(command: HaruCommand): HaruCommand {
  return {
    ...command,
    category: command.category ?? categoryFromSubtitle(command.subtitle),
  };
}

/** A shortcut shared by more than one command. */
export interface ShortcutConflict {
  shortcut: string;
  commandIds: string[];
}

/**
 * Typed, observable command registry.
 *
 * It is deliberately a plain Map wrapper: registration order is palette order,
 * re-registering an id replaces it (extensions reload into the same id), and
 * nothing here imports a store or a surface.
 */
export class CommandRegistry {
  private readonly commands = new Map<string, HaruCommand>();
  private readonly listeners = new Set<() => void>();

  register(command: HaruCommand): this {
    this.commands.set(command.id, normalizeCommand(command));
    this.emit();
    return this;
  }

  registerMany(commands: readonly HaruCommand[]): this {
    for (const command of commands) this.register(command);
    return this;
  }

  get(id: string): HaruCommand | undefined {
    return this.commands.get(id);
  }

  /** Every registered command, in registration order. */
  list(): HaruCommand[] {
    return [...this.commands.values()];
  }

  /** Commands the palette may show. */
  visible(): HaruCommand[] {
    return this.list().filter((command) => !command.hidden);
  }

  byCategory(): Map<CommandCategory, HaruCommand[]> {
    const out = new Map<CommandCategory, HaruCommand[]>();
    for (const command of this.list()) {
      const category = command.category ?? 'general';
      const bucket = out.get(category) ?? [];
      bucket.push(command);
      out.set(category, bucket);
    }
    return out;
  }

  /** command id -> effective chord (only commands that declare one). */
  shortcutMap(): Map<string, string> {
    const out = new Map<string, string>();
    for (const command of this.list()) {
      if (command.shortcut) out.set(command.id, command.shortcut);
    }
    return out;
  }

  /** Chords bound by more than one command. Empty means the keymap is sane. */
  shortcutConflicts(): ShortcutConflict[] {
    const byChord = new Map<string, string[]>();
    for (const [id, chord] of this.shortcutMap()) {
      const ids = byChord.get(chord) ?? [];
      ids.push(id);
      byChord.set(chord, ids);
    }
    return [...byChord.entries()]
      .filter(([, ids]) => ids.length > 1)
      .map(([shortcut, commandIds]) => ({ shortcut, commandIds }));
  }

  clear(): void {
    this.commands.clear();
    this.emit();
  }

  subscribe(listener: () => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  private emit(): void {
    for (const listener of this.listeners) listener();
  }
}

/** The process-wide registry every command source writes to. */
export const commandRegistry = new CommandRegistry();

let runtime: CommandRuntimeApi = {};

export function setCommandRuntime(api: CommandRuntimeApi): void {
  runtime = { ...runtime, ...api };
}

export function getCommandRuntime(): CommandRuntimeApi {
  return runtime;
}

export function registerCommand(command: HaruCommand): void {
  commandRegistry.register(command);
}

export function registerCommands(commands: readonly HaruCommand[]): void {
  commandRegistry.registerMany(commands);
}

export function getAllCommands(): HaruCommand[] {
  return commandRegistry.list();
}

export function getCommand(id: string): HaruCommand | undefined {
  return commandRegistry.get(id);
}

export function isCommandEnabled(command: HaruCommand): boolean {
  return command.enabled ? command.enabled() : true;
}
