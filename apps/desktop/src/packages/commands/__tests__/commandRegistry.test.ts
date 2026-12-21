import { describe, expect, it, vi } from 'vitest';
import {
  CommandRegistry,
  commandRegistry,
  getAllCommands,
  getCommand,
  getCommandRuntime,
  registerCommand,
  setCommandRuntime,
} from '../commandRegistry';
import { normalizeChord } from '../shortcuts';
import * as legacyRegistry from '../../../lib/commands/registry';
import { ensureCommandsSeeded } from '../../../lib/commands/haruCommands';

describe('command registry', () => {
  it('keeps command ids unique and every command runnable', () => {
    ensureCommandsSeeded();
    const ids = getAllCommands().map((command) => command.id);
    expect(new Set(ids).size, 'duplicate command id').toBe(ids.length);
    for (const command of getAllCommands()) {
      expect(command.title.length, `${command.id} has no title`).toBeGreaterThan(0);
      expect(command.run, `${command.id} has no run`).toBeTypeOf('function');
      expect(command.category, `${command.id} has no category`).toBeTruthy();
    }
  });

  it('binds each shortcut to at most one command', () => {
    ensureCommandsSeeded();
    expect(commandRegistry.shortcutConflicts()).toEqual([]);
    for (const command of getAllCommands()) {
      if (!command.shortcut) continue;
      expect(normalizeChord(command.shortcut)).toBe(command.shortcut);
    }
  });

  it('groups commands by category without losing any', () => {
    ensureCommandsSeeded();
    const grouped = [...commandRegistry.byCategory().values()].flat();
    expect(grouped).toHaveLength(getAllCommands().length);
  });

  it('replaces a command registered under the same id', () => {
    const registry = new CommandRegistry();
    const first = vi.fn();
    const second = vi.fn();
    registry.register({ id: 'test.dupe', title: 'First', run: first });
    registry.register({ id: 'test.dupe', title: 'Second', run: second });
    expect(registry.list()).toHaveLength(1);
    expect(registry.get('test.dupe')?.title).toBe('Second');
  });
});

describe('legacy command API adapter', () => {
  it('re-exports the package functions', () => {
    expect(legacyRegistry.getCommand).toBe(getCommand);
    expect(legacyRegistry.getAllCommands).toBe(getAllCommands);
    expect(legacyRegistry.setCommandRuntime).toBe(setCommandRuntime);
  });

  it('shares one registry and one runtime object', () => {
    registerCommand({ id: 'test.adapter', title: 'Adapter', run: () => {} });
    expect(getCommand('test.adapter')?.title).toBe('Adapter');
    expect(legacyRegistry.getCommand('test.adapter')).toBe(getCommand('test.adapter'));

    const toggleSidePanel = vi.fn();
    setCommandRuntime({ toggleSidePanel });
    expect(getCommandRuntime().toggleSidePanel).toBe(toggleSidePanel);
  });
});
