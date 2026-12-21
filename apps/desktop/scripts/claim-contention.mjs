/**
 * Live same-project claim contention.
 *
 * Starts two sub-agents in the SAME repo with the same exclusive `target_files`
 * reservation, polls the Vanta world for the conflict, and checks the shared
 * file afterwards. The reservation is taken before the first LLM turn, so the
 * collision is deterministic rather than a race between two write calls.
 *
 * Prereqs: app running with WebView2 CDP on 9222. Provider/model come from
 * HARU_EVAL_PROVIDER / HARU_EVAL_MODEL.
 */
import { chromium } from 'playwright';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const CDP = 'http://127.0.0.1:9222';
const provider = process.env.HARU_EVAL_PROVIDER || 'deepseek';
const model = process.env.HARU_EVAL_MODEL || 'deepseek-chat';
const timeoutMs = Number(process.env.EVAL_TASK_TIMEOUT_MS ?? 300000);
const root = mkdtempSync(join(tmpdir(), 'haru-claim-eval-'));
const reportPath = join(root, 'report.json');
const repo = join(root, 'claim-repo');
mkdirSync(repo, { recursive: true });
writeFileSync(join(repo, 'shared.txt'), 'baseline\n');
writeFileSync(join(repo, '.gitignore'), '.haru/\n');
execFileSync('git', ['init', '-q'], { cwd: repo });
execFileSync('git', ['config', 'user.email', 'eval@haru.local'], { cwd: repo });
execFileSync('git', ['config', 'user.name', 'Haru Claim Eval'], { cwd: repo });
execFileSync('git', ['add', '-A'], { cwd: repo });
execFileSync('git', ['commit', '-q', '-m', 'baseline'], { cwd: repo });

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

const results = { root, generatedAt: new Date().toISOString(), provider, model, conflicts: [], assertions: [] };
const check = (name, pass, detail) => {
  results.assertions.push({ name, pass, detail });
  console.log(`${name}\t${pass ? 'PASS' : 'FAIL'}\t${detail}`);
};

const permissionActions = ['write_to_file', 'apply_patch', 'edit_lines', 'run_command'];
const existingRules = await invoke('permission_list_rules');
const existingKeys = new Set(existingRules.map((rule) => `${rule.action}|${rule.resource}`));
const addedRules = [];
for (const action of permissionActions) {
  const key = `${action}|*`;
  if (!existingKeys.has(key)) {
    await invoke('permission_save_rule', { action, resource: '*', effect: 'allow' });
    addedRules.push({ action, resource: '*' });
  }
}

const runSubAgent = (label) =>
  invoke('swarm_run_sub_agent', {
    dir: repo,
    parentSessionId: `claim-eval-${label}`,
    goal:
      `Overwrite shared.txt in this project with exactly the single line ${label}. ` +
      'Use write_to_file. Do not touch any other file. Then finish.',
    kind: 'edit',
    targetFiles: ['shared.txt'],
    provider,
    model,
    maxTurns: 10,
  });

try {
  await invoke('vanta_bootstrap', { dir: repo, readOnly: false });
  const started = Date.now();
  const firstStart = await runSubAgent('A');
  const secondStart = await runSubAgent('B');
  const subAgentIds = [firstStart.sub_agent_id, secondStart.sub_agent_id].filter(Boolean);
  const terminal = (task) => {
    const status = task?.status;
    return Boolean(status) && status !== 'Running' && status !== 'Pending';
  };

  let observed = null;
  let tasks = [];
  const deadline = started + timeoutMs;
  while (Date.now() < deadline) {
    const claims = await invoke('vanta_claims', { dir: repo });
    const conflicts = (claims.conflicts ?? []).filter(
      (row) => typeof row.path === 'string' && row.path.endsWith('shared.txt'),
    );
    if (conflicts.length > 0) observed = conflicts;
    tasks = await Promise.all(
      subAgentIds.map((id) => invoke('swarm_get_sub_agent_task', { dir: repo, subAgentId: id })),
    );
    if (observed && tasks.length > 0 && tasks.every(terminal)) break;
    if (!observed && tasks.length > 0 && tasks.every(terminal)) {
      // Give the world claim a moment to settle, then take one last look.
      await new Promise((resolve) => setTimeout(resolve, 500));
      const finalClaims = await invoke('vanta_claims', { dir: repo });
      const finalConflicts = (finalClaims.conflicts ?? []).filter(
        (row) => typeof row.path === 'string' && row.path.endsWith('shared.txt'),
      );
      if (finalConflicts.length > 0) observed = finalConflicts;
      break;
    }
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  results.conflicts = observed ?? [];
  results.outcomes = tasks.map((task) => ({
    status: task?.status,
    error: task?.result?.error ?? null,
    summary: task?.result?.summary ?? null,
    turns: task?.result?.turns_used ?? null,
    files: task?.result?.modified_files ?? [],
  }));

  check(
    'same-file-reservation-conflict',
    observed !== null,
    observed ? JSON.stringify(observed) : 'no conflict observed in vanta_claims',
  );
  let finalText = '';
  try {
    finalText = readFileSync(join(repo, 'shared.txt'), 'utf8').trim();
  } catch {
    /* missing */
  }
  check(
    'one-writer-wins',
    finalText === 'A' || finalText === 'B',
    JSON.stringify(finalText),
  );
  check(
    'both-agents-finished',
    tasks.length === 2 && tasks.every(terminal),
    JSON.stringify(results.outcomes),
  );
} catch (error) {
  results.error = error instanceof Error ? error.stack || error.message : String(error);
  check('claim-eval-runs', false, results.error);
} finally {
  for (const rule of addedRules) {
    await invoke('permission_remove_rule', rule).catch(() => {});
  }
}

results.passed = results.assertions.every((row) => row.pass) && !results.error;
writeFileSync(reportPath, JSON.stringify(results, null, 2));
console.log(`RESULT ${results.passed ? 'PASS' : 'FAIL'} (${results.assertions.filter((row) => row.pass).length}/${results.assertions.length})`);
console.log('REPORT', reportPath);
process.exit(results.passed ? 0 : 1);
