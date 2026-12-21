/**
 * Live durable-turn-claim recovery test.
 *
 * Creates a disposable project, completes one trivial session (which creates
 * the project DB), injects a stale `stage=provider` claim, then calls
 * `harness_recover_turns`. The recovery must resume the same session id from
 * the stored history and the guarded run must settle the row.
 *
 * Prereqs: app running with WebView2 CDP on 9222.
 */
import { chromium } from 'playwright';
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const CDP = 'http://127.0.0.1:9222';
const provider = process.env.HARU_EVAL_PROVIDER || 'opencode-go';
const model = process.env.HARU_EVAL_MODEL || 'deepseek-v4.1-flash';
const root = mkdtempSync(join(tmpdir(), 'haru-crash-eval-'));
const repo = join(root, 'crash-repo');
mkdirSync(repo, { recursive: true });
writeFileSync(join(repo, 'README.md'), 'crash recovery fixture\n');
writeFileSync(join(repo, '.gitignore'), '.haru/\n');
execFileSync('git', ['init', '-q'], { cwd: repo });
execFileSync('git', ['config', 'user.email', 'eval@haru.local'], { cwd: repo });
execFileSync('git', ['config', 'user.name', 'Haru Crash Eval'], { cwd: repo });
execFileSync('git', ['add', '-A'], { cwd: repo });
execFileSync('git', ['commit', '-q', '-m', 'baseline'], { cwd: repo });

const sql = join(root, 'claim.py');
writeFileSync(
  sql,
  `import json, sqlite3, sys\n` +
    `db, mode, payload = sys.argv[1], sys.argv[2], sys.argv[3]\n` +
    `conn = sqlite3.connect(db, timeout=15)\n` +
    `conn.execute('PRAGMA busy_timeout=15000')\n` +
    `if mode == 'insert':\n` +
    `    row = json.loads(payload)\n` +
    `    conn.execute(\n` +
    `        'INSERT OR REPLACE INTO harness_turn_claims '\n` +
    `        '(session_id, thread_id, dir, prompt, history_json, provider, model, mode, worktree, '\n` +
    `        ' turns_used, total_tokens, stage, status, started_at_ms, updated_at_ms) '\n` +
    `        'VALUES (?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)',\n` +
    `        (row['session_id'], row.get('thread_id'), row['dir'], row['prompt'], row['history_json'],\n` +
    `         row.get('provider'), row.get('model'), row.get('mode'), row.get('worktree'), 0, 0,\n` +
    `         'provider', 'running', row['started_at_ms'], row['updated_at_ms']))\n` +
    `    conn.commit()\n` +
    `    print('inserted')\n` +
    `else:\n` +
    `    print(conn.execute('SELECT status, stage FROM harness_turn_claims WHERE session_id = ?', (payload,)).fetchone())\n`,
);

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

function projectDbFor(dir) {
  const projects = join(process.env.APPDATA || '', 'com.aethlon.haru', 'projects');
  const target = dir.toLowerCase();
  for (const name of readFileSafe(projects)) {
    const file = join(projects, name, 'project_info.json');
    if (!existsSync(file)) continue;
    try {
      const info = JSON.parse(readFileSync(file, 'utf8'));
      if (String(info.path || '').toLowerCase() === target) {
        return join(projects, name, 'haru.db');
      }
    } catch {
      /* not a project */
    }
  }
  return null;
}
function readFileSafe(path) {
  try {
    return execFileSync('cmd', ['/c', 'dir', '/b', path], { encoding: 'utf8' })
      .split(/\r?\n/)
      .map((line) => line.trim())
      .filter(Boolean);
  } catch {
    return [];
  }
}

const results = { root, generatedAt: new Date().toISOString(), provider, model, assertions: [] };
const check = (name, pass, detail) => {
  results.assertions.push({ name, pass, detail });
  console.log(`${name}\t${pass ? 'PASS' : 'FAIL'}\t${detail}`);
};

try {
  const seed = await invoke('harness_start_task', {
    opts: {
      dir: repo,
      prompt: 'Reply with exactly: ready. Do not call any tools.',
      provider,
      model,
      mode: 'build',
      max_turns: 2,
      fresh: true,
      auto_approve_plan: true,
    },
  });
  const seeded = await waitFor(
    async () => {
      const next = await invoke('harness_get_session', { sessionId: seed });
      if (!next) return null;
      if (next.plan_pending) await invoke('harness_approve_plan', { sessionId: seed });
      return ['running', 'queued'].includes(next.status) ? null : next;
    },
    120000,
    'seed session',
  );
  check('seed-session-completed', seeded.status === 'completed', JSON.stringify(seeded.status));

  const db = projectDbFor(repo);
  check('project-db-created', Boolean(db), JSON.stringify(db));
  if (!db) throw new Error('project DB not found after seed session');

  const sessionId = `crash-resume-${Date.now().toString(36)}`;
  const prompt = 'Write the single word resumed to crash.txt. Then finish.';
  const now = Date.now();
  const claim = {
    session_id: sessionId,
    thread_id: sessionId,
    dir: repo,
    prompt,
    history_json: JSON.stringify([{ role: 'user', content: prompt }]),
    provider,
    model,
    mode: 'build',
    worktree: null,
    started_at_ms: now - 60_000,
    updated_at_ms: now - 60_000,
  };
  execFileSync('python', [sql, db, 'insert', JSON.stringify(claim)]);
  check('stale-provider-claim-inserted', true, sessionId);

  const recovery = await invoke('harness_recover_turns', { dir: repo, nowMs: now });
  const resumed = Array.isArray(recovery?.resumed) ? recovery.resumed : [];
  const interrupted = Array.isArray(recovery?.interrupted) ? recovery.interrupted : [];
  check(
    'provider-stage-claim-resumed',
    resumed.some((row) => row.session_id === sessionId),
    JSON.stringify({ resumed, interrupted }),
  );

  const final = await waitFor(
    async () => {
      const next = await invoke('harness_get_session', { sessionId });
      if (!next) return null;
      if (next.plan_pending) await invoke('harness_approve_plan', { sessionId });
      return ['running', 'queued'].includes(next.status) ? null : next;
    },
    180000,
    'resumed session',
  );
  check('resumed-session-completed', final.status === 'completed', JSON.stringify(final.status));

  const stored = execFileSync('python', [sql, db, 'query', sessionId], { encoding: 'utf8' }).trim();
  check('resumed-claim-settled', stored.includes("'settled'"), stored);
} catch (error) {
  check('crash-recovery-eval', false, String(error));
}

results.passed = results.assertions.every((row) => row.pass);
const reportPath = join(root, 'report.json');
writeFileSync(reportPath, JSON.stringify(results, null, 2));
await browser.close();
console.log(`RESULT ${results.passed ? 'PASS' : 'FAIL'} (${results.assertions.filter((r) => r.pass).length}/${results.assertions.length})`);
console.log(`REPORT ${reportPath}`);
process.exit(results.passed ? 0 : 1);
