import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { providerList, type ProviderInfo } from '../../../lib/api/providers';
import { useStore } from '../../../store';
import { useAgentWindowStore } from '../../agentStore';
import { useFirstRunProviderGate } from '../useFirstRunProviderGate';
import {
  FIRST_RUN_PROVIDER_STORAGE_KEY,
  readFirstRunProviderState,
} from '../firstRunProvider';

vi.mock('../../../lib/api/providers', () => ({
  providerList: vi.fn(),
  providerIsUsable: (info: Pick<ProviderInfo, 'has_key' | 'availability'>) =>
    info.has_key && (info.availability ?? 'available') === 'available',
}));

const mockedList = vi.mocked(providerList);

const available: ProviderInfo = {
  provider: 'openai',
  has_key: true,
  base_url: 'https://api.openai.com/v1',
  model: 'gpt-5.6-sol',
  availability: 'available',
};

const planBlocked: ProviderInfo = {
  provider: 'commandcode',
  has_key: true,
  base_url: 'https://api.commandcode.ai/provider/v1',
  model: 'deepseek/deepseek-v4.1-flash',
  availability: 'models_unavailable',
  availability_reason: 'plan_upgrade_required',
};

function Probe() {
  const gate = useFirstRunProviderGate();
  return (
    <div>
      <span data-testid="phase">{gate.phase}</span>
      <span data-testid="count">{gate.providers.length}</span>
      <span data-testid="load-failed">{String(gate.loadFailed)}</span>
      <button type="button" onClick={gate.skip}>
        skip
      </button>
      <button type="button" onClick={gate.complete}>
        complete
      </button>
      <button type="button" onClick={gate.openProviderSettings}>
        open settings
      </button>
    </div>
  );
}

function setOnboarded(hasOnboarded: boolean | undefined) {
  useStore.setState((state) => ({
    profile: { ...state.profile, hasOnboarded: hasOnboarded as boolean },
  }));
}

describe('useFirstRunProviderGate', () => {
  beforeEach(() => {
    localStorage.clear();
    mockedList.mockReset();
    mockedList.mockResolvedValue([]);
    useAgentWindowStore.setState({ settingsOpen: false });
    setOnboarded(false);
  });

  it('shows for a new install with no usable provider', async () => {
    render(<Probe />);
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('visible'));
  });

  it('shows when the profile has no onboarding flag yet', async () => {
    setOnboarded(undefined);
    render(<Probe />);
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('visible'));
  });

  it('stays hidden for an existing install and does not even ask for providers', async () => {
    setOnboarded(true);
    render(<Probe />);
    expect(screen.getByTestId('phase')).toHaveTextContent('hidden');
    expect(mockedList).not.toHaveBeenCalled();
  });

  it('stays hidden when a provider is already usable', async () => {
    mockedList.mockResolvedValue([available]);
    render(<Probe />);
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('hidden'));
  });

  it('shows for a saved key that the plan makes unusable', async () => {
    mockedList.mockResolvedValue([planBlocked]);
    render(<Probe />);
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('visible'));
    expect(screen.getByTestId('count')).toHaveTextContent('1');
  });

  it('keeps the first-run screen up with Retry when provider status cannot be read', async () => {
    mockedList.mockRejectedValue(new Error('backend unavailable'));
    render(<Probe />);
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('visible'));
    expect(screen.getByTestId('load-failed')).toHaveTextContent('true');
  });

  it('does not yank a visible screen when a background refresh fails', async () => {
    render(<Probe />);
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('visible'));
    mockedList.mockRejectedValue(new Error('network went away'));
    fireEvent(window, new Event('focus'));
    await waitFor(() => expect(screen.getByTestId('load-failed')).toHaveTextContent('true'));
    expect(screen.getByTestId('phase')).toHaveTextContent('visible');
  });

  it('does not yank a visible screen when a refresh finds a usable provider', async () => {
    render(<Probe />);
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('visible'));
    mockedList.mockResolvedValue([available]);
    fireEvent(window, new Event('focus'));
    await waitFor(() => expect(screen.getByTestId('count')).toHaveTextContent('1'));
    expect(screen.getByTestId('phase')).toHaveTextContent('visible');
  });

  it('Skip records the one-time outcome and marks the profile onboarded', async () => {
    render(<Probe />);
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('visible'));
    fireEvent.click(screen.getByRole('button', { name: 'skip' }));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('hidden'));
    expect(readFirstRunProviderState()?.outcome).toBe('skipped');
    expect(localStorage.getItem(FIRST_RUN_PROVIDER_STORAGE_KEY)).toContain('skipped');
    expect(useStore.getState().profile.hasOnboarded).toBe(true);
  });

  it('Continue only completes when a provider is actually usable', async () => {
    mockedList.mockResolvedValue([planBlocked]);
    render(<Probe />);
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('visible'));
    fireEvent.click(screen.getByRole('button', { name: 'complete' }));
    expect(screen.getByTestId('phase')).toHaveTextContent('visible');
    expect(readFirstRunProviderState()).toBeNull();
  });
});
