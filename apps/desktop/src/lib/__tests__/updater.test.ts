/**
 * Auto-update client contract.
 *
 * The regression this file exists to prevent is the one the previous updater
 * shipped: a frontend that calls Tauri commands which nothing on the Rust side
 * registers, guarded by a `.catch()` that turns "the feature is dead" into
 * "there is no update". The last test therefore reads `backend/src/lib.rs` and
 * fails if any command name drifts out of `generate_handler![]`.
 *
 * `vi.stubEnv('DEV', false)` simulates a release build; Vitest runs with
 * `import.meta.env.DEV === true`, which is the branch the dev guard owns.
 */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
// @ts-expect-error - @types/node is not installed; vitest runs in node so fs/path are available at runtime
import { readFileSync, existsSync } from 'node:fs';
// @ts-expect-error - as above
import { resolve, dirname } from 'node:path';

declare const process: { cwd(): string };

const { invokeMock, listenMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
  listenMock: vi.fn(),
}));

vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));
vi.mock('@tauri-apps/api/event', () => ({ listen: listenMock }));

/** Walk up from the runner's cwd until the Tauri app crate root is found. */
function backendFile(...parts: string[]): string {
  let dir = process.cwd();
  for (let i = 0; i < 8; i++) {
    const candidate = resolve(dir, 'apps', 'desktop', 'src-tauri', ...parts);
    if (existsSync(candidate)) return candidate;
    const parent = dirname(dir);
    if (parent === dir) break;
    dir = parent;
  }
  throw new Error('apps/desktop/src-tauri/' + parts.join('/') + ' not found from ' + process.cwd());
}

// The Rust invoke handler, read as text so this test can fail if a command name
// drifts out of `generate_handler![]`.
const LIB_RS = readFileSync(backendFile('src', 'lib.rs'), 'utf8');

const { checkForUpdates, installUpdate, updaterStatus, UPDATE_PROGRESS_EVENT } = await import('../updater');

const CONFIGURED = {
  configured: true,
  reason: null,
  currentVersion: '0.1.0',
  endpoint: 'https://github.com/Aethlon/Aleph/releases/latest/download/latest.json',
};

const UNCONFIGURED = {
  configured: false,
  reason: 'this build carries no updater public key',
  currentVersion: '0.1.0',
  endpoint: null,
};

const UPDATE = {
  version: '0.2.0',
  currentVersion: '0.1.0',
  notes: 'Fixes.',
  date: '2026-01-02T03:04:05Z',
  target: 'windows-x86_64',
  downloadUrl: 'https://github.com/Aethlon/Aleph/releases/download/v0.2.0/haru.zip',
  forceUpdate: false,
};

const commandNames = () => invokeMock.mock.calls.map((call) => call[0]);

beforeEach(() => {
  invokeMock.mockReset();
  listenMock.mockReset();
  listenMock.mockResolvedValue(() => {});
});

afterEach(() => {
  vi.unstubAllEnvs();
});

describe('a dev build', () => {
  it('reports "not configured" without touching the backend', async () => {
    const status = await updaterStatus();
    expect(status.configured).toBe(false);
    expect(status.reason).toMatch(/dev build/i);
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it('refuses to check rather than surfacing a signature failure', async () => {
    const result = await checkForUpdates();
    expect(result).toEqual({ configured: false, reason: expect.any(String), update: null });
    expect(commandNames()).toEqual([]);
  });

  it('refuses to install', async () => {
    await expect(installUpdate()).rejects.toThrow(/dev build/i);
    expect(commandNames()).toEqual([]);
  });
});

describe('a release build', () => {
  beforeEach(() => {
    vi.stubEnv('DEV', false);
  });

  it('does not call the check command when the build has no public key', async () => {
    invokeMock.mockResolvedValueOnce(UNCONFIGURED);

    const result = await checkForUpdates();

    expect(result).toEqual({ configured: false, reason: UNCONFIGURED.reason, update: null });
    expect(commandNames()).toEqual(['haru_updater_status']);
  });

  it('reports an up-to-date build as configured with no update', async () => {
    invokeMock.mockResolvedValueOnce(CONFIGURED).mockResolvedValueOnce(null);

    const result = await checkForUpdates();

    expect(result).toEqual({ configured: true, update: null });
    expect(commandNames()).toEqual(['haru_updater_status', 'haru_check_for_update']);
  });

  it('passes the pending update through untouched', async () => {
    invokeMock.mockResolvedValueOnce(CONFIGURED).mockResolvedValueOnce(UPDATE);

    const result = await checkForUpdates();

    expect(result).toEqual({ configured: true, update: UPDATE });
  });

  it('turns a failed status call into a readable reason, not a thrown error', async () => {
    invokeMock.mockRejectedValueOnce(new Error('ipc dead'));

    const result = await checkForUpdates();

    if (result.configured) throw new Error('expected an unconfigured build');
    expect(result.reason).toMatch(/ipc dead/);
  });

  it('installs then relaunches, unsubscribing the progress listener', async () => {
    const unlisten = vi.fn();
    listenMock.mockResolvedValue(unlisten);
    const seen: number[] = [];

    await installUpdate((p) => seen.push(p.downloaded));

    expect(listenMock).toHaveBeenCalledWith(UPDATE_PROGRESS_EVENT, expect.any(Function));
    expect(commandNames()).toEqual(['haru_install_update', 'haru_relaunch']);
    expect(unlisten).toHaveBeenCalledTimes(1);
    expect(seen).toEqual([]);
  });

  it('forwards progress payloads from the event callback', async () => {
    listenMock.mockResolvedValue(() => {});
    const seen: Array<number | null> = [];

    await installUpdate((p) => seen.push(p.total));

    const handler = listenMock.mock.calls[0][1] as (event: { payload: { downloaded: number; total: number | null } }) => void;
    handler({ payload: { downloaded: 512, total: 1024 } });
    handler({ payload: { downloaded: 1024, total: 1024 } });

    expect(seen).toEqual([1024, 1024]);
  });

  it('does not relaunch when the install itself fails', async () => {
    invokeMock.mockRejectedValueOnce(new Error('signature verification failed'));

    await expect(installUpdate()).rejects.toThrow(/signature verification failed/);
    expect(commandNames()).toEqual(['haru_install_update']);
  });
});

describe('the command surface', () => {
  const REGISTERED = [
    'haru_updater_status',
    'haru_check_for_update',
    'haru_install_update',
    'haru_relaunch',
  ];

  it('is fully registered in backend/src/lib.rs', () => {
    expect(LIB_RS, 'backend/src/lib.rs was not loaded by the glob').toBeTruthy();
    for (const name of REGISTERED) {
      expect(LIB_RS, `${name} is not registered in the Rust invoke handler`).toContain(`updater::${name}`);
    }
  });

  it('is the only updater command surface in lib.rs', () => {
    const registered = [...LIB_RS.matchAll(/updater::(haru_\w+)/g)].map((m) => m[1]);
    expect([...new Set(registered)].sort()).toEqual([...REGISTERED].sort());
  });
});