import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { ComponentProps } from 'react';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { openUrl } from '@tauri-apps/plugin-opener';
import FirstRunProviderSetup from '../FirstRunProviderSetup';
import {
  providerDiscoverExisting,
  providerImportExisting,
  type DiscoveredProviderSource,
  type ProviderInfo,
} from '../../../lib/api/providers';

// The first-run screen reuses the shared card; its own auth state machine is
// covered by the provider settings tests.
vi.mock('../../../components/settings/ProviderAccountCard', () => ({
  default: ({ provider, label }: { provider: string; label?: string }) => (
    <div data-testid="provider-account-card" data-provider={provider}>
      Shared account card: {label ?? provider}
    </div>
  ),
}));

// Discovery is a backend call; its own scanner is tested in Rust.
vi.mock('../../../lib/api/providers', () => ({
  providerIsUsable: (info: Pick<ProviderInfo, 'has_key' | 'availability'>) =>
    info.has_key && (info.availability ?? 'available') === 'available',
  providerDiscoverExisting: vi.fn(),
  providerImportExisting: vi.fn(),
}));

const openUrlMock = vi.mocked(openUrl);
const discoverMock = vi.mocked(providerDiscoverExisting);
const importMock = vi.mocked(providerImportExisting);

const envSource: DiscoveredProviderSource = {
  id: 'env:OPENAI_API_KEY',
  provider: 'openai',
  label: 'OpenAI API key',
  source_kind: 'env',
  source_path: '$OPENAI_API_KEY',
  usable: true,
};

const cliHomeSource: DiscoveredProviderSource = {
  id: 'cli-home:anthropic',
  provider: 'anthropic',
  label: 'Claude Code',
  source_kind: 'cli_home',
  source_path: '~/.claude',
  usable: false,
  reason: 'detected - sign in via the Claude card',
};

const rows: ProviderInfo[] = [
  {
    provider: 'openai',
    name: 'OpenAI',
    has_key: true,
    base_url: 'https://api.openai.com/v1',
    model: 'gpt-5.6-sol',
    availability: 'available',
  },
  {
    provider: 'commandcode',
    name: 'Command Code',
    has_key: true,
    base_url: 'https://api.commandcode.ai/provider/v1',
    model: 'deepseek/deepseek-v4.1-flash',
    availability: 'models_unavailable',
    availability_reason: 'plan_upgrade_required',
  },
];

function noop() {}

function renderSetup(overrides: Partial<ComponentProps<typeof FirstRunProviderSetup>> = {}) {
  return render(
    <FirstRunProviderSetup
      providers={[]}
      onConnected={noop}
      onSkip={noop}
      onContinue={noop}
      onRetry={noop}
      onOpenSettings={noop}
      {...overrides}
    />,
  );
}

function openProvider(name: RegExp) {
  fireEvent.click(screen.getByRole('radio', { name }));
}

describe('FirstRunProviderSetup', () => {
  beforeEach(() => {
    openUrlMock.mockReset();
    openUrlMock.mockResolvedValue(undefined);
    discoverMock.mockReset();
    discoverMock.mockResolvedValue([]);
    importMock.mockReset();
    importMock.mockResolvedValue({ provider: 'openai', imported: true, message: 'Imported openai' });
  });

  it('renders one compact band without a provider card or open dialog', () => {
    renderSetup();
    expect(screen.getByRole('heading', { name: 'Set up an agent' })).toBeInTheDocument();
    expect(screen.getByText('One model provider is enough.')).toBeInTheDocument();
    expect(screen.getByRole('radiogroup', { name: 'Model provider' })).toBeInTheDocument();
    expect(screen.getAllByRole('radio')).toHaveLength(8);
    expect(screen.getByRole('radio', { name: /Fireworks AI/ })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Continue' })).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Skip for now' })).toBeEnabled();
    expect(screen.getByText('No provider connected')).toBeInTheDocument();
    // No card-in-card detail and no auth form on initial render.
    expect(screen.queryByTestId('provider-account-card')).not.toBeInTheDocument();
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('hides the detected section when nothing was found', async () => {
    renderSetup();
    await waitFor(() => expect(discoverMock).toHaveBeenCalledTimes(1));
    expect(screen.queryByText('Found on this computer')).not.toBeInTheDocument();
  });

  it('lists detected sources with a Use action only for importable ones', async () => {
    discoverMock.mockResolvedValue([envSource, cliHomeSource]);
    renderSetup();
    expect(
      await screen.findByRole('heading', { name: 'Found on this computer' }),
    ).toBeInTheDocument();
    expect(screen.getByText('OpenAI API key')).toBeInTheDocument();
    expect(screen.getByText('$OPENAI_API_KEY')).toBeInTheDocument();
    expect(screen.getByText('Claude Code')).toBeInTheDocument();
    expect(screen.getByText('detected - sign in via the Claude card')).toBeInTheDocument();
    expect(screen.getAllByRole('button', { name: /^Use / })).toHaveLength(1);
  });

  it('imports a detected source with Use and refreshes the provider status', async () => {
    discoverMock.mockResolvedValue([envSource]);
    const onConnected = vi.fn();
    renderSetup({ onConnected });
    fireEvent.click(await screen.findByRole('button', { name: /^Use / }));
    await waitFor(() => expect(importMock).toHaveBeenCalledWith('env:OPENAI_API_KEY'));
    expect(onConnected).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(screen.queryByText('OpenAI API key')).not.toBeInTheDocument());
  });

  it('keeps the source and reports a failed import', async () => {
    discoverMock.mockResolvedValue([envSource]);
    importMock.mockRejectedValue(new Error('This source is gone'));
    renderSetup();
    fireEvent.click(await screen.findByRole('button', { name: /^Use / }));
    expect(await screen.findByRole('alert')).toHaveTextContent('This source is gone');
    expect(screen.getByText('OpenAI API key')).toBeInTheDocument();
  });

  it('treats a connected, available provider as ready', () => {
    renderSetup({ providers: rows });
    expect(screen.getByRole('button', { name: 'Continue' })).toBeEnabled();
    expect(screen.getByText('Ready to start')).toBeInTheDocument();
    expect(screen.getByRole('radio', { name: /OpenAI API/ })).toHaveTextContent('Ready');
  });

  it('opens the shared provider card only after a tile is chosen', () => {
    renderSetup();
    openProvider(/Kimi Code/);
    expect(screen.getByRole('dialog', { name: 'Connect Kimi Code' })).toBeInTheDocument();
    expect(screen.getByTestId('provider-account-card')).toHaveAttribute(
      'data-provider',
      'kimi-code',
    );
    expect(screen.getByRole('button', { name: 'Providers' })).toBeInTheDocument();
  });

  it('does not count a plan-limited key as ready and explains it in the dialog', () => {
    renderSetup({ providers: [rows[1]] });
    expect(screen.getByRole('button', { name: 'Continue' })).toBeDisabled();
    expect(screen.getByText('A saved key is not usable yet')).toBeInTheDocument();
    openProvider(/Command Code/);
    expect(screen.getByRole('dialog', { name: 'Connect Command Code' })).toBeInTheDocument();
    expect(screen.getAllByText('Connected · Models unavailable').length).toBeGreaterThan(0);
    expect(screen.getByText(/Add credits or upgrade to GOAT/)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Open billing/ })).toBeInTheDocument();
    expect(screen.queryByTestId('provider-account-card')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Continue' })).toBeDisabled();
    expect(screen.getByRole('radio', { name: /Command Code/ })).toHaveAttribute(
      'aria-checked',
      'true',
    );
  });

  it('keeps Continue enabled when another provider is actually usable', () => {
    renderSetup({ providers: rows });
    openProvider(/Command Code/);
    expect(screen.getByRole('button', { name: 'Continue' })).toBeEnabled();
  });

  it('opens the real provider-owned link for the selected provider', () => {
    renderSetup();
    openProvider(/Command Code/);
    fireEvent.click(screen.getByRole('button', { name: /Open API keys/ }));
    expect(openUrlMock).toHaveBeenCalledWith('https://commandcode.ai/settings/keys');
  });

  it('keeps provider choice keyboard-operable without auto-opening the dialog', async () => {
    renderSetup();
    const radios = screen.getAllByRole('radio');
    const first = radios[0];
    first.focus();
    await waitFor(() => expect(first).toHaveFocus());
    fireEvent.keyDown(first, { key: 'ArrowDown' });
    expect(radios[1]).toHaveAttribute('aria-checked', 'true');
    await waitFor(() => expect(radios[1]).toHaveFocus());
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    fireEvent.keyDown(radios[1], { key: 'End' });
    expect(radios[radios.length - 1]).toHaveAttribute('aria-checked', 'true');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('closes the dialog with Back and Escape', async () => {
    renderSetup();
    openProvider(/Kimi Code/);
    fireEvent.click(screen.getByRole('button', { name: 'Providers' }));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();

    openProvider(/Kimi Code/);
    fireEvent.keyDown(document, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
  });

  it('offers Skip and a quiet path back to provider settings', () => {
    const onSkip = vi.fn();
    const onOpenSettings = vi.fn();
    renderSetup({ onSkip, onOpenSettings });
    fireEvent.click(screen.getByRole('button', { name: 'Skip for now' }));
    expect(onSkip).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole('button', { name: /Settings → Providers/ }));
    expect(onOpenSettings).toHaveBeenCalledTimes(1);
  });

  it('shows a calm checking state and disables Continue while status loads', () => {
    renderSetup({ loading: true });
    expect(screen.getByText('Checking provider status')).toBeInTheDocument();
    expect(screen.getAllByText('Checking')).toHaveLength(8);
    expect(screen.getByRole('button', { name: 'Continue' })).toBeDisabled();
  });

  it('recovers from a status read failure with Retry', () => {
    const onRetry = vi.fn();
    renderSetup({ loadFailed: true, onRetry });
    expect(screen.getByRole('alert')).toHaveTextContent('Provider status could not be read');
    fireEvent.click(screen.getByRole('button', { name: /Retry/ }));
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it('preselects a detected importable source when the screen opens', async () => {
    discoverMock.mockResolvedValue([cliHomeSource, envSource]);
    renderSetup();
    await waitFor(() =>
      expect(screen.getByRole('radio', { name: /OpenAI API/ })).toHaveAttribute(
        'aria-checked',
        'true',
      ),
    );
    // The detection-only hint does not move the selection.
    expect(screen.getAllByRole('radio')[0]).toHaveAttribute('aria-checked', 'false');
  });

  it('moves into the ready state after Use and focuses Continue', async () => {
    discoverMock.mockResolvedValue([envSource]);
    const onConnected = vi.fn();
    renderSetup({ onConnected });
    fireEvent.click(await screen.findByRole('button', { name: /^Use / }));
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Continue' })).toBeEnabled(),
    );
    expect(screen.getByRole('button', { name: 'Continue' })).toHaveFocus();
    expect(screen.getByRole('status')).toHaveTextContent('OpenAI API');
    expect(document.querySelector('.frp-band')).toHaveAttribute('data-state', 'ready');
    expect(onConnected).toHaveBeenCalledTimes(1);
  });

  it('opens directly in the ready state when a provider is already usable', () => {
    renderSetup({ providers: rows });
    expect(screen.getByRole('status')).toHaveTextContent('OpenAI API');
    expect(screen.getByRole('button', { name: 'Continue' })).toBeEnabled();
    expect(screen.getByRole('button', { name: 'Continue' })).toHaveFocus();
    expect(document.querySelector('.frp-band')).toHaveAttribute('data-state', 'ready');
    // No empty setup copy while a provider is usable.
    expect(screen.queryByText('No provider connected')).not.toBeInTheDocument();
  });

  it('retries a failed import and reaches ready', async () => {
    discoverMock.mockResolvedValue([envSource]);
    importMock.mockRejectedValueOnce(new Error('This source is gone'));
    renderSetup();
    fireEvent.click(await screen.findByRole('button', { name: /^Use / }));
    expect(await screen.findByRole('alert')).toHaveTextContent('This source is gone');
    fireEvent.click(screen.getByRole('button', { name: /Retry/ }));
    await waitFor(() => expect(importMock).toHaveBeenCalledTimes(2));
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Continue' })).toBeEnabled(),
    );
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('opens a tile with Enter and hands focus back on Escape', async () => {
    const user = userEvent.setup();
    renderSetup();
    const first = screen.getAllByRole('radio')[0];
    await waitFor(() => expect(first).toHaveFocus());
    await user.keyboard('{Enter}');
    expect(
      await screen.findByRole('dialog', { name: 'Connect OpenCode' }),
    ).toBeInTheDocument();
    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    await waitFor(() => expect(first).toHaveFocus());
  });
});

describe('FirstRunProviderSetup sharing consent', () => {
  it('records the optional cross-project sharing choice', () => {
    const onSharingChange = vi.fn();
    renderSetup({ sharing: false, onSharingChange });
    fireEvent.click(screen.getByRole('checkbox', { name: /share lessons across my projects/i }));
    expect(onSharingChange).toHaveBeenCalledWith(true);
  });

  it('is absent when the gate cannot record a consent', () => {
    renderSetup();
    expect(screen.queryByRole('checkbox')).toBeNull();
  });
});
