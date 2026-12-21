import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';
import ConnectorsTab from '../tabs/ConnectorsTab';
import type { ConnectorSummary } from '../../../lib/api/connectors';

const invoke = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/core', () => ({ invoke }));

const KINDS = [
  {
    id: 'slack',
    name: 'Slack',
    description: 'Send messages to Slack channels',
    config_fields: [
      { key: 'channel', label: 'Default channel', placeholder: '#general', required: false, secret: false },
    ],
    actions: [],
  },
  {
    id: 'github',
    name: 'GitHub',
    description: 'Repositories and issues',
    config_fields: [
      { key: 'base_url', label: 'API base URL', placeholder: 'https://api.github.com', required: false, secret: false },
      { key: 'token', label: 'Access token', placeholder: 'ghp_...', required: true, secret: true },
    ],
    actions: [{ id: 'list_issues', description: 'List issues', params: {} }],
  },
];

function summary(overrides: Partial<ConnectorSummary> = {}): ConnectorSummary {
  return {
    id: 'conn-1',
    kind: 'github',
    name: 'GitHub work',
    config_json: { base_url: 'https://api.github.com' },
    enabled: true,
    bot_ids: ['bot-a'],
    configured_secrets: ['token'],
    created_at_ms: 1,
    updated_at_ms: 1,
    ...overrides,
  };
}

beforeEach(() => {
  invoke.mockReset();
});

it('shows the empty state, creates a connector with dynamic config and secret fields, and tests it', async () => {
  let saved: ConnectorSummary[] = [];
  invoke.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
    if (command === 'connector_kinds') return KINDS;
    if (command === 'connector_list') return saved;
    if (command === 'connector_create') {
      const input = args?.input as {
        kind: string;
        name: string;
        config?: Record<string, unknown>;
        secrets?: Record<string, string>;
        enabled?: boolean;
        bot_ids?: string[];
      };
      const created = summary({
        id: 'conn-1',
        kind: input.kind,
        name: input.name,
        config_json: input.config,
        enabled: input.enabled ?? true,
        bot_ids: input.bot_ids ?? [],
        configured_secrets: Object.keys(input.secrets ?? {}),
      });
      saved = [created];
      return created;
    }
    if (command === 'connector_test') {
      return { ok: true, message: 'Connected to GitHub', latency_ms: 42 };
    }
    throw new Error(`Unexpected command ${command}`);
  });

  render(<ConnectorsTab />);
  await screen.findByText('No connectors yet');

  fireEvent.click(screen.getAllByRole('button', { name: 'Add connector' })[0]);
  expect(screen.getByRole('dialog', { name: 'Add connector' })).toBeInTheDocument();
  // The first kind is selected by default; switching kinds swaps the fields.
  expect(screen.getByLabelText('Default channel')).toBeInTheDocument();
  fireEvent.change(screen.getByLabelText('Connector kind'), { target: { value: 'github' } });
  expect(screen.queryByLabelText('Default channel')).toBeNull();

  fireEvent.change(screen.getByLabelText('Name'), { target: { value: 'GitHub work' } });
  fireEvent.change(screen.getByLabelText('API base URL'), {
    target: { value: 'https://api.github.com' },
  });
  const tokenInput = screen.getByLabelText('Access token');
  expect(tokenInput).toHaveAttribute('type', 'password');
  fireEvent.change(tokenInput, { target: { value: 'ghp_secret' } });
  fireEvent.change(screen.getByLabelText('Allowed crew IDs (optional)'), {
    target: { value: 'bot-a, bot-b' },
  });

  fireEvent.click(screen.getByRole('button', { name: 'Save connector' }));
  await waitFor(() =>
    expect(invoke).toHaveBeenCalledWith('connector_create', {
      input: {
        kind: 'github',
        name: 'GitHub work',
        config: { base_url: 'https://api.github.com' },
        secrets: { token: 'ghp_secret' },
        enabled: true,
        bot_ids: ['bot-a', 'bot-b'],
      },
    }),
  );

  expect(await screen.findByText('GitHub work')).toBeInTheDocument();
  expect(screen.getByText('GitHub')).toBeInTheDocument();
  expect(screen.getByText(/1 secret configured/)).toBeInTheDocument();
  expect(screen.getByText('Enabled')).toBeInTheDocument();

  fireEvent.click(screen.getByRole('button', { name: 'Test GitHub work' }));
  expect(await screen.findByText('Connected to GitHub · 42 ms')).toBeInTheDocument();
  expect(invoke).toHaveBeenCalledWith('connector_test', { id: 'conn-1' });
});

it('edits without prefilling secrets, toggles, shows the audit log, and deletes', async () => {
  let saved: ConnectorSummary[] = [summary()];
  invoke.mockImplementation(async (command: string, args?: Record<string, unknown>) => {
    if (command === 'connector_kinds') return KINDS;
    if (command === 'connector_list') return saved;
    if (command === 'connector_update') {
      const id = args?.id as string;
      const patch = args?.patch as {
        name?: string;
        config?: Record<string, unknown>;
        enabled?: boolean;
        bot_ids?: string[];
      };
      const current = saved.find((item) => item.id === id) ?? summary();
      const updated: ConnectorSummary = {
        ...current,
        name: patch.name ?? current.name,
        config_json: patch.config ?? current.config_json,
        enabled: patch.enabled ?? current.enabled,
        bot_ids: patch.bot_ids ?? current.bot_ids,
      };
      saved = saved.map((item) => (item.id === id ? updated : item));
      return updated;
    }
    if (command === 'connector_delete') {
      saved = [];
      return true;
    }
    if (command === 'connector_audit_list') {
      return [
        {
          id: 'log-1',
          connector_id: 'conn-1',
          action: 'list_issues',
          ok: true,
          success: true,
          status: 'ok',
          detail: 'HTTP 200',
          duration_ms: 12,
          created_at_ms: 1_700_000_000_000,
        },
      ];
    }
    throw new Error(`Unexpected command ${command}`);
  });

  render(<ConnectorsTab />);
  expect(await screen.findByText('GitHub work')).toBeInTheDocument();

  fireEvent.click(screen.getByRole('button', { name: 'Edit GitHub work' }));
  expect(screen.getByRole('dialog', { name: 'Edit connector' })).toBeInTheDocument();
  const secretInput = screen.getByLabelText('Access token');
  expect(secretInput).toHaveValue('');
  expect(secretInput).toHaveAttribute('type', 'password');
  expect(screen.getByLabelText('Name')).toHaveValue('GitHub work');
  expect(screen.getByLabelText('API base URL')).toHaveValue('https://api.github.com');

  fireEvent.change(screen.getByLabelText('Name'), { target: { value: 'GitHub org' } });
  fireEvent.click(screen.getByRole('button', { name: 'Save connector' }));
  await waitFor(() =>
    expect(invoke).toHaveBeenCalledWith('connector_update', {
      id: 'conn-1',
      patch: {
        name: 'GitHub org',
        config: { base_url: 'https://api.github.com' },
        enabled: true,
        bot_ids: ['bot-a'],
      },
    }),
  );
  expect(await screen.findByText('GitHub org')).toBeInTheDocument();

  fireEvent.click(screen.getByRole('button', { name: 'Disable GitHub org' }));
  await waitFor(() =>
    expect(invoke).toHaveBeenCalledWith('connector_update', {
      id: 'conn-1',
      patch: { enabled: false },
    }),
  );
  expect(await screen.findByText('Disabled')).toBeInTheDocument();

  fireEvent.click(screen.getByRole('button', { name: 'Audit log for GitHub org' }));
  expect(await screen.findByText('list_issues')).toBeInTheDocument();
  expect(invoke).toHaveBeenCalledWith('connector_audit_list', {
    connectorId: 'conn-1',
    limit: 20,
  });

  fireEvent.click(screen.getByRole('button', { name: 'Delete GitHub org' }));
  await waitFor(() =>
    expect(invoke).toHaveBeenCalledWith('connector_delete', { id: 'conn-1' }),
  );
  expect(await screen.findByText('No connectors yet')).toBeInTheDocument();
});
