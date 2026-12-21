/**
 * The auto-install setting as a *setting*: discoverable, per project, and
 * honest about what it will and will not do on the user's behalf.
 *
 * The two sentences in the panel are the contract, not decoration. A user
 * reading only this panel has to be able to answer "will HARU touch anything
 * outside its own directory?" and "will it run `npm install -g` behind my
 * back?" — so both are asserted on the rendered text.
 */
import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, cleanup } from '@testing-library/react';

vi.mock('monaco-editor', () => ({ editor: { getModels: () => [] } }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn().mockResolvedValue(null) }));
vi.mock('@tauri-apps/api/event', () => ({ listen: () => Promise.resolve(() => {}) }));

import LspAutoInstallSetting from '../LspAutoInstallSetting';
import { useLspStore, resetAutoInstallLatches } from '../../../lib/lsp/lspStore';
import { autoInstallLatch, indexNpmSources, type LspInstallState } from '../../../lib/lsp/autoInstall';
import { resetLanguageSupport } from '../../../lib/lsp/support';
import { useLspSettings, DEFAULT_LSP_AUTO_INSTALL } from '../../../store';
import { useHaruStore } from '../../../store/haruStore';

const PROJECT = 'C:/proj';

beforeEach(() => {
  cleanup();
  resetLanguageSupport();
  resetAutoInstallLatches();
  useLspStore.setState({ installs: new Map(), serverStatuses: new Map(), privateNpm: null });
  useLspSettings.setState({
    lspAutoInstall: DEFAULT_LSP_AUTO_INSTALL,
    lspAutoInstallByProject: {},
  });
  useHaruStore.setState({ currentProject: { path: PROJECT } as never });
});

describe('discoverability', () => {
  it('is a labelled control, not a hidden flag', () => {
    render(<LspAutoInstallSetting />);
    const toggle = screen.getByTestId('lsp-autoinstall-toggle');
    expect(toggle).toHaveAttribute('aria-pressed', 'true');
    expect(toggle).toHaveAttribute('aria-label', expect.stringContaining('automatically'));
  });

  it('shows the state that applies to THIS project', () => {
    useLspSettings.setState({ lspAutoInstall: true, lspAutoInstallByProject: { 'c:/proj': false } });
    render(<LspAutoInstallSetting />);
    expect(screen.getByTestId('lsp-autoinstall-toggle')).toHaveAttribute('aria-pressed', 'false');
  });

  it('turns off for this project only when clicked', () => {
    render(<LspAutoInstallSetting />);
    screen.getByTestId('lsp-autoinstall-toggle').click();
    expect(useLspSettings.getState().lspAutoInstallByProject['c:/proj']).toBe(false);
    // Another project is untouched: the setting is per project, so it must be.
    expect(useLspSettings.getState().lspAutoInstall).toBe(true);
  });
});

describe('an ephemeral worktree inherits the base project setting', () => {
  const WORKTREE = 'C:/worktrees/thread-1';
  const BASE = 'C:/base';

  beforeEach(() => {
    useHaruStore.setState({
      currentProject: { path: WORKTREE, policyRoot: BASE } as never,
    });
  });

  it('reads the base override and writes the base key when toggled', () => {
    useLspSettings.setState({
      lspAutoInstall: true,
      lspAutoInstallByProject: { 'c:/base': false },
    });
    render(<LspAutoInstallSetting />);

    const toggle = screen.getByTestId('lsp-autoinstall-toggle');
    expect(toggle).toHaveAttribute('aria-pressed', 'false');
    expect(document.body.textContent).toMatch(/base project/i);
    expect(document.body.textContent).toMatch(/inherits/i);

    toggle.click();

    // The toggle edits the project the checkout inherits from; a worktree-only
    // override would never be read by the worktree policy resolution.
    expect(useLspSettings.getState().lspAutoInstallByProject['c:/base']).toBe(true);
    expect(
      useLspSettings.getState().lspAutoInstallByProject['c:/worktrees/thread-1'],
    ).toBeUndefined();
    expect(useLspSettings.getState().lspAutoInstall).toBe(true);
  });
});

describe('the panel states what it will and will not do', () => {
  it('names the directory the download goes into, and says nowhere else', () => {
    render(<LspAutoInstallSetting />);
    const text = document.body.textContent ?? '';
    expect(text).toContain('~/.haru/lsp/');
    expect(text).toMatch(/nothing outside that directory is changed/i);
  });

  it('says outright that a package-manager server is never installed automatically', () => {
    render(<LspAutoInstallSetting />);
    const text = document.body.textContent ?? '';
    expect(text).toMatch(/never installed this way/i);
    expect(text).toMatch(/global installation/i);
  });
});

describe('a language whose install did not settle is listed, with one action', () => {
  const state = (over: Partial<LspInstallState>): LspInstallState => ({
    id: 'python',
    phase: 'NotInstalled',
    version: null,
    error: 'Aleph already tried to download pyright-langserver once and it did not finish.',
    requestId: 1,
    log: [],
    ...over,
  });

  it('lists a managed language with a Retry', () => {
    useLspStore.setState({ installs: new Map([['python', state({})]]) });
    render(<LspAutoInstallSetting />);
    const row = screen.getByTestId('lsp-install-row');
    expect(row).toHaveAttribute('data-language', 'python');
    expect(screen.getByTestId('lsp-install-reason')).toHaveTextContent('did not finish');
    // Retry is the deliberate re-arm the reference implementation cannot do.
    expect(screen.getByTestId('lsp-install-retry')).toBeTruthy();
    expect(screen.queryByTestId('lsp-install-oneclick')).toBeNull();
  });

  it('lists a package-manager language with a one-click Install instead', () => {
    useLspStore.setState({
      installs: new Map([
        ['php', state({ id: 'php', error: 'intelephense installs from a package manager. Run: npm install -g intelephense' })],
      ]),
    });
    render(<LspAutoInstallSetting />);
    expect(screen.getByTestId('lsp-install-oneclick')).toBeTruthy();
    expect(screen.queryByTestId('lsp-install-retry')).toBeNull();
  });

  it('offers Retry, not the global install, for a language with a private npm recipe', () => {
    // The regression this row is prone to: `classifyServerKind` is called here
    // without the private recipe, so every npm language classifies
    // `package-manager` and the row offers an "Install" that runs
    // `npm install -g` — the machine mutation the automatic path exists to avoid,
    // behind the button that is supposed to be the safe one.
    useLspStore.setState({
      installs: new Map([
        ['json', state({ id: 'json', phase: 'Failed', error: 'Aleph could not install vscode-json-language-server: ETIMEDOUT' })],
      ]),
      privateNpm: indexNpmSources([
        { languageId: 'json', privateNpm: { package: 'vscode-langservers-extracted', entry: 'vscode-json-language-server' } },
      ]),
    });
    render(<LspAutoInstallSetting />);
    expect(screen.getByTestId('lsp-install-retry')).toBeTruthy();
    expect(screen.queryByTestId('lsp-install-oneclick')).toBeNull();
  });

  it('lists a settled failure, with the reason it failed', () => {
    useLspStore.setState({
      installs: new Map([
        ['python', state({ phase: 'Failed', error: 'Aleph could not download pyright-langserver: connect ETIMEDOUT' })],
      ]),
    });
    render(<LspAutoInstallSetting />);
    expect(screen.getByTestId('lsp-install-reason')).toHaveTextContent('ETIMEDOUT');
  });

  it('lists nothing at all when every install settled', () => {
    useLspStore.setState({
      installs: new Map([
        ['python', state({ phase: 'Ready', version: '1.1.414' })],
        ['rust', state({ id: 'rust', phase: 'Ready' })],
      ]),
    });
    render(<LspAutoInstallSetting />);
    expect(screen.queryByTestId('lsp-install-row')).toBeNull();
  });

  it('re-arms the latch when a managed Retry is pressed', async () => {
    useLspStore.setState({ installs: new Map([['python', state({ phase: 'Failed' })]]) });
    autoInstallLatch.fire('python');
    expect(autoInstallLatch.has('python')).toBe(true);
    render(<LspAutoInstallSetting />);
    screen.getByTestId('lsp-install-retry').click();
    await vi.waitFor(() => expect(autoInstallLatch.has('python')).toBe(false));
  });
});
