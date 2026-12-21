import { beforeEach, describe, expect, it, vi } from 'vitest';
import {
  connectorAuditList,
  connectorCall,
  connectorCreate,
  connectorDelete,
  connectorKinds,
  connectorList,
  connectorSetSecret,
  connectorTest,
  connectorUpdate,
} from '../connectors';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('../../transport', () => ({ invoke: invokeMock }));

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(null);
});

describe('connectors api', () => {
  it('loads kinds with safe array defaults and lists connectors', async () => {
    await expect(connectorKinds()).resolves.toEqual([]);
    expect(invokeMock).toHaveBeenLastCalledWith('connector_kinds');

    invokeMock.mockResolvedValueOnce([
      { id: 'github', name: 'GitHub', description: 'Repos and issues', config_fields: [], actions: [] },
    ]);
    const kinds = await connectorKinds();
    expect(kinds[0]).toMatchObject({ id: 'github', name: 'GitHub', config_fields: [], actions: [] });

    await expect(connectorList()).resolves.toEqual([]);
    expect(invokeMock).toHaveBeenLastCalledWith('connector_list');
  });

  it('creates and updates connectors with the backend input and patch shapes', async () => {
    invokeMock.mockResolvedValueOnce({
      id: 'conn-1',
      kind: 'github',
      name: 'GitHub work',
      config: { base_url: 'https://api.github.com' },
      enabled: true,
      bot_ids: [],
      configured_secrets: ['token'],
      created_at_ms: 1,
      updated_at_ms: 1,
    });
    const created = await connectorCreate({
      kind: 'github',
      name: 'GitHub work',
      config: { base_url: 'https://api.github.com' },
      secrets: { token: 'ghp_secret' },
      enabled: true,
      bot_ids: [],
    });
    expect(invokeMock).toHaveBeenLastCalledWith('connector_create', {
      input: {
        kind: 'github',
        name: 'GitHub work',
        config: { base_url: 'https://api.github.com' },
        secrets: { token: 'ghp_secret' },
        enabled: true,
        bot_ids: [],
      },
    });
    expect(created.config_json).toEqual({ base_url: 'https://api.github.com' });
    expect(created.configured_secrets).toEqual(['token']);

    invokeMock.mockResolvedValueOnce({
      id: 'conn-1',
      kind: 'github',
      name: 'GitHub org',
      config_json: { base_url: 'https://api.github.com' },
      enabled: false,
      bot_ids: ['bot-a'],
      created_at_ms: 1,
      updated_at_ms: 2,
    });
    const updated = await connectorUpdate('conn-1', { name: 'GitHub org', enabled: false });
    expect(invokeMock).toHaveBeenLastCalledWith('connector_update', {
      id: 'conn-1',
      patch: { name: 'GitHub org', enabled: false },
    });
    expect(updated.enabled).toBe(false);
    expect(updated.bot_ids).toEqual(['bot-a']);
  });

  it('deletes, sets secrets, tests and calls connectors by id', async () => {
    invokeMock.mockResolvedValueOnce(true);
    await expect(connectorDelete('conn-1')).resolves.toBe(true);
    expect(invokeMock).toHaveBeenLastCalledWith('connector_delete', { id: 'conn-1' });

    invokeMock.mockResolvedValueOnce({
      id: 'conn-1',
      kind: 'github',
      name: 'GitHub work',
      config_json: {},
      enabled: true,
      bot_ids: [],
      configured_secrets: ['token'],
      created_at_ms: 1,
      updated_at_ms: 3,
    });
    await connectorSetSecret('conn-1', 'token', 'ghp_new');
    expect(invokeMock).toHaveBeenLastCalledWith('connector_set_secret', {
      id: 'conn-1',
      field: 'token',
      value: 'ghp_new',
    });

    invokeMock.mockResolvedValueOnce({ ok: true, message: 'Connected', latency_ms: 42 });
    await expect(connectorTest('conn-1')).resolves.toEqual({
      ok: true,
      message: 'Connected',
      latency_ms: 42,
    });
    expect(invokeMock).toHaveBeenLastCalledWith('connector_test', { id: 'conn-1' });

    invokeMock.mockResolvedValueOnce({ ok: true, status: 200, data: { items: [] } });
    await connectorCall('conn-1', 'list_issues', { state: 'open' });
    expect(invokeMock).toHaveBeenLastCalledWith('connector_call', {
      id: 'conn-1',
      action: 'list_issues',
      params: { state: 'open' },
    });
  });

  it('lists the audit log with camelCase connectorId and limit', async () => {
    await expect(connectorAuditList('conn-1', 20)).resolves.toEqual([]);
    expect(invokeMock).toHaveBeenLastCalledWith('connector_audit_list', {
      connectorId: 'conn-1',
      limit: 20,
    });

    await connectorAuditList();
    expect(invokeMock).toHaveBeenLastCalledWith('connector_audit_list', {
      connectorId: undefined,
      limit: undefined,
    });
  });
});
