/**
 * Live sub-agent control-plane test.
 *
 * Verifies the pause/resume/cancel commands, durable cancellation terminal
 * state, and the depth limit. Uses a real sub-agent that runs a sleeping shell
 * command so there is a window to pause and cancel it.
 *
 * Prereqs: app running with WebView2 CDP on 9222.
 */
import { chromium } from 'playwright';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const CDP = 'http://127.0.0.1:9222';
const provider = process.env.HARU_EVAL_PROVIDER || 'opencode-go';
const model = process.env.HARU_EVAL_MODEL || 'deepseek-v4.1-flash';
const timeoutMs = Number(process.env.EVAL_TASK_TIMEOUT_MS ?? 180000);
const root = mkdtempSync(join(tmpdir(), 'haru-subagent-control-'));
const repo = join(root, 'control-repo');
mkdirSync(repo, { recursive: true });
writeFileSync(join(repo, 'notes.txt'), 'baseline\n');
writeFileSync(join(repo, '.gitignore'), '.haru/\n');
execFileSync('git', ['init', '-q'], { cwd: repo });
execFileSync('git', ['config', 'user.email', 'eval@haru.local'], { cwd: repo });
execFileSync('git', ['config', 'user.name', 'Haru Subagent Eval'], { cwd: repo });
execFileSync('git', ['add', '-A'], { cwd: repo });
execFileSync('git', ['commit', '-q', '-m', 'baseline'], { cwd: repo });

const browser = await chromium.connectOverCDP(CDP);
async function waitFor(fn, timeout = 60000, label = 'condition') {
  const started = Date.now();
  while (Date.now() - started < timeout) {
    const value = await fn();
    if (value) return value;
    await new Promise((resolve) => setTimeout(resolve, 250));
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

const results = { root, generatedAt: new Date().toISOString(), provider, model, assertions: [] };
const check = (name, pass, detail) => {
  results.assertions.push({ name, pass, detail });
  console.log(`${name}\t${pass ? 'PASS' : 'FAIL'}\t${detail}`);
};

const existingRules = await invoke('permission_list_rules');
const existingKeys = new Set(existingRules.map((rule) => `${rule.action}|${rule.resource}`));
const addedRules = [];
for (const action of ['run_command', 'write_to_file']) {
  if (!existingKeys.has(`${action}|*`)) {
    await invoke('permission_save_rule', { action, resource: '*', effect: 'allow' });
    addedRules.push({ action, resource: '*' });
  }
}

const terminal = (task) => {
  const status = task?.status;
  return Boolean(status) && status !== 'Running' && status !== 'Pending';
};

try {
  await invoke('vanta_bootstrap', { dir: repo, readOnly: false });

  const depthRefused = await invoke('swarm_run_sub_agent', {
    dir: repo,
    parentSessionId: 'control-eval-depth',
    goal: 'This task must never start because it exceeds the depth limit.',
    kind: 'edit',
    targetFiles: [],
    provider,
    model,
    maxTurns: 1,
    depth: 4,
  })
    .then(() => ({ refused: false, error: '' }))
    .catch((error) => ({ refused: true, error: String(error) }));
  check(
    'depth-limit-refused',
    depthRefused.refused && /depth/i.test(depthRefused.error),
    JSON.stringify(depthRefused),
  );

  const started = await invoke('swarm_run_sub_agent', {
    dir: repo,
    parentSessionId: 'control-eval-main',
    goal:
      'Use run_command to run `node -e "setTimeout(()=>{}, 20000)"` with timeout_secs 30. ' +
      'After it exits, write the single word done to notes.txt. Do not finish before the command exits.',
    kind: 'edit',
    targetFiles: ['notes.txt'],
    provider,
    model,
    maxTurns: 6,
  });
  const subAgentId = started?.sub_agent_id;
  check('subagent-started', Boolean(subAgentId), JSON.stringify(started));

  if (subAgentId) {
    const running = await waitFor(
      async () => {
        const task = await invoke('swarm_get_sub_agent_task', { dir: repo, subAgentId });
        return task?.status === 'Running' ? task : null;
      },
      90000,
      'sub-agent Running',
    );
    check('subagent-running', Boolean(running), JSON.stringify(running?.status));

    const paused = await invoke('swarm_pause_sub_agent', { subAgentId });
    check('pause-command', paused === true, JSON.stringify(paused));
    await new Promise((resolve) => setTimeout(resolve, 1200));
    const afterPause = await invoke('swarm_get_sub_agent_task', { dir: repo, subAgentId });
    check('still-running-while-paused', afterPause?.status === 'Running', JSON.stringify(afterPause?.status));

    const resumed = await invoke('swarm_resume_sub_agent', { subAgentId });
    check('resume-command', resumed === true, JSON.stringify(resumed));

    const cancelled = await invoke('swarm_cancel_sub_agent', { subAgentId });
    check('cancel-command', cancelled === true, JSON.stringify(cancelled));

    const final = await waitFor(
      async () => {
        const task = await invoke('swarm_get_sub_agent_task', { dir: repo, subAgentId });
        return terminal(task) ? task : null;
      },
      timeoutMs,
      'cancelled task terminal',
    );
    const status = JSON.stringify(final?.status ?? null);
    const reason = `${final?.result?.error ?? ''} ${final?.result?.summary ?? ''}`;
    check(
      'cancel-persists-terminal-failure',
      status.includes('Failed') && /cancel|abort|stop/i.test(reason),
      JSON.stringify({ status: final?.status ?? null, reason: reason.slice(0, 240) }),
    );
    check('cancel-is-idempotent-false', (await invoke('swarm_cancel_sub_agent', { subAgentId })) === false, 'second cancel');
  }
} catch (error) {
  check('subagent-control-eval', false, String(error));
} finally {
  for (const rule of addedRules) {
    await invoke('permission_remove_rule', rule).catch(() => {});
  }
}

results.passed = results.assertions.every((row) => row.pass);
const reportPath = join(root, 'report.json');
writeFileSync(reportPath, JSON.stringify(results, null, 2));
await browser.close();
console.log(`RESULT ${results.passed ? 'PASS' : 'FAIL'} (${results.assertions.filter((r) => r.pass).length}/${results.assertions.length})`);
console.log(`REPORT ${reportPath}`);
process.exit(results.passed ? 0 : 1);
