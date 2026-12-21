import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import SettingsShell from '../../../packages/settings/SettingsShell';
import { requestSettingsTab } from '../../../packages/settings/settingsNav';
import type { ProviderInfo } from '../../../lib/api/providers';

const state = vi.hoisted(() => ({
  providers: [] as ProviderInfo[],
  personaModels: '',
  providerError: null as string | null,
  configs: [] as { key: string; value: unknown }[],
}));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (command: string, args: Record<string, unknown> = {}) => {
    if (command === 'provider_list') {
      if (state.providerError) throw new Error(state.providerError);
      return state.providers;
    }
    if (command === 'get_config') return { persona_models: state.personaModels };
    if (command === 'set_config') {
      const value = String(args.value);
      state.personaModels = value;
      state.configs.push({ key: String(args.key), value });
      return null;
    }
    if (command === 'agent_instructions_get') return { main: '', subagents: {} };
    if (command === 'daemon_status') {
      return { running: false, listen_addr: '', active_sessions: 0 };
    }
    if (command === 'permission_list_rules') return [];
    if (command === 'provider_test') {
      return { ok: true, latency_ms: 12, model_count: 2, error: null };
    }
    return null;
  }),
}));

beforeAll(() => {
  if (!Element.prototype.scrollTo) Element.prototype.scrollTo = () => {};
  if (!Element.prototype.hasPointerCapture) Element.prototype.hasPointerCapture = () => false;
  if (!Element.prototype.setPointerCapture) Element.prototype.setPointerCapture = () => {};
  if (!Element.prototype.releasePointerCapture) Element.prototype.releasePointerCapture = () => {};
  if (!Element.prototype.scrollIntoView) Element.prototype.scrollIntoView = () => {};
});

beforeEach(() => {
  state.providers = [
    provider({ provider: 'openai', model: 'gpt-5.6-sol' }),
    provider({ provider: 'anthropic', model: 'claude-sonnet-4.5' }),
  ];
  state.personaModels = '';
  state.providerError = null;
  state.configs = [];
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const roleLabels = [
  'Planner Agent',
  'Coder Agent',
  'Verifier Agent',
  'Reviewer Agent',
  'Researcher',
  'Bug Hunter',
];

function provider(overrides: Partial<ProviderInfo> & Pick<ProviderInfo, 'provider'>): ProviderInfo {
  return {
    has_key: true,
    base_url: 'https://api.example.com/v1',
    model: null,
    availability: 'available',
    ...overrides,
  };
}

async function openAgentTab() {
  requestSettingsTab('agent');
  render(<SettingsShell onClose={() => {}} />);
  // The settings shell loads the tab via a dynamic import on first open.
  await screen.findByText('Delegated tasks', {}, { timeout: 5000 });
  for (const label of roleLabels) {
    // A label can appear twice: the role row and the sub-agent instructions
    // pill share names such as "Bug Hunter".
    expect(screen.getAllByText(label).length).toBeGreaterThan(0);
  }
  const selects = await screen.findAllByRole('combobox');
  return selects.slice(0, 6);
}

async function openRole(select: HTMLElement) {
  fireEvent.click(select);
  return screen.findAllByRole('option');
}

function lastSaved(): Record<string, { provider?: string | null; model?: string }> {
  return JSON.parse(String(state.configs[state.configs.length - 1]?.value)) as Record<
    string,
    { provider?: string | null; model?: string }
  >;
}

describe('Agent settings delegated-task model assignment', () => {
  it('renders all six role selectors, with Planner clearly marked not applied', async () => {
    const selects = await openAgentTab();
    expect(selects).toHaveLength(6);
    expect(selects[0]).toBeDisabled();
    expect(screen.getByText('Not applied')).toBeInTheDocument();

    for (const select of selects.slice(1)) {
      const options = await openRole(select);
      expect(options.map((option) => option.textContent)).toEqual([
        'Use the default model',
        'OpenAI — gpt-5.6-sol',
        'Anthropic — claude-sonnet-4.5',
      ]);
      fireEvent.keyDown(options[0], { key: 'Escape' });
    }
  });

  it('changes a role, persists provider+model, and renders it again after reopen', async () => {
    const selects = await openAgentTab();
    const options = await openRole(selects[1]);
    fireEvent.click(options[2]);

    await waitFor(() => expect(state.configs).toHaveLength(1));
    const saved = lastSaved();
    expect(saved.coder).toEqual({ provider: 'anthropic', model: 'claude-sonnet-4.5' });
    expect(selects[1].textContent).toContain('Anthropic — claude-sonnet-4.5');

    cleanup();
    const reopened = await openAgentTab();
    expect(reopened[1].textContent).toContain('Anthropic — claude-sonnet-4.5');
    expect(reopened[2].textContent).toContain('Use the default model');
  });

  it('does not switch a role Select between uncontrolled and controlled while config loads', async () => {
    const warn = vi.spyOn(console, 'warn').mockImplementation(() => {});
    const error = vi.spyOn(console, 'error').mockImplementation(() => {});
    state.personaModels = JSON.stringify({
      coder: { provider: 'openai', model: 'gpt-5.6-sol' },
    });
    const selects = await openAgentTab();
    await waitFor(() => expect(selects[1].textContent).toContain('OpenAI — gpt-5.6-sol'));
    const messages = [...warn.mock.calls, ...error.mock.calls]
      .flat()
      .map((entry) => String(entry))
      .join(' ');
    expect(messages).not.toContain('uncontrolled to controlled');
  });

  it('resolves a legacy unique bare id, but refuses to guess when it is ambiguous', async () => {
    state.personaModels = JSON.stringify({ coder: 'gpt-5.6-sol' });
    const unique = await openAgentTab();
    await waitFor(() => expect(unique[1].textContent).toContain('OpenAI — gpt-5.6-sol'));

    cleanup();
    state.personaModels = JSON.stringify({ coder: 'gpt-4o' });
    state.providers = [
      provider({ provider: 'openai', model: 'gpt-4o' }),
      provider({ provider: 'anthropic', model: 'gpt-4o' }),
    ];
    const ambiguous = await openAgentTab();
    await waitFor(() =>
      expect(ambiguous[1].textContent).toContain('gpt-4o — unavailable (choose a provider)'),
    );
    const options = await openRole(ambiguous[1]);
    expect(options.map((option) => option.textContent)).toContain('OpenAI — gpt-4o');
    expect(options.map((option) => option.textContent)).toContain('Anthropic — gpt-4o');
    await waitFor(() => {
      const unavailable = options.find((option) =>
        option.textContent?.includes('choose a provider'),
      );
      expect(unavailable).toBeDefined();
      expect(unavailable).toHaveAttribute('data-disabled');
    });
  });

  it('stores an explicit provider when an ambiguous bare id is chosen', async () => {
    state.personaModels = JSON.stringify({ coder: 'gpt-4o' });
    state.providers = [
      provider({ provider: 'openai', model: 'gpt-4o' }),
      provider({ provider: 'anthropic', model: 'gpt-4o' }),
    ];
    const selects = await openAgentTab();
    const options = await openRole(selects[1]);
    fireEvent.click(options.find((option) => option.textContent === 'Anthropic — gpt-4o')!);
    await waitFor(() => expect(state.configs).toHaveLength(1));
    expect(lastSaved().coder).toEqual({ provider: 'anthropic', model: 'gpt-4o' });
  });

  it('keeps a saved provider+model visible as unavailable when it disappears', async () => {
    state.personaModels = JSON.stringify({
      coder: { provider: 'commandcode', model: 'deepseek/deepseek-v4.1-flash' },
    });
    const selects = await openAgentTab();
    await waitFor(() =>
      expect(selects[1].textContent).toContain(
        'Command Code — deepseek/deepseek-v4.1-flash — unavailable',
      ),
    );
    const options = await openRole(selects[1]);
    const unavailable = options.find((option) =>
      option.textContent?.includes('deepseek/deepseek-v4.1-flash'),
    );
    expect(unavailable).toBeDefined();
    expect(unavailable).toHaveAttribute('data-disabled');
  });

  it('adds the Research selector and persists research as provider+model', async () => {
    const selects = await openAgentTab();
    const options = await openRole(selects[4]);
    fireEvent.click(options[1]);
    await waitFor(() => expect(state.configs).toHaveLength(1));
    expect(lastSaved().research).toEqual({ provider: 'openai', model: 'gpt-5.6-sol' });
  });

  it('assigns the Bug Hunter role and persists it under the bug key', async () => {
    const selects = await openAgentTab();
    const options = await openRole(selects[5]);
    fireEvent.click(options[1]);
    await waitFor(() => expect(state.configs).toHaveLength(1));
    expect(lastSaved().bug).toEqual({ provider: 'openai', model: 'gpt-5.6-sol' });
  });

  it('renders a saved Bug Hunter assignment when the tab reopens', async () => {
    state.personaModels = JSON.stringify({
      bug: { provider: 'anthropic', model: 'claude-sonnet-4.5' },
    });
    const selects = await openAgentTab();
    await waitFor(() =>
      expect(selects[5].textContent).toContain('Anthropic — claude-sonnet-4.5'),
    );
  });

  it('preserves Planner and unknown role assignments when another role changes', async () => {
    state.personaModels = JSON.stringify({
      planner: { provider: 'openai', model: 'gpt-5.6-sol' },
      FutureRole: 'future-model',
      coder: { provider: 'openai', model: 'gpt-5.6-sol' },
    });
    const selects = await openAgentTab();
    const options = await openRole(selects[2]);
    fireEvent.click(options[2]);
    await waitFor(() => expect(state.configs).toHaveLength(1));
    const saved = lastSaved();
    expect(saved.planner).toEqual({ provider: 'openai', model: 'gpt-5.6-sol' });
    expect(saved.FutureRole).toEqual({ provider: null, model: 'future-model' });
    expect(saved.verifier).toEqual({ provider: 'anthropic', model: 'claude-sonnet-4.5' });
  });

  it('renders every selector when only a plan-blocked provider exists', async () => {
    state.providers = [
      provider({
        provider: 'commandcode',
        model: 'deepseek/deepseek-v4.1-flash',
        availability: 'models_unavailable',
        availability_reason: 'plan_upgrade_required',
      }),
    ];
    const selects = await openAgentTab();
    expect(selects.map((select) => select.textContent)).toEqual([
      'Use the default model',
      'Use the default model',
      'Use the default model',
      'Use the default model',
      'Use the default model',
      'Use the default model',
    ]);
    expect(screen.getByText(/Add your API keys/)).toBeInTheDocument();
  });

  it('keeps the role pickers mounted when provider discovery fails', async () => {
    state.providerError = 'provider catalog unavailable';
    const selects = await openAgentTab();
    expect(selects).toHaveLength(6);
    expect(screen.getByText(/provider catalog unavailable/)).toBeInTheDocument();
  });

  it('persists the Always approve plans preference from the Plan Approval section', async () => {
    const { useAgentPrefs } = await import('../../../agent-window/prefs');
    useAgentPrefs.setState({ autoApprovePlans: false });
    await openAgentTab();
    const toggle = screen.getByRole('switch', { name: 'Always approve plans' });
    expect(toggle.getAttribute('aria-checked')).toBe('false');
    fireEvent.click(toggle);
    await waitFor(() => expect(useAgentPrefs.getState().autoApprovePlans).toBe(true));
    expect(
      JSON.parse(localStorage.getItem('haru-agent-storage') ?? '{}').state.autoApprovePlans,
    ).toBe(true);
  });
});
