import { beforeEach, describe, expect, it, vi } from 'vitest';

/**
 * The Crew client is the only path from the UI to the backend, so its
 * contract is worth pinning: exact command names and argument shapes (Tauri
 * converts them to the Rust snake_case parameters), and every rejection
 * normalized to a typed `CrewError`.
 */

const invoke = vi.fn();
const listen = vi.fn();

vi.mock('../../../lib/transport', () => ({
  invoke: (...args: unknown[]) => invoke(...args),
  listen: (...args: unknown[]) => listen(...args),
}));

import * as client from '../client';
import { CrewError, toCrewError } from '../types';

beforeEach(() => {
  invoke.mockReset();
  listen.mockReset();
});

describe('crew client commands', () => {
  it('calls the exact Rust command names with the documented arguments', async () => {
    invoke.mockResolvedValue([]);
    await client.crewListAgents();
    expect(invoke).toHaveBeenLastCalledWith('crew_list_agents', undefined);

    invoke.mockResolvedValue({ base_url: 'http://x', has_token: true, configured: true });
    await client.crewSaveSettings('http://x', 'token-1');
    expect(invoke).toHaveBeenLastCalledWith('crew_save_settings', { baseUrl: 'http://x', token: 'token-1' });

    invoke.mockResolvedValue({ id: 't', task_id: 't', agent_id: 'a', linked: true, replayed: false });
    await client.crewSendTask('agent-1', { prompt: 'do it', kind: 'edit' });
    expect(invoke).toHaveBeenLastCalledWith('crew_send_task', {
      agentId: 'agent-1',
      draft: { prompt: 'do it', kind: 'edit' },
    });

    invoke.mockResolvedValue(true);
    await client.crewCancelTask('task-1');
    expect(invoke).toHaveBeenLastCalledWith('crew_cancel_task', { taskId: 'task-1' });

    invoke.mockResolvedValue({ trigger: null });
    await client.crewUpdateTrigger('trig-1', { enabled: false });
    expect(invoke).toHaveBeenLastCalledWith('crew_update_trigger', {
      id: 'trig-1',
      patch: { enabled: false },
    });

    await client.crewSubscribeEvents('agent-1');
    expect(invoke).toHaveBeenLastCalledWith('crew_subscribe_events', { agentId: 'agent-1' });
    await client.crewUnsubscribeEvents('agent-1');
    expect(invoke).toHaveBeenLastCalledWith('crew_unsubscribe_events', { agentId: 'agent-1' });
  });

  it('turns a serialized Rust CrewError into the typed class', async () => {
    invoke.mockRejectedValue({ kind: 'unauthorized', message: 'The HARU server rejected the token.' });
    const error = await client.crewListAgents().catch((cause: unknown) => cause);
    expect(error).toBeInstanceOf(CrewError);
    expect((error as CrewError).kind).toBe('unauthorized');
    expect((error as CrewError).needsConfiguration).toBe(true);
    expect((error as CrewError).retryable).toBe(false);
  });

  it('marks unreachable and 5xx server errors retryable', async () => {
    invoke.mockRejectedValueOnce({ kind: 'unreachable', message: 'Could not reach the HARU server.' });
    const unreachable = await client.crewCheck().catch((cause: unknown) => cause);
    expect((unreachable as CrewError).retryable).toBe(true);

    invoke.mockRejectedValueOnce({ kind: 'server', status: 503, code: 'http_503', message: 'busy' });
    const server = await client.crewCheck().catch((cause: unknown) => cause);
    expect((server as CrewError).retryable).toBe(true);

    invoke.mockRejectedValueOnce({ kind: 'server', status: 400, code: 'invalid', message: 'bad' });
    const bad = await client.crewCheck().catch((cause: unknown) => cause);
    expect((bad as CrewError).retryable).toBe(false);
  });
});

describe('toCrewError', () => {
  it('normalizes strings, Errors and unknown payloads', () => {
    expect(toCrewError('plain text').kind).toBe('unknown');
    expect(toCrewError('plain text').message).toBe('plain text');
    expect(toCrewError(new Error('boom')).message).toBe('boom');
    expect(toCrewError({ nope: true }).message).toMatch(/could not complete/i);
    const passThrough = new CrewError({ kind: 'not_found', message: 'gone' });
    expect(toCrewError(passThrough)).toBe(passThrough);
  });
});

describe('listenCrewEvents', () => {
  it('attaches both listeners and detaches both on unsubscribe', async () => {
    const offEvent = vi.fn();
    const offState = vi.fn();
    listen.mockResolvedValueOnce(offEvent).mockResolvedValueOnce(offState);

    const onEvent = vi.fn();
    const onState = vi.fn();
    const off = await client.listenCrewEvents({ onEvent, onStreamState: onState });

    expect(listen).toHaveBeenCalledWith('haru:crew-event', expect.any(Function));
    expect(listen).toHaveBeenCalledWith('haru:crew-stream-state', expect.any(Function));

    // Deliver a payload through the callback the client registered.
    const eventCallback = listen.mock.calls[0][1] as (payload: unknown) => void;
    eventCallback({ agent_id: 'a', event: { kind: 'status', message: 'hi', at_ms: 1 } });
    expect(onEvent).toHaveBeenCalledWith({ agent_id: 'a', event: { kind: 'status', message: 'hi', at_ms: 1 } });

    off();
    expect(offEvent).toHaveBeenCalledTimes(1);
    expect(offState).toHaveBeenCalledTimes(1);
  });

  it('detaches what already attached when a later listen fails', async () => {
    const offEvent = vi.fn();
    listen.mockResolvedValueOnce(offEvent).mockRejectedValueOnce(new Error('no event bus'));
    await expect(
      client.listenCrewEvents({ onEvent: vi.fn(), onStreamState: vi.fn() }),
    ).rejects.toBeInstanceOf(CrewError);
    expect(offEvent).toHaveBeenCalledTimes(1);
  });
});
