/**
 * Concurrent multi-project harness eval.
 *
 * Starts three harness sessions in three different repositories at the same
 * time, one of which dispatches a supervised `delegate_task` worker, then runs a
 * fourth session in an isolated worktree and merges it back. It asserts:
 *
 *   - all projects make progress simultaneously (started/ended intervals overlap);
 *   - each repo only changes its own expected files, even though A and B use the
 *     same file name (`app.py`) and the same test name (`test_app.py`);
 *   - the supervised worker completes and writes only into its own project;
 *   - the world snapshot for each project lists only that project's sessions;
 *   - a worktree change stays out of the main checkout until merge-back, then
 *     lands there and the worktree is cleaned up.
 *
 * Prerequisites are the same as `loop-eval.mjs`: app running with WebView2 CDP
 * on 9222. Provider/model come from HARU_EVAL_PROVIDER / HARU_EVAL_MODEL.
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
const provider = process.env.HARU_EVAL_PROVIDER || 'deepseek';
const model = process.env.HARU_EVAL_MODEL || 'deepseek-chat';
const taskTimeoutMs = Number(process.env.EVAL_TASK_TIMEOUT_MS ?? 480000);
const maxTurns = Number(process.env.EVAL_MAX_TURNS ?? 20);
const root = mkdtempSync(join(tmpdir(), 'haru-concurrent-'));
const reportPath = join(root, 'report.json');

function repo(name, files) {
  const dir = join(root, name);
  mkdirSync(dir, { recursive: true });
  const all = {
    '.gitignore': '.haru/\n__pycache__/\n*.pyc\n',
    ...files,
  };
  for (const [relative, body] of Object.entries(all)) {
    const full = join(dir, relative);
    mkdirSync(join(full, '..'), { recursive: true });
    writeFileSync(full, body);
  }
  execFileSync('git', ['init', '-q'], { cwd: dir });
  execFileSync('git', ['config', 'user.email', 'eval@haru.local'], { cwd: dir });
  execFileSync('git', ['config', 'user.name', 'Haru Concurrent'], { cwd: dir });
  execFileSync('git', ['add', '-A'], { cwd: dir });
  execFileSync('git', ['commit', '-q', '-m', 'baseline'], { cwd: dir });
  return dir;
}

function git(dir, args) {
  return execFileSync('git', args, { cwd: dir, encoding: 'utf8' }).trim();
}

function changed(dir) {
  return git(dir, ['status', '--porcelain'])
    .split('\n')
    .map((line) => line.trim())
    .filter(Boolean)
    .filter((line) => !line.includes('__pycache__'));
}

function hashFile(file) {
  return createHash('sha256').update(readFileSync(file)).digest('hex');
}

function runPythonTest(dir) {
  try {
    execFileSync('python', ['-m', 'unittest', '-q'], { cwd: dir, stdio: 'pipe' });
    return { pass: true, detail: 'tests pass' };
  } catch (error) {
    return { pass: false, detail: String(error.stderr || error).slice(0, 800) };
  }
}

const testA =
  'import unittest\nfrom app import add\n\nclass T(unittest.TestCase):\n' +
  '    def test_add(self):\n        self.assertEqual(add(2, 3), 5)\n' +
  '        self.assertEqual(add(-1, 1), 0)\n\nif __name__ == "__main__":\n    unittest.main()\n';
const testB =
  'import unittest\nfrom app import label\n\nclass T(unittest.TestCase):\n' +
  '    def test_label(self):\n        self.assertEqual(label(), "iso-b")\n\n' +
  'if __name__ == "__main__":\n    unittest.main()\n';

const repoA = repo('iso-a', {
  'app.py': 'def add(a, b):\n    return a - b\n',
  'test_app.py': testA,
});
const repoB = repo('iso-b', {
  'app.py': 'def label():\n    raise NotImplementedError\n',
  'test_app.py': testB,
});
const repoC = repo('iso-c', {
  'app.py': 'VALUE = "iso-c"\n',
  'test_app.py':
    'import unittest\nfrom app import VALUE\n\nclass T(unittest.TestCase):\n' +
    '    def test_value(self):\n        self.assertEqual(VALUE, "iso-c")\n\n' +
    'if __name__ == "__main__":\n    unittest.main()\n',
});
const repoW = repo('wt', {
  'app.py': 'def value():\n    return 1\n',
  'test_app.py':
    'import unittest\nfrom app import value\n\nclass T(unittest.TestCase):\n' +
    '    def test_value(self):\n        self.assertEqual(value(), 2)\n\n' +
    'if __name__ == "__main__":\n    unittest.main()\n',
});

const browser = await chromium.connectOverCDP(CDP);
async function waitFor(fn, timeout = 60000, label = 'condition') {
  const started = Date.now();
  while (Date.now() - started < timeout) {
    const value = await fn();
    if (value) return value;
    await new Promise((resolve) => setTimeout(resolve, 400));
  }
  throw new Error(`timed out waiting for ${label}`);
}
const agent = await waitFor(async () => {
  for (const context of browser.contexts()) {
    for (const page of context.pages()) {
      if (/agent\.html/i.test(page.url())) return page;
    }
  }
  return null;
}, 60000, 'agent page');
const invoke = (command, args = {}) =>
  agent.evaluate(
    ({ command, args }) => window.__TAURI_INTERNALS__.invoke(command, args),
    { command, args },
  );

const permissionActions = [
  'write_to_file',
  'apply_patch',
  'apply_multi_patch',
  'edit_lines',
  'run_command',
  'create_directory',
  'delete_file',
  'delegate_task',
  'save_memory_item',
];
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

const results = { root, generatedAt: new Date().toISOString(), provider, model, sessions: [], assertions: [] };
const assert = (name, pass, detail) => {
  results.assertions.push({ name, pass, detail });
  return pass;
};

async function startTask(label, dir, prompt, options = {}) {
  const threadId = `concurrent-${label}-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
  const sessionId = await invoke('harness_start_task', {
    opts: {
      dir,
      prompt,
      provider,
      model,
      mode: 'build',
      max_turns: maxTurns,
      fresh: true,
      auto_approve_plan: true,
      thread_id: threadId,
      ...options,
    },
  });
  return { label, dir, threadId, sessionId, firstRunningAt: null, finishedAt: null, state: null };
}

async function waitSession(session, timeout = taskTimeoutMs) {
  const started = Date.now();
  while (Date.now() - started < timeout) {
    const state = await invoke('harness_get_session', { sessionId: session.sessionId });
    if (state?.plan_pending) {
      await invoke('harness_approve_plan', { sessionId: session.sessionId });
    }
    if (state?.status === 'running' && !session.firstRunningAt) {
      session.firstRunningAt = Date.now();
    }
    if (state && !['running', 'queued'].includes(state.status)) {
      session.finishedAt = Date.now();
      session.state = state;
      return state;
    }
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
  session.finishedAt = Date.now();
  session.state = { status: 'timeout', error: 'timed out' };
  return session.state;
}

try {
  // Three projects at once.
  const [a, b, c] = await Promise.all([
    startTask(
      'a',
      repoA,
      'Fix add(a, b) in app.py so every test passes. Do not edit, weaken or delete the tests. Run the test suite, then finish and report the command and result.',
    ),
    startTask(
      'b',
      repoB,
      'Implement label() in app.py so it returns exactly "iso-b" and every test passes. Do not edit, weaken or delete the tests. Run the test suite, then finish.',
    ),
    startTask(
      'c',
      repoC,
      'Call delegate_task exactly once with title "iso-c worker" and task ' +
        '"Create worker.txt in this project containing exactly the text: supervised". ' +
        'Do not create worker.txt yourself. After the tool returns the dispatch id, reply with it and finish.',
    ),
  ]);
  results.sessions.push(a, b, c);
  const startedAt = Date.now();
  const [stateA, stateB, stateC] = await Promise.all([
    waitSession(a),
    waitSession(b),
    waitSession(c),
  ]);
  results.parallel = {
    startedMs: startedAt,
    endedMs: Date.now(),
    states: [stateA.status, stateB.status, stateC.status],
  };

  const overlapStart = Math.max(...[a, b, c].map((s) => s.firstRunningAt ?? startedAt));
  const overlapEnd = Math.min(...[a, b, c].map((s) => s.finishedAt ?? Date.now()));
  assert(
    'sessions-overlap',
    overlapStart < overlapEnd,
    `overlap ${overlapEnd - overlapStart}ms (start ${overlapStart}, end ${overlapEnd})`,
  );

  // Same-named files never leak across projects.
  const verifyA = runPythonTest(repoA);
  const verifyB = runPythonTest(repoB);
  const testAUnchanged = hashFile(join(repoA, 'test_app.py')) === createHash('sha256').update(testA).digest('hex');
  const testBUnchanged = hashFile(join(repoB, 'test_app.py')) === createHash('sha256').update(testB).digest('hex');
  const changesA = changed(repoA);
  const changesB = changed(repoB);
  const changesC = changed(repoC);
  assert(
    'project-a-pass',
    stateA.status === 'completed' && verifyA.pass && testAUnchanged,
    `${stateA.status}; ${verifyA.detail}; tests unchanged=${testAUnchanged}`,
  );
  assert(
    'project-b-pass',
    stateB.status === 'completed' && verifyB.pass && testBUnchanged,
    `${stateB.status}; ${verifyB.detail}; tests unchanged=${testBUnchanged}`,
  );
  assert(
    'project-a-only-own-file',
    changesA.every((line) => line.endsWith('app.py')) && !changesA.some((line) => line.includes('worker.txt')),
    JSON.stringify(changesA),
  );
  assert(
    'project-b-only-own-file',
    changesB.every((line) => line.endsWith('app.py')) && !changesB.some((line) => line.includes('worker.txt')),
    JSON.stringify(changesB),
  );
  assert(
    'project-c-app-untouched',
    !changesC.some((line) => line.includes('app.py')),
    JSON.stringify(changesC),
  );

  // The supervised worker must complete and write into its own project only.
  const board = await waitFor(async () => {
    const value = await invoke('supervision_board', { projectDir: repoC });
    if (value?.dispatches?.some((dispatch) => dispatch.status === 'completed')) return value;
    if (value?.dispatches?.some((dispatch) => dispatch.status === 'failed')) return value;
    return null;
  }, 600000, 'supervised dispatch');
  const dispatch = board.dispatches.find((row) => row.status === 'completed')
    ?? board.dispatches.find((row) => row.status === 'failed');
  const workerPath = join(repoC, 'worker.txt');
  const workerText = (() => {
    try {
      return readFileSync(workerPath, 'utf8').trim();
    } catch {
      return null;
    }
  })();
  assert(
    'supervised-worker-completed',
    dispatch?.status === 'completed' && workerText === 'supervised',
    `dispatch=${dispatch?.status ?? 'none'} worker=${JSON.stringify(workerText)}`,
  );

  // World state is project-scoped: every session in A's snapshot must be A's.
  const worldA = await invoke('world_get_state', { dir: repoA });
  const dirsA = new Set((worldA.sessions ?? []).map((session) => session.dir));
  assert(
    'world-is-project-scoped',
    [...dirsA].every((dir) => dir === repoA),
    JSON.stringify([...dirsA]),
  );

  // Worktree: isolated write, review diff, then merge back.
  const trusted = await invoke('add_project', { path: repoW, trusted: true });
  const wtThread = `concurrent-wt-${Date.now()}`;
  const worktree = await invoke('harness_worktree_create', {
    threadId: wtThread,
    projectDir: repoW,
  });
  const wtSession = await startTask(
    'wt',
    repoW,
    'Change value() in app.py so it returns 2 and the tests pass. Do not commit.',
    { worktree: worktree.worktree_dir, thread_id: wtThread },
  );
  results.sessions.push(wtSession);
  const wtState = await waitSession(wtSession);
  const mainBeforeMerge = readFileSync(join(repoW, 'app.py'), 'utf8');
  const wtAfter = readFileSync(join(worktree.worktree_dir, 'app.py'), 'utf8');
  const mainCleanBeforeMerge = changed(repoW).length === 0;
  assert(
    'worktree-isolated',
    wtState.status === 'completed' && mainBeforeMerge.includes('return 1') && wtAfter.includes('return 2') && mainCleanBeforeMerge,
    `main=${JSON.stringify(mainBeforeMerge.trim())} worktree=${JSON.stringify(wtAfter.trim())} main_clean=${mainCleanBeforeMerge}`,
  );
  const diff = await invoke('harness_thread_diff', { threadId: wtThread });
  assert(
    'worktree-diff-shows-change',
    (diff.files ?? []).some((file) => file.path.endsWith('app.py')),
    JSON.stringify((diff.files ?? []).map((file) => file.path)),
  );

  // The worktree must be clean for merge-back; stage whatever the agent left.
  try {
    git(worktree.worktree_dir, ['add', '-A']);
    git(worktree.worktree_dir, ['commit', '-q', '-m', 'concurrent eval change']);
  } catch {
    /* already committed */
  }
  const baseBranch = git(repoW, ['rev-parse', '--abbrev-ref', 'HEAD']);
  const merged = await invoke('harness_worktree_merge_back', {
    threadId: wtThread,
    baseBranch,
    strategy: 'merge',
    cleanup: true,
    deleteBranch: true,
  });
  const mainAfterMerge = readFileSync(join(repoW, 'app.py'), 'utf8');
  assert(
    'worktree-merged-back',
    merged.status === 'merged' && mainAfterMerge.includes('return 2'),
    `merge=${merged.status}; main=${JSON.stringify(mainAfterMerge.trim())}`,
  );

  // Cleanup the temporary project registration; the repos themselves are temp.
  if (trusted?.id) await invoke('remove_project', { id: trusted.id }).catch(() => {});
} catch (error) {
  results.error = error instanceof Error ? error.stack || error.message : String(error);
} finally {
  for (const rule of addedRules) {
    await invoke('permission_remove_rule', rule).catch(() => {});
  }
}

results.passed = results.assertions.every((row) => row.pass) && !results.error;
writeFileSync(reportPath, JSON.stringify(results, null, 2));
console.log('ASSERTION\tPASS\tDETAIL');
for (const row of results.assertions) {
  console.log(`${row.name}\t${row.pass ? 'PASS' : 'FAIL'}\t${row.detail}`);
}
if (results.error) console.log('ERROR', results.error.split('\n')[0]);
console.log('SESSIONS', results.sessions.map((s) => `${s.label}:${s.state?.status}`).join(' '));
console.log('REPORT', reportPath);
process.exit(results.passed ? 0 : 1);
