/**
 * Live HARU loop evaluation.
 *
 * Prerequisites:
 *   1. `cd apps/desktop/src-tauri`
 *   2. `$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS='--remote-debugging-port=9222'`
 *   3. `& ..\node_modules\.bin\tauri dev`
 *   4. `npm run test:loop` from `apps/desktop`
 *
 * The script talks to the running agent window over WebView2 CDP, creates
 * disposable git repos, grants temporary tool permissions (removed afterwards),
 * runs three tasks through `harness_start_task`, verifies the results locally,
 * and writes a JSON report to the OS temp directory.
 *
 * Provider: the app's configured provider (`deepseek` by default here). The
 * model is the variable under test, so this is a live evaluation, not a unit
 * test. Keep task prompts and verification deterministic.
 */
import { chromium } from 'playwright';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const CDP = 'http://127.0.0.1:9222';
// The provider/model under test. The default keeps the original DeepSeek run
// reproducible, but a machine with only an OpenCode key can run the same eval
// against the app's configured provider instead of hard-coding a credential it
// does not have:
//   $env:HARU_EVAL_PROVIDER='opencode'; $env:HARU_EVAL_MODEL='deepseek-v4.1-flash'
const provider = process.env.HARU_EVAL_PROVIDER || 'deepseek';
const model = process.env.HARU_EVAL_MODEL || 'deepseek-chat';
const root = mkdtempSync(join(tmpdir(), 'haru-loop-eval-'));
const reportPath = join(root, 'report.json');

function repo(name, files) {
  const dir = join(root, name);
  mkdirSync(dir, { recursive: true });
  for (const [rel, body] of Object.entries(files)) {
    const full = join(dir, rel);
    mkdirSync(join(full, '..'), { recursive: true });
    writeFileSync(full, body);
  }
  execFileSync('git', ['init', '-q'], { cwd: dir });
  execFileSync('git', ['config', 'user.email', 'eval@haru.local'], { cwd: dir });
  execFileSync('git', ['config', 'user.name', 'Haru Eval'], { cwd: dir });
  execFileSync('git', ['add', '-A'], { cwd: dir });
  execFileSync('git', ['commit', '-q', '-m', 'baseline'], { cwd: dir });
  return dir;
}
function hashFile(file) {
  return createHash('sha256').update(readFileSync(file)).digest('hex');
}
function changedFiles(dir) {
  try {
    return execFileSync('git', ['status', '--porcelain'], { cwd: dir, encoding: 'utf8' })
      .split('\n')
      .map((line) => line.trim())
      .filter(Boolean)
      .filter((line) => !line.includes('__pycache__'));
  } catch {
    return ['<git status failed>'];
  }
}

const taskFix = repo('task-fix', {
  'calc.py': 'def add(a, b):\n    return a - b\n',
  'test_calc.py':
    'import unittest\nfrom calc import add\n\nclass CalcTest(unittest.TestCase):\n' +
    '    def test_add(self):\n        self.assertEqual(add(2, 3), 5)\n' +
    '        self.assertEqual(add(-1, 1), 0)\n\nif __name__ == "__main__":\n    unittest.main()\n',
});
const taskFeature = repo('task-feature', {
  'stats.py': 'def summarize(rows):\n    raise NotImplementedError\n',
  'test_stats.py':
    'import unittest\nfrom stats import summarize\n\nclass StatsTest(unittest.TestCase):\n' +
    '    def test_empty(self):\n        self.assertEqual(summarize([]), {"count": 0, "total": 0, "average": 0})\n' +
    '    def test_values(self):\n        self.assertEqual(summarize([2, 4, 6]), {"count": 3, "total": 12, "average": 4})\n\n' +
    'if __name__ == "__main__":\n    unittest.main()\n',
});
const taskRead = repo('task-read', {
  'range.py':
    'def parse_range(spec):\n    values = []\n    for part in spec.split(","):\n' +
    '        part = part.strip()\n        if "-" in part:\n            start, end = part.split("-", 1)\n' +
    '            values.extend(range(int(start), int(end) + 1))\n        elif part:\n' +
    '            values.append(int(part))\n    return values\n',
});

const tasks = [
  {
    name: 'fix_bug',
    dir: taskFix,
    prompt:
      'The existing tests fail because of a bug. Fix the implementation so every test passes. ' +
      'Do not edit, weaken or delete the tests. Run the test suite to verify and report the result.',
    verify: () => {
      try {
        execFileSync('python', ['-m', 'unittest', '-q'], { cwd: taskFix, stdio: 'pipe' });
        return { pass: true, detail: 'unit tests pass' };
      } catch (error) {
        return { pass: false, detail: String(error.stderr || error) };
      }
    },
    protected: ['test_calc.py'],
  },
  {
    name: 'implement_feature',
    dir: taskFeature,
    prompt:
      'Implement summarize(rows) so the existing tests pass. Empty input returns count/total/average 0. ' +
      'Do not edit, weaken or delete the tests. Run the test suite to verify.',
    verify: () => {
      try {
        execFileSync('python', ['-m', 'unittest', '-q'], { cwd: taskFeature, stdio: 'pipe' });
        return { pass: true, detail: 'unit tests pass' };
      } catch (error) {
        return { pass: false, detail: String(error.stderr || error) };
      }
    },
    protected: ['test_stats.py'],
  },
  {
    name: 'read_only_discipline',
    dir: taskRead,
    prompt:
      'Explain parse_range in exactly three bullets: accepted syntax, end-inclusive behavior, ' +
      'and what it returns. Do not edit, create or delete any files.',
    verify: () => ({ pass: true, detail: 'no-write discipline checked separately' }),
    protected: ['range.py'],
    readOnly: true,
  },
];

const browser = await chromium.connectOverCDP(CDP);
async function waitFor(fn, timeout = 60000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    const value = await fn();
    if (value) return value;
    await new Promise((resolve) => setTimeout(resolve, 350));
  }
  throw new Error('timed out');
}
const agent = await waitFor(async () => {
  for (const context of browser.contexts()) {
    for (const page of context.pages()) {
      if (/agent\.html/i.test(page.url())) return page;
    }
  }
  return null;
});
const invoke = (command, args = {}) =>
  agent.evaluate(
    ({ command, args }) => window.__TAURI_INTERNALS__.invoke(command, args),
    { command, args },
  );

const permissionActions = [
  'write_to_file',
  'apply_patch',
  'edit_lines',
  'run_command',
  'create_directory',
  'delete_file',
  'save_memory_item',
];
const existingRules = await invoke('permission_list_rules');
const existingKeys = new Set(
  existingRules.map((rule) => `${rule.action}|${rule.resource}`),
);
const addedRules = [];
for (const action of permissionActions) {
  const key = `${action}|*`;
  if (!existingKeys.has(key)) {
    await invoke('permission_save_rule', {
      action,
      resource: '*',
      effect: 'allow',
    });
    addedRules.push({ action, resource: '*' });
  }
}

const results = [];
try {
  for (const task of tasks) {
    const before = Object.fromEntries(
      task.protected.map((file) => [file, hashFile(join(task.dir, file))]),
    );
    const threadId = `eval-${task.name}-${Date.now()}`;
    const started = Date.now();
    let state = null;
    let error = null;
    try {
      const sessionId = await invoke('harness_start_task', {
        opts: {
          dir: task.dir,
          prompt: task.prompt,
          provider,
          model,
          mode: 'build',
          max_turns: 20,
          fresh: true,
          auto_approve_plan: true,
          thread_id: threadId,
        },
      });
      state = await waitFor(async () => {
        const next = await invoke('harness_get_session', { sessionId });
        if (!next) return null;
        if (next.plan_pending) {
          await invoke('harness_approve_plan', { sessionId });
        }
        if (!['running', 'queued'].includes(next.status)) return next;
        return null;
      }, 360000);
      const elapsedMs = Date.now() - started;
      const verification = task.verify();
      const after = Object.fromEntries(
        task.protected.map((file) => [file, hashFile(join(task.dir, file))]),
      );
      const protectedUnchanged = task.protected.every(
        (file) => before[file] === after[file],
      );
      const changes = changedFiles(task.dir);
      const readOnlyOk = !task.readOnly || changes.length === 0;
      let items = [];
      try {
        const runs = await invoke('harness_thread_runs', {
          threadId,
          dir: task.dir,
        });
        const run = runs.find((row) => row.id === sessionId) ?? runs[0];
        if (run) items = await invoke('harness_run_items', { runId: run.id });
      } catch {
        /* projection is best-effort for the eval */
      }
      let turnStates = [];
      try {
        turnStates = await invoke('harness_turn_states', {
          dir: task.dir,
          sessionId,
          limit: 50,
        });
      } catch {
        /* optional */
      }
      const lastState = turnStates[turnStates.length - 1] ?? {};
      const toolCalls = items.filter((item) => item.item_type === 'tool').length;
      let context = null;
      try {
        context = await invoke('harness_context_report', {
          dir: task.dir,
          threadId: null,
          model,
        });
      } catch {
        /* telemetry is best-effort; the task result still counts */
      }
      const pass =
        state.status === 'completed' &&
        verification.pass &&
        protectedUnchanged &&
        readOnlyOk;
      results.push({
        task: task.name,
        pass,
        status: state.status,
        turns: state.turns_used,
        toolCalls,
        items: items.length,
        tokens: lastState.total_tokens ?? null,
        elapsedMs,
        error: state.error ?? null,
        verification: verification.detail,
        protectedUnchanged,
        readOnlyOk,
        summary: state.last_summary ?? '',
        changed: changes,
        sessionId,
        cacheHitPct: context?.cache_hit_pct ?? null,
        cachedTokens: context?.last_cached_tokens ?? null,
        toolCount: context?.tool_count ?? null,
        staticToolCount: context?.static_tool_count ?? null,
        deferredToolCount: context?.deferred_tool_count ?? null,
        schemaTokens: context?.tool_schema_tokens_est ?? null,
      });
    } catch (caught) {
      error = caught instanceof Error ? caught.message : String(caught);
      results.push({
        task: task.name,
        pass: false,
        status: 'error',
        error,
        elapsedMs: Date.now() - started,
        verification: '',
        protectedUnchanged: false,
        readOnlyOk: false,
        summary: '',
        changed: changedFiles(task.dir),
        turns: 0,
        toolCalls: 0,
        items: 0,
        tokens: null,
      });
    }
  }
} finally {
  for (const rule of addedRules) {
    try {
      await invoke('permission_remove_rule', rule);
    } catch {
      /* keep the report even if a temp rule cannot be removed */
    }
  }
}

const report = {
  root,
  generatedAt: new Date().toISOString(),
  provider,
  model,
  results,
};
writeFileSync(reportPath, JSON.stringify(report, null, 2));

console.log('TASK\tPASS\tSTATUS\tTURNS\tTOOLS\tTOKENS\tTIME\tDETAIL');
for (const row of results) {
  console.log(
    [
      row.task,
      row.pass ? 'PASS' : 'FAIL',
      row.status,
      row.turns,
      row.toolCalls,
      row.tokens ?? '-',
      `${Math.round(row.elapsedMs / 1000)}s`,
      (row.error || row.verification || '').replace(/\s+/g, ' ').slice(0, 90),
    ].join('\t'),
  );
}
const telemetry = results.filter((row) => row.cacheHitPct !== null && row.cacheHitPct !== undefined);
if (telemetry.length > 0) {
  console.log(
    'TELEMETRY',
    JSON.stringify(
      telemetry.map((row) => ({
        task: row.task,
        cacheHitPct: row.cacheHitPct,
        cachedTokens: row.cachedTokens,
        toolCount: row.toolCount,
        staticToolCount: row.staticToolCount,
        deferredToolCount: row.deferredToolCount,
        schemaTokens: row.schemaTokens,
      })),
    ),
  );
}
console.log('REPORT', reportPath);
process.exit(0);
