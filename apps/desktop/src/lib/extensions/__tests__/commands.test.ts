/**
 * Extension commands reaching the palette's registry.
 *
 * The registry (`lib/commands/registry.ts`) is the palette's only source of
 * rows, so "reachable from the palette" reduces to "registered there". What is
 * pinned here is that it happens, that it is attributed to its extension, and
 * that a failed read leaves HARU's own commands working — a sync that throws
 * would take the palette down with it.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

import { getCommand, getAllCommands, registerCommand } from '../../commands/registry';
import { syncExtensionCommands, commandForContribution } from '../commands';
import type { MergedExtensions } from '../api';

function merged(commands: MergedExtensions['commands']): MergedExtensions {
  return { languages: [], lsp_servers: [], commands, snippets: [], keybindings: [] };
}

beforeEach(() => {
  invokeMock.mockReset();
  // The registry is module-level by design (that is how the palette reads it),
  // so each test clears the extension rows it registered rather than relying on
  // test order.
  for (const command of getAllCommands()) {
    if (command.id.startsWith('acme.')) registerCommand({ ...command, id: `${command.id}#stale` });
  }
});

describe('commandForContribution', () => {
  it('names the extension it came from, so the row is attributable', () => {
    const notify = vi.fn();
    const command = commandForContribution(
      { id: 'acme.rust.newCargo', title: 'Rust: New Cargo Project' },
      'acme.rust-lang',
      notify,
    );
    expect(command.id).toBe('acme.rust.newCargo');
    expect(command.title).toBe('Rust: New Cargo Project');
    expect(command.subtitle).toBe('Extension: acme.rust-lang');
    expect(command.keywords).toContain('acme.rust-lang');
  });

  /// A declarative extension has no code to run. The row therefore has to say
  /// so when invoked — a row that silently does nothing reads as a broken
  /// palette rather than as a feature whose runtime has not landed.
  it('says it cannot run yet instead of doing nothing', () => {
    const notify = vi.fn();
    const command = commandForContribution(
      { id: 'acme.rust.newCargo', title: 'Rust: New Cargo Project' },
      'acme.rust-lang',
      notify,
    );
    command.run();
    expect(notify).toHaveBeenCalledTimes(1);
    const message = notify.mock.calls[0][0] as string;
    expect(message).toContain('declarative');
    expect(message).toContain('acme.rust-lang');
  });
});

describe('syncExtensionCommands', () => {
  it('registers every contributed command into the palette registry', async () => {
    invokeMock.mockResolvedValue(
      merged([
        { extension_id: 'acme.rust-lang', value: { id: 'acme.rust.newCargo', title: 'Rust: New Cargo Project' } },
        { extension_id: 'acme.rust-lang', value: { id: 'acme.rust.crate', title: 'Rust: Add Crate' } },
      ]),
    );

    const result = await syncExtensionCommands(vi.fn());
    expect(result).toEqual({ registered: 2, error: null });
    // Reachable from the palette with no palette-side change, because the
    // palette reads this registry and nothing else.
    expect(getCommand('acme.rust.newCargo')?.title).toBe('Rust: New Cargo Project');
    expect(getCommand('acme.rust.crate')?.title).toBe('Rust: Add Crate');
  });

  it('registers nothing and reports the reason when the read fails', async () => {
    invokeMock.mockRejectedValue(new Error('extensions_contributions exploded'));
    const result = await syncExtensionCommands(vi.fn());
    expect(result.registered).toBe(0);
    expect(result.error).toBe('extensions_contributions exploded');
  });

  it('never rejects: a failed sync must leave the palette usable', async () => {
    invokeMock.mockRejectedValue('not even an Error');
    await expect(syncExtensionCommands(vi.fn())).resolves.toMatchObject({ registered: 0 });
  });

  it('is idempotent, so opening the palette twice does not duplicate rows', async () => {
    invokeMock.mockResolvedValue(
      merged([{ extension_id: 'acme.rust-lang', value: { id: 'acme.rust.newCargo', title: 'Rust: New Cargo Project' } }]),
    );
    await syncExtensionCommands(vi.fn());
    await syncExtensionCommands(vi.fn());
    expect(getAllCommands().filter((c) => c.id === 'acme.rust.newCargo')).toHaveLength(1);
  });
});