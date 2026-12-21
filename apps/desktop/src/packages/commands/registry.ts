// Package inventory: canonical name -> file -> status.
//
// This is deliberately data, not behaviour. It records where each command
// concern lives after the extraction so a reader (or a test) can tell a moved
// module from one that still lives in the app or is only a re-export shim.

export type PackageEntryStatus = 'moved' | 'stays' | 'shim' | 'missing';

export interface PackageRegistryEntry {
  name: string;
  file: string;
  status: PackageEntryStatus;
  note?: string;
}

export const COMMANDS_PACKAGE_REGISTRY: readonly PackageRegistryEntry[] = [
  {
    name: 'CommandRegistry',
    file: 'packages/commands/commandRegistry.ts',
    status: 'moved',
    note: 'Typed registry plus the legacy adapter exports.',
  },
  {
    name: 'KeyboardShortcutProvider',
    file: 'packages/commands/keyboard.tsx',
    status: 'moved',
    note: 'Registry-driven capture-phase provider and hooks.',
  },
  {
    name: 'chordMatches',
    file: 'packages/commands/shortcuts.ts',
    status: 'moved',
    note: 'One chord parser for the provider and the shell.',
  },
  {
    name: 'legacy command API',
    file: 'lib/commands/registry.ts',
    status: 'shim',
    note: 'Re-exports the package adapter; call sites are unchanged.',
  },
  {
    name: 'haruCommands',
    file: 'lib/commands/haruCommands.tsx',
    status: 'stays',
    note: 'Command implementations keep importing app stores; the registry is the data boundary.',
  },
  {
    name: 'editor/LSP commands',
    file: 'lib/editor/editorCommands.ts',
    status: 'stays',
    note: 'Registers into the same registry.',
  },
  {
    name: 'extension commands',
    file: 'lib/extensions/commands.ts',
    status: 'stays',
    note: 'Registers into the same registry.',
  },
  {
    name: 'AppShell shortcut dispatcher',
    file: 'layouts/AppShell.tsx',
    status: 'stays',
    note: 'Still owns the IDE keymap; migrating it to KeyboardShortcutProvider is tracked in MISSING.md.',
  },
] as const;

export function commandsRegistryEntry(name: string): PackageRegistryEntry | undefined {
  return COMMANDS_PACKAGE_REGISTRY.find((entry) => entry.name === name);
}
