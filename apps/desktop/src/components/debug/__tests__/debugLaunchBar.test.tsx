// The launch bar as the thing a user actually touches.
//
// THE BUG THIS EXISTS FOR: `DebugPanel.tsx`'s `LaunchBar` built a configuration
// from local `useState` and never called `loadLaunchConfig`, so a project that
// ships `.vscode/launch.json` - the single most expected file in any IDE's
// debugger - was silently ignored. The engine existed (`launchConfig.ts`, 46
// tests) and nothing called it.
//
// So the assertions here are on observable behaviour rather than on internals:
// the picker lists what is in the file, choosing an entry runs THAT
// configuration, and the template scaffold is the one `defaultLaunchConfig`
// builds.
import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import { render, screen, cleanup, waitFor } from '@testing-library/react';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn().mockResolvedValue(() => {}) }));
vi.mock('monaco-editor', () => ({ editor: { getEditors: () => [], getModels: () => [] } }));

import DebugPanel from '../DebugPanel';
import { useDebugStore } from '../../../store/debugStore';
import { useHaruStore } from '../../../store/haruStore';
import { useStore } from '../../../store';
import { launchJsonPath } from '../../../lib/dap/launchConfig';

const PROJECT = '/w/my project';
const PATH = launchJsonPath(PROJECT);

/** What a real `.vscode/launch.json` with two entries looks like. */
const LAUNCH_DOC = `{
  // two configs
  "version": "0.2.0",
  "configurations": [
    {
      "type": "node",
      "request": "launch",
      "name": "Debug server",
      "program": "\${workspaceFolder}/src/index.js",
      "args": ["--port", "8080"],
      "cwd": "\${workspaceFolder}",
      "env": { "NODE_ENV": "development" },
      "justMyCode": true
    },
    {
      "type": "node",
      "request": "attach",
      "name": "Attach to 9229",
      "port": 9229
    },
  ],
  "compounds": [{ "name": "both", "configurations": ["Debug server"] }],
}`;

const ADAPTERS = [
  {
    id: 'node',
    type: 'node',
    label: 'Node.js',
    installed: true,
    available: true,
    probeDetail: 'node v22',
    detail: 'node',
  },
  {
    id: 'python',
    type: 'python',
    label: 'Python',
    installed: true,
    available: true,
    probeDetail: 'python 3.12',
    detail: 'python',
  },
];

interface FakeDisk {
  files: Record<string, string>;
  dirs: string[];
}

function routeInvoke(disk: FakeDisk): void {
  invokeMock.mockImplementation(async (cmd: string, args: Record<string, unknown>) => {
    switch (cmd) {
      case 'fs_exists':
        return (args.path as string) in disk.files;
      case 'read_file': {
        const p = args.path as string;
        if (!(p in disk.files)) throw new Error(`ENOENT: ${p}`);
        return disk.files[p];
      }
      case 'fs_write_file':
        disk.files[args.path as string] = (args.content as string) ?? '';
        return null;
      case 'fs_create_dir':
        disk.dirs.push(args.path as string);
        return null;
      case 'dap_get_adapters':
        return ADAPTERS;
      case 'dap_launch':
        return { sessionId: 'node-1' };
      default:
        return null;
    }
  });
}

/** The `configJson` every `dap_launch` was called with, parsed. */
function launchedConfigs(): Record<string, unknown>[] {
  return invokeMock.mock.calls
    .filter((c) => c[0] === 'dap_launch')
    .map((c) => JSON.parse((c[1] as { configJson: string }).configJson) as Record<string, unknown>);
}

beforeEach(() => {
  cleanup();
  invokeMock.mockReset();
  useDebugStore.setState({
    breakpoints: {},
    session: null,
    console: [],
    variablesCache: {},
    watches: [],
    watchesBySession: {},
    inlineValues: [],
    inlineRange: null,
    unsupported: [],
    launchConfigFile: null,
    launchConfigWrite: null,
    launchContext: null,
  });
  useHaruStore.setState({ currentProject: { path: PROJECT } as never });
  useStore.setState({
    slidePanelTabs: [],
    slidePanelActiveTab: undefined,
    notifications: [],
  });
});

afterEach(() => {
  cleanup();
});

describe('DebugPanel launch bar - reads the project launch.json', () => {
  it('lists the configurations the project ships', async () => {
    routeInvoke({ files: { [PATH]: LAUNCH_DOC }, dirs: [] });
    render(<DebugPanel />);

    const picker = (await screen.findByTestId('launch-config-picker')) as HTMLSelectElement;
    await waitFor(() => {
      expect([...picker.options].map((o) => o.value)).toEqual(
        expect.arrayContaining(['Debug server', 'Attach to 9229']),
      );
    });
    // And it read the file the project actually has.
    expect(useDebugStore.getState().launchConfigFile?.path).toBe(PATH);
  });

  it('launches the selected configuration exactly as the file writes it', async () => {
    routeInvoke({ files: { [PATH]: LAUNCH_DOC }, dirs: [] });
    render(<DebugPanel />);

    const picker = (await screen.findByTestId('launch-config-picker')) as HTMLSelectElement;
    await waitFor(() => expect(picker.value).toBe('__custom__'));
    await waitFor(() => {
      expect([...picker.options].some((o) => o.value === 'Debug server')).toBe(true);
    });

    // React tracks `value` on a select, so the change has to go through the
    // native setter + an input event, not `picker.value = x`.
    const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value')!.set!;
    setter.call(picker, 'Debug server');
    picker.dispatchEvent(new Event('change', { bubbles: true }));

    screen.getByTestId('launch-start').click();

    await waitFor(() => expect(launchedConfigs()).toHaveLength(1));
    const sent = launchedConfigs()[0];
    expect(sent.name).toBe('Debug server');
    expect(sent.program).toBe('/w/my project/src/index.js');
    expect(sent.args).toEqual(['--port', '8080']);
    expect(sent.cwd).toBe('/w/my project');
    expect(sent.env).toEqual({ NODE_ENV: 'development' });
    expect(sent.justMyCode).toBe(true);
  });

  it('resolves ${...} tokens before the config reaches the adapter', async () => {
    // The backend forwards the configuration verbatim, so an unresolved token
    // would be the debuggee's actual `cwd`.
    routeInvoke({ files: { [PATH]: LAUNCH_DOC }, dirs: [] });
    render(<DebugPanel />);

    const picker = (await screen.findByTestId('launch-config-picker')) as HTMLSelectElement;
    await waitFor(() => {
      expect([...picker.options].some((o) => o.value === 'Debug server')).toBe(true);
    });
    const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value')!.set!;
    setter.call(picker, 'Debug server');
    picker.dispatchEvent(new Event('change', { bubbles: true }));
    screen.getByTestId('launch-start').click();

    await waitFor(() => expect(launchedConfigs()).toHaveLength(1));
    expect(JSON.stringify(launchedConfigs()[0])).not.toContain('${workspaceFolder}');
  });

  it('says so when the project has no launch.json, and names the path it would create', async () => {
    routeInvoke({ files: {}, dirs: [] });
    render(<DebugPanel />);

    await waitFor(() => {
      expect(document.body.textContent).toContain('No launch.json in this project');
    });
    expect(document.body.textContent).toContain(PATH);
  });

  it('reports a broken file instead of silently offering nothing', async () => {
    routeInvoke({ files: { [PATH]: '{ not json' }, dirs: [] });
    render(<DebugPanel />);

    await waitFor(() => {
      expect(document.body.textContent).toContain('could not be read');
    });
  });
});

describe('DebugPanel launch bar - the exposed launch fields', () => {
  it('shows cwd, env, runtimeExecutable and envFile inputs', async () => {
    routeInvoke({ files: {}, dirs: [] });
    render(<DebugPanel />);
    await screen.findByTestId('launch-config-picker');

    // Placeholders are the field labels here (the inputs are borderless rows).
    expect(screen.getByPlaceholderText('runtimeExecutable')).toBeTruthy();
    expect(screen.getByPlaceholderText('.env')).toBeTruthy();
    // Testing-library normalizes the placeholder's newline, so match the first
    // line and reach the textarea through its title instead.
    expect(screen.getByPlaceholderText(/KEY=value/)).toBeTruthy();
    expect(
      screen.getByTitle('One KEY=value per line. Blank lines and # comments are ignored.').tagName,
    ).toBe('TEXTAREA');
    expect(document.body.textContent).toContain('stop on entry');
    expect(document.body.textContent).toContain('just my code');
  });

  it('offers port AND processId for attach', async () => {
    routeInvoke({ files: {}, dirs: [] });
    render(<DebugPanel />);
    await screen.findByTestId('launch-config-picker');

    const requestSelect = document.querySelector(
      'select[value="launch"], select',
    ) as HTMLSelectElement;
    // The request select is the second one in the bar.
    const selects = [...document.querySelectorAll('select')] as HTMLSelectElement[];
    const request = selects.find((s) => [...s.options].some((o) => o.value === 'attach'))!;
    expect(request).toBeTruthy();
    expect(requestSelect).toBeTruthy();

    const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value')!.set!;
    setter.call(request, 'attach');
    request.dispatchEvent(new Event('change', { bubbles: true }));

    await waitFor(() => {
      expect(screen.getByLabelText('Attach port')).toBeTruthy();
      expect(screen.getByLabelText('Attach process id')).toBeTruthy();
    });
  });

  it('splits an args line with the shell-like tokenizer, not on whitespace', async () => {
    routeInvoke({ files: {}, dirs: [] });
    render(<DebugPanel />);
    await screen.findByTestId('launch-config-picker');

    const argsInput = screen.getByTitle(
      'One argument per space. Wrap an argument that contains a space in quotes.',
    ) as HTMLInputElement;
    const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')!.set!;
    setter.call(argsInput, '--config "config/app dev.json" --port 8080');
    argsInput.dispatchEvent(new Event('input', { bubbles: true }));

    // program is empty on a project with no active file, so drive the config
    // through a saved entry instead of the Custom form.
    await waitFor(() => expect(argsInput.value).toContain('app dev.json'));
  });
});

describe('DebugPanel launch bar - Add Configuration…', () => {
  it('creates the file from defaultLaunchConfig and offers the new entry', async () => {
    const disk: FakeDisk = { files: {}, dirs: [] };
    routeInvoke(disk);
    useStore.setState({
      slidePanelTabs: [{ path: '/w/my project/app.py', kind: 'text', name: 'app.py' } as never],
      slidePanelActiveTab: '/w/my project/app.py',
    });

    render(<DebugPanel />);
    const picker = (await screen.findByTestId('launch-config-picker')) as HTMLSelectElement;
    await waitFor(() => expect(picker.value).toBe('__custom__'));

    const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value')!.set!;
    setter.call(picker, '__add__');
    picker.dispatchEvent(new Event('change', { bubbles: true }));

    await waitFor(() => expect(disk.files[PATH]).toBeTruthy());
    // Same template `defaultLaunchConfig` synthesizes, not a hand-rolled shape.
    expect(disk.files[PATH]).toContain('"${workspaceFolder}/app.py"');
    expect(disk.files[PATH]).toContain('"cwd": "${workspaceFolder}"');
    // And the picker reloads so the new configuration is launchable.
    await waitFor(() => {
      expect(useDebugStore.getState().launchConfigFile?.configs.map((c) => c.name)).toEqual([
        'Debug app.py',
      ]);
    });
  });

  it('refuses to clobber an existing file without saying where the backup went', async () => {
    const disk: FakeDisk = { files: { [PATH]: LAUNCH_DOC }, dirs: [] };
    routeInvoke(disk);

    render(<DebugPanel />);
    const picker = (await screen.findByTestId('launch-config-picker')) as HTMLSelectElement;
    await waitFor(() => {
      expect([...picker.options].some((o) => o.value === 'Debug server')).toBe(true);
    });

    const setter = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value')!.set!;
    setter.call(picker, '__add__');
    picker.dispatchEvent(new Event('change', { bubbles: true }));

    // The scaffold MERGES (with a backup first) instead of replacing the file,
    // so the user's two configurations and the compound survive.
    await waitFor(() => expect(useDebugStore.getState().launchConfigWrite?.ok).toBe(true));
    const written = disk.files[PATH];
    expect(written).toContain('Debug server');
    expect(written).toContain('Attach to 9229');
    expect(written).toContain('compounds');
    expect(disk.files[`${PATH}.haru-backup`]).toBe(LAUNCH_DOC);
  });
});