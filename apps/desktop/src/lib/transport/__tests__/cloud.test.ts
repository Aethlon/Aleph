import { afterEach, describe, expect, it, vi } from 'vitest';
import { createCloudTransport } from '../cloud';
import { TransportCapabilityError } from '../types';

type Internals = { invoke: ReturnType<typeof vi.fn> };

function installInternals(invoke = vi.fn().mockResolvedValue(null)): Internals {
  (window as unknown as { __TAURI_INTERNALS__?: Internals }).__TAURI_INTERNALS__ = { invoke };
  return { invoke };
}

afterEach(() => {
  delete (window as unknown as { __TAURI_INTERNALS__?: Internals }).__TAURI_INTERNALS__;
});

describe('cloud transport automation allowlist', () => {
  it('forwards only the allowlisted automation commands to the native bridge', async () => {
    const { invoke } = installInternals();
    const transport = createCloudTransport();

    await transport.invoke('automation_list');
    await transport.invoke('automation_create', {
      input: {
        name: 'Daily triage',
        prompt: 'Check the queue',
        bot_id: 'bot-1',
        interval_minutes: 60,
        enabled: true,
      },
    });
    await transport.invoke('automation_update', {
      automationId: 'automation-1',
      input: { enabled: false },
    });
    await transport.invoke('automation_run', {
      automationId: 'automation-1',
      requestId: '0f2c4f8e-6a7b-4b0e-9d4f-2f4b3c5d6e7f',
    });
    await transport.invoke('automation_delete', { automationId: 'automation-1' });
    await transport.invoke('bot_list');

    expect(invoke).toHaveBeenCalledTimes(6);
    expect(invoke.mock.calls.map((call) => call[0])).toEqual([
      'aleph_cloud_request',
      'aleph_cloud_request',
      'aleph_cloud_request',
      'aleph_cloud_request',
      'aleph_cloud_request',
      'aleph_cloud_request',
    ]);
    expect(invoke.mock.calls.map((call) => (call[1] as { command: string }).command)).toEqual([
      'automation_list',
      'automation_create',
      'automation_update',
      'automation_run',
      'automation_delete',
      'bot_list',
    ]);
    expect(invoke.mock.calls[1][1]).toEqual({
      command: 'automation_create',
      args: {
        input: {
          name: 'Daily triage',
          prompt: 'Check the queue',
          bot_id: 'bot-1',
          interval_minutes: 60,
          enabled: true,
        },
      },
    });
    expect(invoke.mock.calls[3][1]).toEqual({
      command: 'automation_run',
      args: {
        automationId: 'automation-1',
        requestId: '0f2c4f8e-6a7b-4b0e-9d4f-2f4b3c5d6e7f',
      },
    });
    expect(invoke.mock.calls[4][1]).toEqual({
      command: 'automation_delete',
      args: {
        automationId: 'automation-1',
      },
    });
  });

  it('rejects automation commands outside the closed allowlist', async () => {
    const { invoke } = installInternals();
    const transport = createCloudTransport();

    await expect(transport.invoke('automation_get', { id: 'automation-1' })).rejects.toBeInstanceOf(
      TransportCapabilityError,
    );
    await expect(
      transport.invoke('automation_delete_all', { id: 'automation-1' }),
    ).rejects.toBeInstanceOf(TransportCapabilityError);
    expect(invoke).not.toHaveBeenCalled();
  });
});
