/**
 * The Extensions settings tab has to be honest about what is installed.
 *
 * Two failure modes are pinned, and they are the same failure from either
 * direction: a broken extension shown as if it were fine (the user cannot fix
 * what they cannot see), and a valid extension dropped because a sibling is
 * broken (the user cannot tell that it was ever installed). So the counts, the
 * per-row validation message and the capability chips are all asserted from the
 * backend's own payload rather than from anything the tab decides.
 */
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

import ExtensionsTab from '../tabs/ExtensionsTab';
import type { ExtensionListing, ExtensionManifest, ExtensionRecord } from '../../../lib/extensions/api';

/** Typed, so a fixture cannot carry a capability the backend would reject. */
function manifest(over: Partial<ExtensionManifest> = {}): ExtensionManifest {
  return {
    id: 'acme.rust-lang',
    name: 'Rust language support',
    version: '1.0.0',
    publisher: 'acme',
    description: 'Adds rust-analyzer and snippets.',
    activation_events: ['onLanguage:rust'],
    capabilities: ['lsp', 'snippets'],
    contributes: { languages: [], lsp_servers: [], commands: [], snippets: [], keybindings: [] },
    ...over,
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

const BROKEN_ERROR =
  "invalid manifest: contributes.lspServers[0]: missing field `command` — expected one of ...";

function listing(over: Partial<ExtensionListing> = {}): ExtensionListing {
  return {
    root: 'C:/Users/u/.haru/extensions',
    extensions: [],
    installed: 0,
    broken: 0,
    state_error: null,
    ...over,
  };
}

beforeEach(() => {
  invokeMock.mockReset();
});

afterEach(cleanup);

describe('ExtensionsTab', () => {
  it('reports installed and broken separately, and keeps the broken row', async () => {
    invokeMock.mockResolvedValue(
      listing({
        extensions: [
          record(),
          record({
            folder: 'typo',
            valid: false,
            error: BROKEN_ERROR,
            manifest: null,
          }),
        ],
        installed: 1,
        broken: 1,
      }),
    );

    render(<ExtensionsTab />);

    await waitFor(() => expect(screen.getByText('1 installed, 1 broken')).toBeInTheDocument());
    const rows = screen.getAllByTestId('extension-row');
    expect(rows).toHaveLength(2);
    expect(rows[1]).toHaveAttribute('data-valid', 'false');
    // The backend's own sentence, not a paraphrase: it names the field and, for
    // an unknown capability, every value that would have worked.
    expect(screen.getByTestId('extension-error')).toHaveTextContent('missing field `command`');
  });

  it('shows name, version, publisher, capabilities and enabled state per row', async () => {
    invokeMock.mockResolvedValue(listing({ extensions: [record()], installed: 1 }));

    render(<ExtensionsTab />);

    await waitFor(() => expect(screen.getByText('Rust language support')).toBeInTheDocument());
    expect(screen.getByText('v1.0.0')).toBeInTheDocument();
    expect(screen.getByText('by acme')).toBeInTheDocument();
    expect(screen.getAllByTestId('extension-capability').map((n) => n.textContent)).toEqual([
      'lsp',
      'snippets',
    ]);
    expect(screen.getByText('ENABLED')).toBeInTheDocument();
    expect(screen.getByRole('switch', { name: 'Disable Rust language support' })).toHaveAttribute('aria-checked', 'true');
  });

  it('shows a disabled extension as disabled, not as broken', async () => {
    invokeMock.mockResolvedValue(
      listing({ extensions: [record({ enabled: false })], installed: 1 }),
    );

    render(<ExtensionsTab />);

    await waitFor(() => expect(screen.getByText('DISABLED')).toBeInTheDocument());
    expect(screen.queryByText('BROKEN')).not.toBeInTheDocument();
    expect(screen.getByRole('switch', { name: 'Enable Rust language support' })).toHaveAttribute('aria-checked', 'false');
  });

  /// A corrupt state file means every extension is being treated as enabled and
  /// the user's disable decisions are not in effect. Swallowing that would turn
  /// a disk problem into a surprise about what is contributing.
  it('surfaces a state file it could not parse', async () => {
    invokeMock.mockResolvedValue(
      listing({ extensions: [], state_error: 'extensions.json is not valid JSON — treating every extension as enabled' }),
    );

    render(<ExtensionsTab />);

    await waitFor(() => expect(screen.getByTestId('extension-state-error')).toBeInTheDocument());
    expect(screen.getByTestId('extension-state-error')).toHaveTextContent('not valid JSON');
  });

  it('lists the built-in Database and Docker tools as manageable surfaces', async () => {
    invokeMock.mockResolvedValue(listing());
    render(<ExtensionsTab />);

    expect(screen.getByText('Built-in tools')).toBeInTheDocument();
    expect(screen.getByRole('switch', { name: 'Database & SQL enabled' })).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByRole('switch', { name: 'Docker enabled' })).toHaveAttribute('aria-checked', 'true');
    expect(screen.getByText('Database & SQL')).toBeInTheDocument();
    expect(screen.getByText('Docker')).toBeInTheDocument();
  });

  it('tells an empty install where to put one', async () => {
    invokeMock.mockResolvedValue(listing());
    render(<ExtensionsTab />);
    await waitFor(() => expect(screen.getByText('No extensions installed.')).toBeInTheDocument());
    expect(screen.getByText(/extension\.json/)).toBeInTheDocument();
  });

  it('persists an enable toggle through the backend', async () => {
    // Starts enabled, so the click is the disable path — the tab sends the value
    // it is about, never the opposite of what the row already says.
    invokeMock.mockImplementation((cmd: string) =>
      cmd === 'extensions_set_enabled'
        ? Promise.resolve(record({ enabled: false }))
        : Promise.resolve(listing({ extensions: [record()], installed: 1 })),
    );

    render(<ExtensionsTab />);
    await waitFor(() => expect(screen.getByRole('switch', { name: 'Disable Rust language support' })).toHaveAttribute('aria-checked', 'true'));

    fireEvent.click(screen.getByRole('switch', { name: 'Disable Rust language support' }));

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith('extensions_set_enabled', {
        id: 'my-lang',
        enabled: false,
      }),
    );
  });

  /// Uninstalling deletes a folder. The second step names what it deletes, so a
  /// mis-click cannot take a directory with it.
  it('requires confirmation before uninstalling', async () => {
    invokeMock.mockResolvedValue(listing({ extensions: [record()], installed: 1 }));
    render(<ExtensionsTab />);
    await waitFor(() => expect(screen.getByText('Rust language support')).toBeInTheDocument());

    fireEvent.click(screen.getByText('Uninstall'));
    const confirm = await screen.findByTestId('extension-uninstall-confirm');
    expect(confirm).toHaveTextContent('my-lang');
    expect(invokeMock).not.toHaveBeenCalledWith('extensions_uninstall', expect.anything());

    fireEvent.click(screen.getByText('Delete'));
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith('extensions_uninstall', { id: 'my-lang' }),
    );
  });

  it('a cancelled uninstall deletes nothing', async () => {
    invokeMock.mockResolvedValue(listing({ extensions: [record()], installed: 1 }));
    render(<ExtensionsTab />);
    await waitFor(() => expect(screen.getByText('Rust language support')).toBeInTheDocument());

    fireEvent.click(screen.getByText('Uninstall'));
    await screen.findByTestId('extension-uninstall-confirm');
    fireEvent.click(screen.getByText('Cancel'));

    await waitFor(() => expect(screen.queryByTestId('extension-uninstall-confirm')).not.toBeInTheDocument());
    expect(invokeMock).not.toHaveBeenCalledWith('extensions_uninstall', expect.anything());
  });

  /// The row is not flipped optimistically: an enable that did not persist must
  /// not read as though it did.
  it('leaves the row alone and reports when an enable fails', async () => {
    invokeMock.mockImplementation((cmd: string) =>
      cmd === 'extensions_set_enabled'
        ? Promise.reject(new Error("'my-lang' cannot be enabled or disabled: its manifest did not load"))
        : Promise.resolve(listing({ extensions: [record()], installed: 1 })),
    );

    render(<ExtensionsTab />);
    await waitFor(() => expect(screen.getByRole('switch', { name: 'Disable Rust language support' })).toBeInTheDocument());

    fireEvent.click(screen.getByRole('switch', { name: 'Disable Rust language support' }));

    await waitFor(() => expect(screen.getByTestId('extension-list-error')).toBeInTheDocument());
    await waitFor(() =>
      expect(screen.getByRole('switch', { name: 'Disable Rust language support' })).toHaveAttribute('aria-checked', 'true'),
    );
  });
});