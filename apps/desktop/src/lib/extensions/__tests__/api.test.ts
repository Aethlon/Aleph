/**
 * The manifest shape the backend validates, and the API layer that reads it.
 *
 * The contract these pin is the one a typo breaks silently: a field renamed in
 * `backend/src/extensions.rs` but not here would arrive as `undefined`, and a
 * settings list that renders `undefined` still *looks* like it worked.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';

import {
  listExtensions,
  getExtension,
  setExtensionEnabled,
  uninstallExtension,
  mergedExtensions,
  extensionErrorText,
  EXTENSION_CAPABILITIES,
  type ExtensionListing,
  type ExtensionManifest,
  type ExtensionRecord,
  type MergedExtensions,
} from '../api';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

/**
 * The manifest from `docs/EXTENSIONS.md`, as the backend would hand it over.
 *
 * Typed as `ExtensionManifest` rather than left to inference: the whole point of
 * the capability union is that a manifest carrying a capability the backend would
 * reject must not typecheck as a fixture.
 */
function manifest(): ExtensionManifest {
  return {
    id: 'acme.rust-lang',
    name: 'Rust language support',
    version: '1.0.0',
    publisher: 'acme',
    engines: { haru: '^0.1.0' },
    activation_events: ['onLanguage:rust'],
    capabilities: ['lsp', 'commands', 'snippets'],
    contributes: {
      languages: [{ id: 'rust', extensions: ['.rs'], aliases: [] }],
      lsp_servers: [
        {
          name: 'rust-analyzer',
          language_id: 'rust',
          command: 'rust-analyzer',
          args: [],
          file_extensions: ['.rs'],
        },
      ],
      commands: [{ id: 'acme.rust.newCargo', title: 'Rust: New Cargo Project' }],
      snippets: [{ language: 'rust', path: 'snippets/rust.json' }],
      keybindings: [{ key: 'ctrl+alt+r', command: 'acme.rust.newCargo' }],
    },
  };
}

function record(over: Partial<ExtensionRecord> = {}): ExtensionRecord {
  return {
    folder: 'my-lang',
    path: 'C:/Users/u/.haru/extensions/my-lang',
    valid: true,
    error: null,
    manifest: manifest(),
    enabled: true,
    ...over,
  };
}

function emptyMerged(): MergedExtensions {
  return { languages: [], lsp_servers: [], commands: [], snippets: [], keybindings: [] };
}

beforeEach(() => {
  invokeMock.mockReset();
});

describe('extension api', () => {
  it('reads a listing with its counts and the directory it came from', async () => {
    const payload: ExtensionListing = {
      root: 'C:/Users/u/.haru/extensions',
      extensions: [record(), record({ folder: 'broken', valid: false, error: 'unknown capability' })],
      installed: 1,
      broken: 1,
      state_error: null,
    };
    invokeMock.mockResolvedValue(payload);

    await expect(listExtensions()).resolves.toEqual(payload);
    expect(invokeMock).toHaveBeenCalledWith('extensions_list');
  });

  /// "3 installed, 1 broken" has to be answerable, which means the broken one
  /// arrives as a row rather than as an absence.
  it('a broken extension is a record with a reason, not a missing row', async () => {
    const broken = record({
      folder: 'typo',
      valid: false,
      error: "unknown capability 'exec' — expected one of: lsp, commands, snippets",
      manifest: null,
    });
    invokeMock.mockResolvedValue({ extensions: [broken], installed: 0, broken: 1 });

    const listing = await listExtensions();
    expect(listing.extensions).toHaveLength(1);
    expect(listing.extensions[0].error).toContain('unknown capability');
    expect(listing.broken).toBe(1);
  });

  it('passes the id to get, enable and uninstall', async () => {
    invokeMock.mockResolvedValue(record());
    await getExtension('my-lang');
    expect(invokeMock).toHaveBeenLastCalledWith('extensions_get', { id: 'my-lang' });

    await setExtensionEnabled('my-lang', false);
    expect(invokeMock).toHaveBeenLastCalledWith('extensions_set_enabled', { id: 'my-lang', enabled: false });

    invokeMock.mockResolvedValue({ ok: true, id: 'my-lang' });
    await uninstallExtension('my-lang');
    expect(invokeMock).toHaveBeenLastCalledWith('extensions_uninstall', { id: 'my-lang' });
  });

  it('reads the merged contributions', async () => {
    const merged: MergedExtensions = {
      ...emptyMerged(),
      commands: [{ extension_id: 'acme.rust-lang', value: { id: 'acme.rust.newCargo', title: 'Rust: New Cargo Project' } }],
    };
    invokeMock.mockResolvedValue(merged);
    await expect(mergedExtensions()).resolves.toEqual(merged);
    expect(invokeMock).toHaveBeenCalledWith('extensions_contributions');
  });

  it('turns an unknown rejection into text a person can read', () => {
    expect(extensionErrorText(new Error('boom'))).toBe('boom');
    expect(extensionErrorText('raw string')).toBe('raw string');
    expect(extensionErrorText(42)).toBe('42');
  });

  /// The union and the backend's enum have to agree; the list is what the
  /// manifest rejection message enumerates, so a stale entry here would send an
  /// author looking for a capability that is never accepted.
  it('every capability the backend accepts is listed, exactly once', () => {
    expect(EXTENSION_CAPABILITIES).toHaveLength(10);
    expect(new Set(EXTENSION_CAPABILITIES).size).toBe(EXTENSION_CAPABILITIES.length);
    expect(EXTENSION_CAPABILITIES).toContain('lsp');
    expect(EXTENSION_CAPABILITIES).toContain('mcp');
  });
});