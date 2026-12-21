// The one kill path.
//
// `TaskInfo.id` is a PTY id, a job id or a chat `msg_id` depending on the kind,
// and the key that carries it is a string. Parsing that string wrongly is the
// difference between a Stop button that works and one that reports success and
// changes nothing - so the mapping is asserted per kind, including the refusals.
import { describe, it, expect, beforeEach, vi } from 'vitest';

const h = vi.hoisted(() => ({ invoke: vi.fn().mockResolvedValue(null) }));

vi.mock('@tauri-apps/api/core', () => ({ invoke: h.invoke }));

import { killTaskByKey } from '../taskManager';

beforeEach(() => {
  h.invoke.mockClear();
  h.invoke.mockResolvedValue(null);
});

describe('killTaskByKey', () => {
  it('kills a terminal with terminal_kill and its PTY id', async () => {
    await killTaskByKey('terminal:pty-7');
    expect(h.invoke).toHaveBeenCalledWith('terminal_kill', { id: 'pty-7' });
  });

  it('cancels a job by its job id', async () => {
    await killTaskByKey('job:job-3');
    expect(h.invoke).toHaveBeenCalledWith('background_cancel', { id: 'job-3' });
  });

  it('cancels a chat background command by its numeric msg_id, and passes the dir', async () => {
    await killTaskByKey('command:91', 'C:/dev/haru');
    expect(h.invoke).toHaveBeenCalledWith('kill_background_command', { msgId: 91, dir: 'C:/dev/haru' });
  });

  it('passes a null dir when there is no project, which the backend treats as optional', async () => {
    await killTaskByKey('command:91');
    expect(h.invoke).toHaveBeenCalledWith('kill_background_command', { msgId: 91, dir: null });
  });

  it('refuses a chat command whose handle is not a number', async () => {
    // The backend takes an i64; "abc" would be coerced to 0 and cancel some
    // OTHER command's row. Refusing loudly is the only safe answer.
    await expect(killTaskByKey('command:abc')).rejects.toThrow(/numeric handle/);
    expect(h.invoke).not.toHaveBeenCalled();
  });

  it('refuses an empty terminal handle rather than calling the backend with ""', async () => {
    await expect(killTaskByKey('terminal:')).rejects.toThrow(/terminal handle/);
    expect(h.invoke).not.toHaveBeenCalled();
  });

  it('refuses a key of an unknown kind', async () => {
    await expect(killTaskByKey('widget:1')).rejects.toThrow(/Unknown task kind/);
    await expect(killTaskByKey('')).rejects.toThrow(/Unknown task kind/);
    expect(h.invoke).not.toHaveBeenCalled();
  });

  it('propagates a backend refusal instead of swallowing it', async () => {
    // A task that says "running" after you pressed Stop is worse than no button.
    h.invoke.mockRejectedValueOnce(new Error('no such process'));
    await expect(killTaskByKey('terminal:gone')).rejects.toThrow('no such process');
  });
});
