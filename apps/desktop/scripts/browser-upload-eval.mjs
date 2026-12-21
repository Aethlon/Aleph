/**
 * Live browser upload evaluation.
 *
 * Serves a page with a real <input type=file>, has the native harness call
 * browser_open + browser_upload, then reads the page back and checks the file
 * name/size survived the WebView eval path. This is the only live proof that
 * the DataTransfer upload reaches page JavaScript.
 *
 * Prereqs: app running with WebView2 CDP on 9222.
 */
import { chromium } from 'playwright';
import { execFileSync } from 'node:child_process';
import { createServer } from 'node:http';
import { mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const CDP = 'http://127.0.0.1:9222';
const provider = process.env.HARU_EVAL_PROVIDER || 'opencode-go';
const model = process.env.HARU_EVAL_MODEL || 'deepseek-v4.1-flash';
const root = mkdtempSync(join(tmpdir(), 'haru-browser-upload-'));
const repo = join(root, 'upload-repo');
mkdirSync(repo, { recursive: true });
writeFileSync(join(repo, 'fixture.txt'), 'hello upload\n');
writeFileSync(join(repo, '.gitignore'), '.haru/\n');
execFileSync('git', ['init', '-q'], { cwd: repo });
execFileSync('git', ['config', 'user.email', 'eval@haru.local'], { cwd: repo });
execFileSync('git', ['config', 'user.name', 'Haru Upload Eval'], { cwd: repo });
execFileSync('git', ['add', '-A'], { cwd: repo });
execFileSync('git', ['commit', '-q', '-m', 'baseline'], { cwd: repo });

const pageHtml = `<!doctype html><html><body>
<input id="f" type="file">
<div id="out">no file</div>
<script>
  const input = document.getElementById('f');
  const out = document.getElementById('out');
  input.addEventListener('change', () => {
    out.textContent = Array.from(input.files).map((file) => file.name + ':' + file.size).join(',') || 'empty';
  });
</script>
</body></html>`;
const server = createServer((request, response) => {
  response.writeHead(200, { 'content-type': 'text/html; charset=utf-8' });
  response.end(pageHtml);
});
await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
const port = server.address().port;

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

const results = { root, port, generatedAt: new Date().toISOString(), provider, model, assertions: [] };
const check = (name, pass, detail) => {
  results.assertions.push({ name, pass, detail });
  console.log(`${name}\t${pass ? 'PASS' : 'FAIL'}\t${detail}`);
};

const addedRules = [];
const existingRules = await invoke('permission_list_rules');
const existingKeys = new Set(existingRules.map((rule) => `${rule.action}|${rule.resource}`));
for (const action of ['browser_upload']) {
  if (!existingKeys.has(`${action}|*`)) {
    await invoke('permission_save_rule', { action, resource: '*', effect: 'allow' });
    addedRules.push({ action, resource: '*' });
  }
}

try {
  const sessionId = await invoke('harness_start_task', {
    opts: {
      dir: repo,
      prompt:
        `Use the agent browser to verify an upload. Open http://127.0.0.1:${port}/ with browser_open. ` +
        'Then call browser_upload with paths ["fixture.txt"] and selector "#f". ' +
        'Then call browser_snapshot and report the file name and size shown in the page text. ' +
        'Do not edit any files and do not close the browser.',
      provider,
      model,
      mode: 'build',
      max_turns: 10,
      fresh: true,
      auto_approve_plan: true,
    },
  });
  const state = await waitFor(
    async () => {
      const next = await invoke('harness_get_session', { sessionId });
      if (!next) return null;
      if (next.plan_pending) {
        await invoke('harness_approve_plan', { sessionId });
      }
      return ['running', 'queued'].includes(next.status) ? null : next;
    },
    180000,
    'upload task terminal',
  );
  check('task-completed', state.status === 'completed', JSON.stringify({ status: state.status, error: state.error ?? null }));

  const snapshot = await invoke('browser_agent_snapshot', {});
  const pageText = String(snapshot?.text ?? '');
  check(
    'page-sees-uploaded-file',
    pageText.includes('fixture.txt') && pageText.includes(':13'),
    JSON.stringify({ containsName: pageText.includes('fixture.txt'), text: pageText.slice(0, 300) }),
  );
  check('task-summary-reports-file', /fixture\.txt/.test(state.last_summary ?? ''), JSON.stringify(state.last_summary ?? '').slice(0, 400));
} catch (error) {
  check('browser-upload-eval', false, String(error));
} finally {
  await invoke('browser_agent_close').catch(() => {});
  for (const rule of addedRules) {
    await invoke('permission_remove_rule', rule).catch(() => {});
  }
}

results.passed = results.assertions.every((row) => row.pass);
const reportPath = join(root, 'report.json');
writeFileSync(reportPath, JSON.stringify(results, null, 2));
await browser.close();
server.close();
console.log(`RESULT ${results.passed ? 'PASS' : 'FAIL'} (${results.assertions.filter((r) => r.pass).length}/${results.assertions.length})`);
console.log(`REPORT ${reportPath}`);
process.exit(results.passed ? 0 : 1);
