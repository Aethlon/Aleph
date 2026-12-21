import { expect, test, type Page } from '@playwright/test';

// Providers is being redesigned in a parallel agent-owned change; its own test
// owns that surface. Every other Settings section is swept here, including the
// six chunks that previously imported the IDE entry.
const TABS = [
  'General',
  'Appearance',
  'Editor',
  'Keyboard',
  'Agent',
  'Skills',
  'MCP',
  'Project Settings',
  'Source Control',
  'LSP & Language Servers',
  'Servers',
  'Secrets',
  'Storage',
  'Remote',
  'Diagnostics',
];

const PROJECT = {
  id: 'p-e2e',
  name: 'E2E Project',
  path: 'C:/haru-e2e-project',
  added_at: 1,
  last_opened_at: 1,
  trusted: true,
};

const DISPOSABLE_FILES: Record<string, string> = {
  [`${PROJECT.path}/README.md`]:
    '# Disposable project\n\nThis file is served by the mock Tauri backend.\n\n' +
    'It exists so the IDE can open a real tab, show Monaco and render a file tree\n' +
    'without touching a user project or a real filesystem.\n',
  [`${PROJECT.path}/src/app.ts`]: [
    "import { createRun, type RunOptions } from './lib/runtime';",
    '',
    'export const answer = 42;',
    '',
    'const options: RunOptions = {',
    "  model: 'deepseek-v3',",
    '  temperature: 0.2,',
    "  tools: ['read_file', 'run_command'],",
    '};',
    '',
    'export async function main() {',
    '  const run = await createRun(options);',
    '  console.log(`started ${run.id}`);',
    '  return run;',
    '}',
    '',
  ].join('\n'),
  [`${PROJECT.path}/src/lib/runtime.ts`]: [
    'export interface RunOptions {',
    '  model: string;',
    '  temperature: number;',
    '  tools?: string[];',
    '}',
    '',
    'export interface Run {',
    '  id: string;',
    '  model: string;',
    '  startedAt: number;',
    '}',
    '',
    'export async function createRun(options: RunOptions): Promise<Run> {',
    '  return {',
    '    id: crypto.randomUUID(),',
    '    model: options.model,',
    '    startedAt: Date.now(),',
    '  };',
    '}',
    '',
  ].join('\n'),
};

const FAKE_SESSIONS = [
  {
    session_id: 's-home-1',
    thread_id: 't-home-1',
    dir: PROJECT.path,
    status: 'done',
    mode: 'work',
    prompt: 'Audit the Home layout',
    turns_used: 2,
    started_at_ms: Date.now() - 60_000,
    current_stage: 'done',
  },
  {
    session_id: 's-home-2',
    thread_id: 't-home-2',
    dir: PROJECT.path,
    status: 'done',
    mode: 'work',
    prompt: 'Make the IDE rail borderless',
    turns_used: 1,
    started_at_ms: Date.now() - 3_600_000,
    current_stage: 'done',
  },
];

interface FakeProjectOptions {
  /** Absolute file path → text content, enough for the explorer + Monaco. */
  files?: Record<string, string>;
  /** Open this project through the same boot handoff the IDE window uses. */
  pendingProject?: { dir: string } | null;
  /** Session rows returned by `harness_list_sessions` for Home fixtures. */
  sessions?: Record<string, unknown>[];
  /** Window labels that already exist besides this webview's own label. */
  existingWindows?: string[];
}

async function installFakeTauri(
  page: Page,
  projects: typeof PROJECT[],
  options: FakeProjectOptions = {},
): Promise<void> {
  await page.addInitScript(({ projectList, files, pendingProject, sessions, existingWindows }) => {
    let nextId = 1;
    const callbacks = new Map<number, unknown>();
    const eventHandlers = new Map<string, Set<number>>();
    const currentWindowLabel = /agent\.html$/i.test(window.location.pathname) ? 'agent' : 'main';
    // One registry per webview: the mocked Tauri runtime knows which windows
    // exist, so a second switch raises the existing one instead of creating a
    // duplicate. Created windows join it, like the real backend's list.
    const existingWindowLabels = new Set<string>([currentWindowLabel, ...existingWindows]);
    const createdWindowLabels: string[] = [];
    const focusedWindowLabels: string[] = [];
    const emittedEvents: { event: string; target: string | null }[] = [];
    const arrays = new Set([
      'provider_list',
      'permission_list_rules',
      'permission_pending_approvals',
      'list_skills_cmd',
      'mcp_list_details_cmd',
      'mcp_list_tools_cmd',
      'scm_list_provider_connections',
      'scm_list_authorized_roots',
      'scm_detect_ssh_keys',
      'remote_server_list',
      'remote_forward_list',
      'remote_pair_list',
      'lsp_list_servers',
      'lsp_install_recipes',
      'lsp_managed_catalog',
      'get_recent_logs',
      'get_frontend_errors',
      'harness_list_sessions',
      'harness_list_queue',
      'harness_thread_runs',
      'harness_list_sessions_for_cleanup',
    ]);
    const objects: Record<string, unknown> = {
      get_config: {},
      agent_instructions_get: { main: '', subagents: {} },
      get_index_ignore: { path: '', content: '', exists: false },
      // The real command resolves a string ('Idle' | 'Active' | ...). Returning
      // the default [] here made refreshIndexingStatus store a fresh array each
      // poll, which re-ran the poller effect forever (mock-only hang).
      get_indexing_status: 'Idle',
      get_indexing_status_detail: { cached_files: 0, queued_files: 0, active_file: null },
      get_log_file_path: { file: '', dir: '' },
      extensions_list: { root: '', extensions: [], installed: 0, broken: 0, state_error: null },
      extensions_contributions: {
        languages: [],
        lsp_servers: [],
        commands: [],
        snippets: [],
        keybindings: [],
      },
      remote_server_status: { running: false, port: null, lan: false, url: null },
      remote_ssh_config_discover: {
        ssh_dir_present: false,
        config_path: null,
        hosts: [],
        skipped_patterns: 0,
        included_files: 0,
        notes: [],
      },
      storage_report: {
        total_bytes: 0,
        entries: [],
        log_path: '',
        app_data_path: '',
        measured_at_ms: Date.now(),
        from_cache: false,
      },
      world_get_state: { sessions: [], dags: [] },
      lsp_support_manifest: null,
      lsp_runtime_info: { nodeVersion: '', nodePath: '', npmVersion: '' },
    };

    const normalize = (path: string) => path.replace(/\\/g, '/').replace(/\/+$/, '');
    const filePaths = Object.keys(files).map(normalize);
    let liveSessions = sessions.slice();

    const buildNodes = (dir: string, expanded: string[]) => {
      const root = normalize(dir);
      const prefix = `${root}/`;
      const expandedSet = new Set(expanded.map(normalize));
      const byName = new Map<string, { name: string; absolute_path: string; is_dir: boolean; children?: unknown[] }>();
      for (const path of filePaths) {
        if (!path.startsWith(prefix)) continue;
        const rest = path.slice(prefix.length);
        if (!rest) continue;
        const slash = rest.indexOf('/');
        const name = slash === -1 ? rest : rest.slice(0, slash);
        if (!name) continue;
        const absolute = `${prefix}${name}`;
        if (!byName.has(name)) {
          byName.set(name, {
            name,
            absolute_path: absolute,
            is_dir: slash !== -1,
            ...(slash !== -1 ? { children: [] } : {}),
          });
        }
      }
      const nodes = [...byName.values()];
      for (const node of nodes) {
        if (node.is_dir && expandedSet.has(normalize(node.absolute_path))) {
          node.children = buildNodes(node.absolute_path, expanded);
        }
      }
      return nodes;
    };

    const invoke = async (cmd: string, args?: Record<string, unknown>) => {
      if (cmd === 'plugin:event|listen') {
        const event = String(args?.event ?? '');
        const handler = Number(args?.handler ?? 0);
        if (event && handler) {
          const set = eventHandlers.get(event) ?? new Set<number>();
          set.add(handler);
          eventHandlers.set(event, set);
        }
        return args?.handler ?? 1;
      }
      if (cmd.includes('create_webview_window') || cmd === 'plugin:window|create') {
        const label = String(
          (args?.options as { label?: string } | undefined)?.label ?? '',
        );
        if (label) {
          existingWindowLabels.add(label);
          createdWindowLabels.push(label);
        }
        (window as unknown as Record<string, number>).__haruCreatedWindows =
          ((window as unknown as Record<string, number>).__haruCreatedWindows ?? 0) + 1;
        return {};
      }
      if (cmd === 'plugin:window|get_all_windows') return [...existingWindowLabels];
      if (cmd === 'plugin:window|is_minimized') return false;
      if (cmd === 'plugin:window|is_visible') return true;
      if (cmd === 'plugin:window|set_focus') {
        focusedWindowLabels.push(String(args?.label ?? ''));
        return null;
      }
      if (cmd === 'plugin:window|unminimize' || cmd === 'plugin:window|show') return null;
      if (cmd === 'plugin:event|emit_to') {
        const target = args?.target as { label?: string } | undefined;
        emittedEvents.push({
          event: String(args?.event ?? ''),
          target: target?.label ?? null,
        });
        return null;
      }
      if (cmd === 'plugin:event|unlisten') {
        const event = String(args?.event ?? '');
        const handler = Number(args?.handler ?? 0);
        eventHandlers.get(event)?.delete(handler);
        return null;
      }
      if (cmd === 'terminal_create') {
        const id = String(args?.id ?? 'fixture-pty');
        (window as unknown as Record<string, unknown>).__haruLastPty = id;
        (window as unknown as Record<string, number>).__haruTerminalCreates =
          ((window as unknown as Record<string, number>).__haruTerminalCreates ?? 0) + 1;
        return id;
      }
      if (cmd === 'list_projects') return projectList;
      if (cmd === 'list_directory') {
        const path = String(args?.path ?? '');
        const expanded = Array.isArray(args?.expanded) ? args.expanded.map(String) : [];
        return { epoch: 1, nodes: buildNodes(path, expanded) };
      }
      if (cmd === 'read_file') return files[String(args?.path ?? '')] ?? '';
      if (cmd === 'viewer_kind') {
        const path = String(args?.path ?? '');
        return { kind: Object.prototype.hasOwnProperty.call(files, path) ? 'text' : 'directory' };
      }
      if (cmd === 'agent_find_files') {
        const root = normalize(String(args?.sandboxRoot ?? projectList[0]?.path ?? ''));
        return {
          files: filePaths.map((path) => path.slice(root.length + 1)),
        };
      }
      if (cmd === 'harness_list_sessions') return liveSessions;
      if (cmd === 'harness_start_task') {
        (window as unknown as Record<string, number>).__haruStartTaskCalls =
          ((window as unknown as Record<string, number>).__haruStartTaskCalls ?? 0) + 1;
        return 'sess-surface-send';
      }
      if (cmd in objects) return objects[cmd];
      if (arrays.has(cmd)) return [];
      return [];
    };

    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {
      invoke,
      transformCallback: (cb: unknown) => {
        const id = nextId++;
        callbacks.set(id, cb);
        return id;
      },
      unregisterCallback: (id: number) => callbacks.delete(id),
      callbacks,
      metadata: {
        currentWindow: {
          label: currentWindowLabel,
        },
      },
      convertFileSrc: (path: string) => path,
    };
    (window as unknown as Record<string, number>).__haruCreatedWindows = 0;
    (window as unknown as Record<string, unknown>).__haruCreatedWindowLabels = createdWindowLabels;
    (window as unknown as Record<string, unknown>).__haruFocusedWindows = focusedWindowLabels;
    (window as unknown as Record<string, unknown>).__haruEmittedEvents = emittedEvents;
    (window as unknown as Record<string, unknown>).__TAURI_EVENT_PLUGIN_INTERNALS__ = {
      unregisterListener: () => {},
    };
    (window as unknown as Record<string, unknown>).__haruEmit = (event: string, payload: unknown) => {
      for (const handler of eventHandlers.get(event) ?? []) {
        const callback = callbacks.get(handler);
        if (typeof callback === 'function') {
          (callback as (value: unknown) => void)({ event, id: handler, payload });
        }
      }
    };
    (window as unknown as Record<string, unknown>).__haruAddSession = (row: unknown) => {
      liveSessions = [...liveSessions, row];
    };

    localStorage.setItem('haru:first-run-provider:v1', JSON.stringify({ outcome: 'skipped', at: 1 }));
    localStorage.setItem('haru-storage', JSON.stringify({
      state: {
        profile: {
          displayName: 'E2E',
          avatarColor: '#10b981',
          hasOnboarded: true,
          plan: 'free',
          aiQuotaUsed: 0,
        },
      },
      version: 10,
    }));
    if (pendingProject?.dir) {
      localStorage.setItem('haru:pending-open-project', JSON.stringify(pendingProject));
    }
  }, {
    projectList: projects,
    files: options.files ?? {},
    pendingProject: options.pendingProject ?? null,
    sessions: options.sessions ?? [],
    existingWindows: options.existingWindows ?? [],
  });
}

interface WindowMockState {
  created: string[];
  createdCount: number;
  focused: string[];
  emitted: { event: string; target: string | null }[];
}

/** Window/create/focus calls the mocked Tauri runtime saw in this webview. */
async function windowMockState(page: Page): Promise<WindowMockState> {
  return page.evaluate(() => {
    const w = window as unknown as {
      __haruCreatedWindowLabels?: string[];
      __haruCreatedWindows?: number;
      __haruFocusedWindows?: string[];
      __haruEmittedEvents?: { event: string; target: string | null }[];
    };
    return {
      created: w.__haruCreatedWindowLabels ?? [],
      createdCount: w.__haruCreatedWindows ?? 0,
      focused: w.__haruFocusedWindows ?? [],
      emitted: w.__haruEmittedEvents ?? [],
    };
  });
}

/** The shared cross-window thread intent persisted by `threadSelection`. */
async function threadSelection(page: Page): Promise<Record<string, string | null> | null> {
  return page.evaluate(() => {
    const raw = localStorage.getItem('haru-thread-selection');
    if (!raw) return null;
    try {
      const parsed = JSON.parse(raw) as {
        state?: { byProject?: Record<string, string | null> };
      };
      return parsed.state?.byProject ?? null;
    } catch {
      return null;
    }
  });
}

async function sweepSettings(page: Page, contextLabel: string): Promise<void> {
  const pageErrors: string[] = [];
  const consoleErrors: string[] = [];
  page.on('pageerror', (error) => pageErrors.push(String(error)));
  page.on('console', (message) => {
    if (message.type() === 'error') consoleErrors.push(message.text());
  });

  const settingsNav = page.locator('.haru-settings-nav');

  for (const tab of TABS) {
    await settingsNav.getByRole('button', { name: tab, exact: true }).click();
    await page.waitForFunction(() => {
      const detail = document.querySelector('.haru-settings-detail-inner');
      return Boolean(detail?.textContent?.trim() || document.querySelector('.haru-settings-tab-error'));
    }, null, { timeout: 15_000 });
    const boundary = await page.locator('.haru-settings-tab-error').allTextContents();
    expect(boundary, `${contextLabel}: ${tab} hit the Settings error boundary`).toEqual([]);

    if (tab === 'Appearance') {
      await page.getByRole('button', { name: /Dark theme:/ }).click();
      await expect(page.locator('.haru-theme-picker__list')).toBeVisible();
      await page.keyboard.press('Escape');
      await expect(page.locator('.haru-theme-picker__list')).toHaveCount(0);
      await expect(page.locator('.haru-settings-screen')).toBeVisible();
    }

    if (tab === 'Servers') {
      await page.getByRole('button', { name: 'New server', exact: true }).click();
      await expect(page.locator('.haru-server-modal')).toBeVisible();
      await page.locator('.haru-server-modal .haru-server-modal__close').click();
      await expect(page.locator('.haru-server-modal')).toHaveCount(0);
    }
  }

  expect(pageErrors, `${contextLabel}: page errors while entering Settings tabs`).toEqual([]);
  const relevant = consoleErrors.filter((line) => !line.includes('Failed to load resource'));
  expect(relevant, `${contextLabel}: console errors while entering Settings tabs`).toEqual([]);
}

test('ADE boots as its own agent window with no in-document IDE surface', async ({ page }) => {
  await installFakeTauri(page, [PROJECT]);
  await page.goto('/agent.html');
  await expect(page.locator('#agent-root')).not.toBeEmpty({ timeout: 30_000 });

  await expect(page.locator('.haru-agent-chrome')).toBeVisible();
  await expect(page.locator('.haw-rail')).toBeVisible();

  // The ADE is a standalone document: the IDE entry never mounts beside it.
  expect(await page.evaluate(() => window.location.pathname.endsWith('/agent.html'))).toBe(true);
  expect(
    await page.evaluate(() => Boolean(document.getElementById('agent-root')) && !document.getElementById('root')),
  ).toBe(true);
  await expect(page.locator('.haru-surface-pane')).toHaveCount(0);
  await expect(page.getByRole('group', { name: 'Switch window' })).toHaveCount(0);

  // The mocked Tauri runtime reports this webview as the agent window.
  expect(
    await page.evaluate(
      () =>
        (window as unknown as {
          __TAURI_INTERNALS__?: { metadata?: { currentWindow?: { label?: string } } };
        }).__TAURI_INTERNALS__?.metadata?.currentWindow?.label,
    ),
  ).toBe('agent');

  // Booting the ADE must not create another window.
  expect((await windowMockState(page)).createdCount).toBe(0);
});

test('IDE hub exposes the labelled agent counterpart and launches it', async ({ page }) => {
  await installFakeTauri(page, [PROJECT]);
  await page.goto('/');
  await expect(page.locator('#root')).not.toBeEmpty({ timeout: 30_000 });

  const windows = page.getByRole('group', { name: 'Switch window' });
  await expect(windows.getByTitle('Current window: IDE')).toBeVisible();
  await expect(windows.getByRole('button', { name: 'Switch to the agent window' })).toBeVisible();
  await expect(windows.getByTitle('Current window: Agent')).toHaveCount(0);

  // The switch goes through the Tauri window launcher; it never flips a
  // surface inside this document.
  await windows.getByRole('button', { name: 'Switch to the agent window' }).click();
  await expect.poll(async () => (await windowMockState(page)).created).toEqual(['agent']);
  expect(new URL(page.url()).pathname).toBe('/');
  await expect(page.locator('#agent-root')).toHaveCount(0);

  // The window now exists, so the next switch raises and focuses it instead
  // of creating a duplicate.
  const afterLaunch = await windowMockState(page);
  await windows.getByRole('button', { name: 'Switch to the agent window' }).click();
  await expect
    .poll(async () => (await windowMockState(page)).focused.length)
    .toBe(afterLaunch.focused.length + 1);
  expect((await windowMockState(page)).createdCount).toBe(1);
});

test('IDE opens a disposable project, edits in Monaco and switches file tabs', async ({ page }) => {
  const pageErrors: string[] = [];
  page.on('pageerror', (error) => pageErrors.push(String(error)));

  await installFakeTauri(page, [PROJECT], {
    files: DISPOSABLE_FILES,
    pendingProject: { dir: PROJECT.path },
  });
  await page.goto('/');
  await expect(page.locator('.haru-titlebar')).toBeVisible({ timeout: 30_000 });

  await expect(page.getByRole('button', { name: 'Hide side panel' })).toBeVisible();
  await page.getByRole('button', { name: 'Hide side panel' }).click();
  await expect(page.getByRole('button', { name: 'Show side panel' })).toBeVisible();
  await page.getByRole('button', { name: 'Show side panel' }).click();
  await expect(page.getByRole('button', { name: 'Hide side panel' })).toBeVisible();

  const appTs = `${PROJECT.path}/src/app.ts`;
  const readme = `${PROJECT.path}/README.md`;
  await expect(page.locator(`[title="${appTs}"]`)).toBeVisible({ timeout: 30_000 });

  await page.locator(`[title="${appTs}"]`).click();
  await expect(page.locator('.haru-editor-tab .monaco-editor')).toBeVisible({ timeout: 30_000 });
  await expect(page.locator('.haru-editor-tab .view-lines')).toContainText('answer = 42');

  await page.locator('.haru-editor-tab .view-lines').click();
  await page.keyboard.press('Control+End');
  await page.keyboard.type('// e2e edit');
  await expect(page.locator('.haru-editor-tab .view-lines')).toContainText('// e2e edit');

  await page.locator(`[title="${readme}"]`).click();
  await expect(page.locator('.haru-editor-tab .view-lines')).toContainText('Disposable project');

  const tabs = page.locator('.haru-editor-tabs');
  await expect(tabs.locator(`[title="${appTs}"]`)).toBeVisible();
  await expect(tabs.locator(`[title="${readme}"]`)).toBeVisible();
  await tabs.locator(`[title="${appTs}"]`).click();
  await expect(page.locator('.haru-editor-tab .view-lines')).toContainText('// e2e edit');

  expect(pageErrors).toEqual([]);
});

test('IDE terminal dock keeps a practical expanded minimum', async ({ page }) => {
  await page.setViewportSize({ width: 900, height: 600 });
  await installFakeTauri(page, [PROJECT], {
    files: DISPOSABLE_FILES,
    pendingProject: { dir: PROJECT.path },
  });
  await page.goto('/');
  await expect(page.locator('.haru-titlebar')).toBeVisible({ timeout: 30_000 });

  await page.getByRole('button', { name: 'Show terminal' }).click();
  const terminal = page.locator('.haru-terminal-panel');
  await expect(terminal).toBeVisible();

  const separator = page.locator('#sep-editor-terminal');
  const box = await separator.boundingBox();
  expect(box).not.toBeNull();
  if (!box) return;
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  // Aim for the old 100px floor; the configured 136px minimum must stop it.
  await page.mouse.move(box.x + box.width / 2, box.y + 90, { steps: 10 });
  await page.mouse.up();

  const panel = await terminal.boundingBox();
  expect(panel).not.toBeNull();
  if (panel) {
    expect(panel.height).toBeGreaterThanOrEqual(135);
    expect(panel.height).toBeLessThan(170);
  }
  await expect(page.getByRole('button', { name: 'Hide terminal' })).toBeVisible();
});

test('capture complete IDE workspace and Home', async ({ page }) => {
  const fs = await import('node:fs/promises');
  const os = await import('node:os');
  const path = await import('node:path');
  const out = path.join(os.tmpdir(), 'opencode', 'haru-ide-shots');
  await fs.mkdir(out, { recursive: true });
  const pageErrors: string[] = [];
  page.on('pageerror', (error) => pageErrors.push(String(error)));

  await page.setViewportSize({ width: 1440, height: 900 });
  await installFakeTauri(page, [PROJECT], {
    files: DISPOSABLE_FILES,
    sessions: FAKE_SESSIONS,
  });
  await page.goto('/');
  await expect(page.locator('.haru-dashboard-frame')).toBeVisible({ timeout: 30_000 });
  await page.locator('#haru-splash').waitFor({ state: 'detached', timeout: 5_000 });
  await page.screenshot({ path: path.join(out, 'haru-ide-home-1440.png') });

  await page.evaluate((dir) => {
    localStorage.setItem('haru:pending-open-project', JSON.stringify({ dir }));
  }, PROJECT.path);
  await page.goto('/');
  await expect(page.locator('.haru-titlebar')).toBeVisible({ timeout: 30_000 });
  await page.locator('#haru-splash').waitFor({ state: 'detached', timeout: 5_000 });

  const appTs = `${PROJECT.path}/src/app.ts`;
  const runtimeTs = `${PROJECT.path}/src/lib/runtime.ts`;
  const appRow = page.locator(`.haru-row[title="${appTs}"]`);
  const runtimeRow = page.locator(`.haru-row[title="${runtimeTs}"]`);
  await expect(appRow).toBeVisible({ timeout: 30_000 });
  await appRow.click();
  await expect(page.locator('.haru-editor-tab .monaco-editor')).toBeVisible({ timeout: 30_000 });
  await expect(page.locator('.haru-editor-tab .view-lines')).toContainText('answer = 42');

  await page.locator(`.haru-row[title="${PROJECT.path}/src/lib"]`).click();
  await runtimeRow.click();
  await expect(page.locator('.haru-editor-tab .view-lines')).toContainText('createRun');
  const editorTabs = page.locator('.haru-editor-tabs');
  await expect(editorTabs.locator(`[title="${appTs}"]`)).toBeVisible();
  await expect(editorTabs.locator(`[title="${runtimeTs}"]`)).toBeVisible();
  await editorTabs.locator(`[title="${appTs}"]`).click();
  await expect(page.locator('.haru-editor-tab .view-lines')).toContainText('export const answer = 42');
  await appRow.click();

  await page.getByRole('button', { name: 'Show terminal' }).click();
  await expect(page.locator('.haru-terminal-panel')).toBeVisible();
  await page.waitForFunction(
    () => Boolean((window as unknown as { __haruLastPty?: string }).__haruLastPty),
    null,
    { timeout: 10_000 },
  );
  await page.waitForTimeout(400);
  await page.evaluate(() => {
    const id = (window as unknown as { __haruLastPty?: string }).__haruLastPty;
    const emit = (window as unknown as {
      __haruEmit?: (event: string, payload: unknown) => void;
    }).__haruEmit;
    if (!id || !emit) return;
    emit(
      `terminal:output:${id}`,
      '$ npm run build\r\n\r\n> haru@0.1.0 build\r\n> tsc && vite build\r\n\r\n' +
        '✓ 10,692 modules transformed.\r\n✓ built in 1m 8s\r\n\r\n' +
        '$ git status --short\r\n M src/app.ts\r\n?? src/lib/runtime.ts\r\n\r\n' +
        '$ npm test -- --run\r\n Test Files  3 passed (3)\r\n      Tests  38 passed (38)\r\n',
    );
  });
  await page.waitForTimeout(300);

  await page.screenshot({ path: path.join(out, 'haru-ide-workspace-1440-chat-closed.png') });

  await page.evaluate(() => window.dispatchEvent(new CustomEvent('haru:open-chat-files')));
  await expect(page.locator('#haru-chat-dock')).toBeVisible();
  await page.waitForTimeout(400);
  await page.screenshot({ path: path.join(out, 'haru-ide-workspace-1440-chat-open.png') });

  await page.setViewportSize({ width: 900, height: 700 });
  await page.waitForTimeout(400);
  await page.screenshot({ path: path.join(out, 'haru-ide-workspace-900-chat-open.png') });

  await page.getByRole('button', { name: 'Close workspace dock' }).click();
  await expect(page.locator('#haru-chat-dock')).toHaveCount(0);
  await page.waitForTimeout(300);
  await page.screenshot({ path: path.join(out, 'haru-ide-workspace-900-chat-closed.png') });

  expect(pageErrors).toEqual([]);
});

test('window switch launches the counterpart window and both windows keep their own state', async ({
  page,
  context,
}) => {
  const pageErrors: string[] = [];
  page.on('pageerror', (error) => pageErrors.push(String(error)));

  await page.setViewportSize({ width: 1280, height: 820 });
  await installFakeTauri(page, [PROJECT], {
    files: DISPOSABLE_FILES,
    sessions: FAKE_SESSIONS,
  });
  await page.goto('/');
  await expect(page.locator('#root')).not.toBeEmpty({ timeout: 30_000 });

  // The IDE hub switch goes through the Tauri window launcher; it never flips
  // a surface inside this document.
  const switchGroup = page.getByRole('group', { name: 'Switch window' });
  await switchGroup.getByRole('button', { name: 'Switch to the agent window' }).click();
  await expect.poll(async () => (await windowMockState(page)).created).toEqual(['agent']);
  expect(new URL(page.url()).pathname).toBe('/');
  await expect(page.locator('#agent-root')).toHaveCount(0);

  // The ADE is its own page context: separate document, separate state.
  const agentPage = await context.newPage();
  const agentErrors: string[] = [];
  agentPage.on('pageerror', (error) => agentErrors.push(String(error)));
  await agentPage.setViewportSize({ width: 1280, height: 820 });
  await installFakeTauri(agentPage, [PROJECT], {
    files: DISPOSABLE_FILES,
    sessions: FAKE_SESSIONS,
  });
  await agentPage.goto('/agent.html');
  await expect(agentPage.locator('#agent-root')).not.toBeEmpty({ timeout: 30_000 });
  await expect(agentPage.locator('.haru-home-dashboard')).toBeVisible();
  await expect(agentPage.locator('.haru-surface-pane')).toHaveCount(0);

  // ADE Settings opens and closes inside this window.
  await agentPage.getByRole('button', { name: 'Settings', exact: true }).first().click();
  await expect(agentPage.locator('.haru-settings-screen')).toBeVisible();
  await agentPage.keyboard.press('Escape');
  await expect(agentPage.locator('.haru-settings-screen')).toHaveCount(0);
  await expect(agentPage.locator('.haru-home-dashboard')).toBeVisible();

  // A draft in the ADE must survive everything the IDE does meanwhile.
  const draft = 'Keep this draft while the IDE is open';
  await agentPage.getByRole('button', { name: 'New session', exact: true }).click();
  const adeDraft = agentPage.locator('.haw-composer-textarea').first();
  await expect(adeDraft).toBeVisible();
  await adeDraft.fill(draft);

  // The IDE window opens the project through the pending handoff key, and
  // consumes it exactly once.
  await page.evaluate((dir) => {
    localStorage.setItem('haru:pending-open-project', JSON.stringify({ dir, ifEmpty: true }));
  }, PROJECT.path);
  await page.goto('/');
  await expect(page.locator('.haru-titlebar')).toBeVisible({ timeout: 30_000 });
  expect(await page.evaluate(() => localStorage.getItem('haru:pending-open-project'))).toBeNull();

  const appTs = `${PROJECT.path}/src/app.ts`;
  const runtimeTs = `${PROJECT.path}/src/lib/runtime.ts`;
  const appRow = page.locator(`.haru-row[title="${appTs}"]`);
  await expect(appRow).toBeVisible({ timeout: 30_000 });
  await appRow.click();
  await expect(page.locator('.haru-editor-tab .view-lines')).toContainText('answer = 42');

  await page.locator(`.haru-row[title="${PROJECT.path}/src/lib"]`).click();
  await page.locator(`.haru-row[title="${runtimeTs}"]`).click();
  await expect(page.locator('.haru-editor-tab .view-lines')).toContainText('createRun');
  const tabs = page.locator('.haru-editor-tabs');
  await expect(tabs.locator(`[title="${appTs}"]`)).toBeVisible();
  await expect(tabs.locator(`[title="${runtimeTs}"]`)).toBeVisible();
  await tabs.locator(`[title="${appTs}"]`).click();
  await page.locator('.haru-editor-tab .view-lines').click();
  await page.keyboard.press('Control+End');
  await page.keyboard.type('\n// survives the window focus');
  await expect(page.locator('.haru-editor-tab .view-lines')).toContainText(
    '// survives the window focus',
  );

  await page.getByRole('button', { name: 'Show terminal' }).click();
  await expect(page.locator('.haru-terminal-panel')).toBeVisible();
  await page.waitForFunction(
    () => Boolean((window as unknown as { __haruLastPty?: string }).__haruLastPty),
    null,
    { timeout: 10_000 },
  );
  const terminalPty = await page.evaluate(
    () => (window as unknown as { __haruLastPty?: string }).__haruLastPty,
  );
  const terminalCreates = await page.evaluate(
    () => (window as unknown as { __haruTerminalCreates?: number }).__haruTerminalCreates ?? 0,
  );
  await expect(page.locator('.haru-terminal-panel .xterm')).toBeVisible();

  // Focusing the ADE leaves the IDE window mounted with its tabs, unsaved
  // edit and terminal intact; the ADE keeps its draft and opens the thread.
  await agentPage.bringToFront();
  await expect(adeDraft).toHaveValue(draft);
  await agentPage.getByRole('button', { name: 'Home', exact: true }).click();
  await expect(agentPage.locator('.haru-home-dashboard')).toBeVisible();
  await agentPage.getByText('Audit the Home layout', { exact: true }).first().click();
  await expect(agentPage.locator('.haw-conversation')).toBeVisible();
  await expect(agentPage.locator('.haw-conv-title')).toContainText('Audit the Home layout');

  await page.bringToFront();
  await expect(page.locator('.haru-editor-tab .view-lines')).toContainText(
    '// survives the window focus',
  );
  await expect(tabs.locator(`[title="${appTs}"]`)).toBeVisible();
  await expect(tabs.locator(`[title="${runtimeTs}"]`)).toBeVisible();
  await expect(page.locator('.haru-terminal-panel .xterm')).toBeVisible();
  expect(
    await page.evaluate(() => (window as unknown as { __haruLastPty?: string }).__haruLastPty),
  ).toBe(terminalPty);
  expect(
    await page.evaluate(
      () => (window as unknown as { __haruTerminalCreates?: number }).__haruTerminalCreates ?? 0,
    ),
  ).toBe(terminalCreates);

  expect(pageErrors).toEqual([]);
  expect(agentErrors).toEqual([]);
});

test('canonical thread selection crosses the ADE and IDE windows through shared storage', async ({
  page,
  context,
}) => {
  const pageErrors: string[] = [];
  page.on('pageerror', (error) => pageErrors.push(String(error)));

  const agentPage = await context.newPage();
  const agentErrors: string[] = [];
  agentPage.on('pageerror', (error) => agentErrors.push(String(error)));
  await agentPage.setViewportSize({ width: 1280, height: 820 });
  await installFakeTauri(agentPage, [PROJECT], {
    files: DISPOSABLE_FILES,
    sessions: FAKE_SESSIONS,
  });
  await agentPage.goto('/agent.html');
  await expect(agentPage.locator('.haru-home-dashboard')).toBeVisible({ timeout: 30_000 });

  // ADE -> IDE: opening a thread publishes the shared cross-window intent.
  await agentPage.getByText('Audit the Home layout', { exact: true }).first().click();
  await expect(agentPage.locator('.haw-conv-title')).toContainText('Audit the Home layout');
  await expect.poll(() => threadSelection(agentPage)).toMatchObject({
    [PROJECT.path]: 't-home-1',
  });

  // The IDE window is its own entry and follows that intent on boot.
  await installFakeTauri(page, [PROJECT], {
    files: DISPOSABLE_FILES,
    pendingProject: { dir: PROJECT.path },
    sessions: FAKE_SESSIONS,
  });
  await page.goto('/');
  await expect(page.locator('.haru-titlebar')).toBeVisible({ timeout: 30_000 });
  const threadSelect = page.getByLabel('Conversation thread');
  await expect(threadSelect).toBeEnabled({ timeout: 15_000 });
  await expect(threadSelect).toHaveValue('t-home-1');
  await expect(
    threadSelect.locator('option').filter({ hasText: 'Audit the Home layout' }),
  ).toHaveCount(1);

  // IDE -> ADE: the IDE writes the same shared intent instead of a
  // window-local surface state.
  await threadSelect.selectOption('t-home-2');
  await expect(threadSelect).toHaveValue('t-home-2');
  await expect.poll(() => threadSelection(agentPage)).toMatchObject({
    [PROJECT.path]: 't-home-2',
  });

  // "New thread" is a tombstone, not a missing key.
  await threadSelect.selectOption('');
  await expect(threadSelect).toHaveValue('');
  await expect.poll(() => threadSelection(agentPage)).toMatchObject({
    [PROJECT.path]: null,
  });

  // A live session event still updates the ADE window while the IDE is open.
  await agentPage.getByRole('button', { name: 'Home', exact: true }).click();
  await expect(agentPage.locator('.haru-home-dashboard')).toBeVisible();
  const liveSession = {
    session_id: 's-live-1',
    thread_id: 't-live-1',
    dir: PROJECT.path,
    status: 'done',
    mode: 'work',
    prompt: 'Live surface update',
    turns_used: 1,
    started_at_ms: Date.now(),
    current_stage: 'done',
  };
  await agentPage.evaluate(
    ({ row }) => {
      const w = window as unknown as {
        __haruAddSession?: (value: unknown) => void;
        __haruEmit?: (event: string, payload: unknown) => void;
      };
      w.__haruAddSession?.(row);
      w.__haruEmit?.('session-finish', {
        session_id: (row as { session_id: string }).session_id,
        thread_id: (row as { thread_id: string }).thread_id,
        dir: (row as { dir: string }).dir,
      });
    },
    { row: liveSession },
  );
  await expect(
    agentPage.getByText('Live surface update', { exact: true }).first(),
  ).toBeVisible({ timeout: 15_000 });

  // A suggestion auto-send goes through the IDE's one canonical composer.
  await page.evaluate(() => {
    window.dispatchEvent(
      new CustomEvent('haru:agent-suggestion', {
        detail: { prompt: 'Send through the canonical composer', send: true },
      }),
    );
  });
  await page.waitForFunction(
    () =>
      ((window as unknown as { __haruStartTaskCalls?: number }).__haruStartTaskCalls ?? 0) >= 1,
    null,
    { timeout: 10_000 },
  );
  await page.waitForTimeout(500);
  expect(
    await page.evaluate(
      () => (window as unknown as { __haruStartTaskCalls?: number }).__haruStartTaskCalls ?? 0,
    ),
  ).toBe(1);

  // Neither window was created or replaced by this flow.
  expect((await windowMockState(agentPage)).createdCount).toBe(0);
  expect((await windowMockState(page)).createdCount).toBe(0);
  expect(pageErrors).toEqual([]);
  expect(agentErrors).toEqual([]);
});

test('layout fixtures: ADE and IDE at desktop and narrow widths', async ({ page }) => {
  const fs = await import('node:fs/promises');
  const os = await import('node:os');
  const path = await import('node:path');
  const out = path.join(os.tmpdir(), 'opencode', 'haru-layout-captures');
  await fs.mkdir(out, { recursive: true });

  await page.setViewportSize({ width: 1440, height: 900 });
  await installFakeTauri(page, [PROJECT], { sessions: FAKE_SESSIONS });
  await page.goto('/agent.html');
  await expect(page.locator('#agent-root')).not.toBeEmpty({ timeout: 30_000 });
  await expect(page.locator('.haru-home-dashboard')).toBeVisible();
  await expect(
    page.locator('.haru-home-dashboard').getByText('Audit the Home layout'),
  ).toBeVisible();
  const adeToggle = page.getByRole('button', { name: 'Hide sidebar' });
  await expect(adeToggle).toBeVisible();
  await adeToggle.click();
  await expect(page.getByRole('button', { name: 'Show sidebar' })).toBeVisible();
  await page.getByRole('button', { name: 'Show sidebar' }).click();
  await page.waitForTimeout(800);
  await page.screenshot({ path: path.join(out, 'ade-home-1440.png') });
  await page.getByRole('button', { name: 'Settings', exact: true }).first().click();
  await expect(page.locator('.haru-settings-screen')).toBeVisible();
  await expect(page.locator('.haw-rail')).toBeHidden();
  await expect(page.locator('.haru-settings-nav').getByText('Extensions', { exact: true })).toHaveCount(0);
  await page.waitForTimeout(500);
  await page.screenshot({ path: path.join(out, 'ade-settings-1440.png') });

  await page.setViewportSize({ width: 900, height: 700 });
  await page.goto('/agent.html');
  await expect(page.locator('#agent-root')).not.toBeEmpty({ timeout: 30_000 });
  await page.waitForTimeout(800);
  await page.screenshot({ path: path.join(out, 'ade-home-900.png') });

  await page.setViewportSize({ width: 1440, height: 900 });
  await installFakeTauri(page, [PROJECT], { files: DISPOSABLE_FILES, sessions: FAKE_SESSIONS });
  await page.goto('/');
  await expect(page.locator('.haru-dashboard-frame')).toBeVisible({ timeout: 30_000 });
  await page.locator('#haru-splash').waitFor({ state: 'detached', timeout: 5_000 });
  await expect(page.locator('.haru-home-dashboard')).toBeVisible();
  await expect(
    page.locator('.haru-home-dashboard').getByText('Audit the Home layout'),
  ).toBeVisible();
  await expect(page.getByRole('button', { name: 'Open folder' })).toBeVisible();
  await page.screenshot({ path: path.join(out, 'ide-hub-1440.png') });
  await page.evaluate(() => window.dispatchEvent(new CustomEvent('haru:open-settings')));
  await expect(page.locator('.haru-settings-screen')).toBeVisible();
  await expect(page.locator('.haru-settings-nav').getByText('Extensions', { exact: true })).toHaveCount(0);
  await page.waitForTimeout(500);
  await page.screenshot({ path: path.join(out, 'ide-settings-1440.png') });

  await page.setViewportSize({ width: 900, height: 700 });
  await page.goto('/');
  await expect(page.locator('.haru-dashboard-frame')).toBeVisible({ timeout: 30_000 });
  await page.locator('#haru-splash').waitFor({ state: 'detached', timeout: 5_000 });
  await page.screenshot({ path: path.join(out, 'ide-hub-900.png') });

  await page.setViewportSize({ width: 1440, height: 900 });
  await installFakeTauri(page, [PROJECT], {
    files: DISPOSABLE_FILES,
    pendingProject: { dir: PROJECT.path },
  });
  await page.goto('/');
  await expect(page.locator('.haru-titlebar')).toBeVisible({ timeout: 30_000 });
  await page.locator('#haru-splash').waitFor({ state: 'detached', timeout: 5_000 });
  await page.waitForTimeout(300);
  await page.screenshot({ path: path.join(out, 'ide-workspace-1440.png') });

  await page.setViewportSize({ width: 900, height: 700 });
  await page.screenshot({ path: path.join(out, 'ide-workspace-900.png') });
});

for (const withProject of [false, true]) {
  test.describe(withProject ? 'Settings route sweep — with project' : 'Settings route sweep — no project', () => {
    test(`IDE ${withProject ? 'workspace' : 'hub'}`, async ({ page }) => {
      await installFakeTauri(page, withProject ? [PROJECT] : []);
      await page.goto('/');
      await expect(page.locator('#root')).not.toBeEmpty({ timeout: 30_000 });
      await page.evaluate(() => window.dispatchEvent(new CustomEvent('haru:open-settings')));
      await expect(page.locator('.haru-settings-screen')).toBeVisible();
      await sweepSettings(page, `IDE/${withProject ? 'project' : 'no-project'}`);
    });

    test(`ADE ${withProject ? 'project' : 'hub'}`, async ({ page }) => {
      await installFakeTauri(page, withProject ? [PROJECT] : []);
      await page.goto('/agent.html');
      await expect(page.locator('#agent-root')).not.toBeEmpty({ timeout: 30_000 });
      await page.getByRole('button', { name: 'Settings', exact: true }).first().click();
      await expect(page.locator('.haru-settings-screen')).toBeVisible({ timeout: 15_000 });
      await sweepSettings(page, `ADE/${withProject ? 'project' : 'no-project'}`);
    });
  });
}
