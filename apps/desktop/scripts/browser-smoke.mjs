/**
 * Live agent-browser smoke test: tabs + native screenshot.
 *
 * Prereqs: app running with WebView2 CDP on 9222 (`tauri dev`). This drives the
 * same commands the agent tools use, so it verifies the tab registry and the
 * WebView2 CapturePreview path end to end, including PNG bytes on disk.
 */
import { chromium } from 'playwright';
import { existsSync, readFileSync } from 'node:fs';

const CDP = 'http://127.0.0.1:9222';
const PNG_MAGIC = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

const browser = await chromium.connectOverCDP(CDP);
async function waitFor(fn, timeout = 60000, label = 'condition') {
  const started = Date.now();
  while (Date.now() - started < timeout) {
    const value = await fn();
    if (value) return value;
    await new Promise((resolve) => setTimeout(resolve, 300));
  }
  throw new Error(`timed out waiting for ${label}`);
}
const page = await waitFor(async () => {
  for (const context of browser.contexts()) {
    for (const candidate of context.pages()) {
      if (/agent\.html/i.test(candidate.url())) return candidate;
    }
  }
  return null;
}, 60000, 'agent page');
const invoke = (command, args = {}) =>
  page.evaluate(
    ({ command, args }) => window.__TAURI_INTERNALS__.invoke(command, args),
    { command, args },
  );

const results = [];
const check = (name, pass, detail) => {
  results.push({ name, pass, detail });
  console.log(`${name}\t${pass ? 'PASS' : 'FAIL'}\t${detail}`);
};
function pngAt(path) {
  if (!existsSync(path)) return { ok: false, detail: `missing ${path}` };
  const bytes = readFileSync(path);
  return {
    ok: bytes.length > 100 && bytes.subarray(0, 8).equals(PNG_MAGIC),
    detail: `${bytes.length} bytes ${path}`,
  };
}

try {
  const dead = await invoke('probe_loopback_preview', { url: 'http://127.0.0.1:1' });
  check(
    'probe-dead-port',
    dead.reachable === false,
    JSON.stringify({ reachable: dead.reachable, error: dead.error }),
  );
  // `localhost` is deliberate: a dev server may bind only ::1 while
  // 127.0.0.1 is closed. The probe must try every resolved address.
  const live = await invoke('probe_loopback_preview', { url: 'http://localhost:1420' });
  check(
    'probe-live-dev-server',
    live.reachable === true,
    JSON.stringify({ reachable: live.reachable, port: live.port }),
  );

  const opened = await invoke('browser_agent_open', {
    url: 'https://example.com',
    goal: 'browser smoke',
  });
  check(
    'open-first-tab',
    opened.active === 't1' && opened.tabs?.length === 1,
    JSON.stringify({ active: opened.active, tabs: opened.tabs?.map((tab) => tab.id) }),
  );
  await invoke('browser_agent_wait', { urlContains: 'example.com', timeoutMs: 15000 });

  const shot1 = await invoke('browser_agent_screenshot', {});
  const png1 = pngAt(shot1.path);
  check('screenshot-active-tab', png1.ok, png1.detail);

  const second = await invoke('browser_agent_tabs', {
    op: 'new',
    url: 'https://example.org',
    goal: 'second tab',
  });
  check(
    'open-second-tab',
    second.active === 't2' && second.tabs?.length === 2,
    JSON.stringify({ active: second.active, tabs: second.tabs?.map((tab) => tab.id) }),
  );
  await invoke('browser_agent_wait', { urlContains: 'example.org', timeoutMs: 15000 });

  const shot2 = await invoke('browser_agent_screenshot', { tabId: 't2' });
  const png2 = pngAt(shot2.path);
  check('screenshot-named-tab', png2.ok, png2.detail);

  const focused = await invoke('browser_agent_open', {
    url: 'https://example.com/?from=tab1',
    tabId: 't1',
  });
  check(
    'switch-tab-by-id',
    focused.active === 't1' && focused.tabs?.length === 2,
    JSON.stringify({ active: focused.active, url: focused.url }),
  );

  const closed = await invoke('browser_agent_tabs', { op: 'close', tabId: 't2' });
  check(
    'close-tab',
    closed.tabs?.length === 1 && closed.active === 't1',
    JSON.stringify({ active: closed.active, tabs: closed.tabs?.map((tab) => tab.id) }),
  );
} catch (error) {
  check('browser-smoke', false, String(error));
} finally {
  await invoke('browser_agent_close').catch(() => {});
}

const passed = results.every((row) => row.pass);
console.log(`RESULT ${passed ? 'PASS' : 'FAIL'} (${results.filter((r) => r.pass).length}/${results.length})`);
process.exit(passed ? 0 : 1);
