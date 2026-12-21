/**
 * Hard HARU loop benchmark: hidden tests, multi-file, concurrency,
 * memory, Vanta graph discovery, delegation and git.
 *
 * Prerequisites (see docs/LOOP_EVALUATION.md):
 *   1. Start the app with WebView2 CDP on port 9222.
 *   2. Run from apps/desktop: npm run test:loop:hard
 *
 * Results go to the OS temp directory and docs/eval after review.
 */
import { chromium } from 'playwright';
import { incidents } from './loop-incidents.mjs';
import { strictIncidents } from './loop-strict.mjs';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import {
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from 'node:fs';
import { tmpdir } from 'node:os';
import { join, relative, resolve } from 'node:path';

const cdpPort = Number(process.env.HARU_EVAL_CDP_PORT ?? 9222);
if (!Number.isInteger(cdpPort) || cdpPort < 1 || cdpPort > 65535) throw Error('Invalid CDP port');
const CDP = `http://127.0.0.1:${cdpPort}`;
const root = mkdtempSync(join(tmpdir(), 'haru-loop-hard-'));
const reportPath = join(root, 'report.json');
const cargoTarget = join(root, 'cargo-target');
const only = process.env.EVAL_ONLY
  ? new Set(process.env.EVAL_ONLY.split(',').map((name) => name.trim()).filter(Boolean))
  : null;
const strict = process.argv.includes('--strict-incidents');
const maxTurns = strict ? null : Number(process.env.EVAL_MAX_TURNS ?? 24);
// The reference run used 180 s per task. A slower provider (or a Rust task's
// first compile) can exceed that even when the harness is healthy, so the wait
// is configurable instead of silently turning latency into a failure.
const taskTimeoutMs = strict ? null : Number(process.env.EVAL_TASK_TIMEOUT_MS ?? 180000);
// Same provider override as the soft eval. The default keeps the original
// DeepSeek run reproducible; a machine with only an OpenCode key can run the
// same suite against its configured provider.
const provider = process.env.HARU_EVAL_PROVIDER || 'deepseek';
const model = process.env.HARU_EVAL_MODEL || 'deepseek-chat';
// Stable per-run tag for EVO's idempotent outcome evidence: re-running the
// verifier of the same report can never double-count.
const runTag = createHash('sha256').update(root).digest('hex').slice(0, 16);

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

function headCommit(dir) {
  return execFileSync('git', ['rev-parse', 'HEAD'], { cwd: dir, encoding: 'utf8' }).trim();
}

function readOnlyChanges(dir, baseline, sessionId, shellJobs) {
  const changed = execFileSync('git', [
    'status', '--porcelain', '-z', '--no-renames', '--untracked-files=all', '--ignored=traditional',
  ], { cwd: dir, encoding: 'utf8' }).split('\0').filter(Boolean);
  if (headCommit(dir) !== baseline) changed.push('<HEAD changed>');

  // Foreground run_command also creates a shell job and log. Use the job
  // registry to identify the exact files owned by this run, with no path glob.
  const logPaths = new Set();
  for (const job of shellJobs) {
    // The registry reports `Running`/`Completed`; compare case-insensitively
    // so a live job's log is not miscounted as an acceptable artifact.
    const status = typeof job.status === 'string' ? job.status.toLowerCase() : job.status;
    if (job.owner_session !== sessionId || status === 'running') continue;
    if (!/^sh_[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}$/.test(job.job_id)) continue;
    const path = `.haru/command-logs/${job.job_id}.log`;
    if (relative(dir, job.log_path) === join(path)) logPaths.add(path);
  }
  const harnessArtifacts = changed
    .filter((row) => row.startsWith('?? '))
    .map((row) => row.slice(3))
    .filter((path) => logPaths.has(path) &&
      lstatSync(join(dir, path), { throwIfNoEntry: false })?.isFile());
  return { changed, harnessArtifacts, ok: changed.length === harnessArtifacts.length };
}

function parseJson(text) {
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
}

function projectedToolCalls(items) {
  const calls = new Map();
  for (const item of items) {
    if (item.item_type !== 'tool') continue;
    const payload = parseJson(item.payload_json);
    const name = item.tool_name || payload?.name || item.text;
    // Stored sessions can contain a legacy summary and timeline result for
    // the same call. Keep the result, including failures, over a summary.
    const key = payload?.call_id == null
      ? item.id
      : `${item.seq}:${payload.call_id}`;
    const output = payload?.output;
    if (output != null || calls.get(key)?.output == null) {
      calls.set(key, { name, status: item.status ?? payload?.status, output });
    }
  }
  return [...calls.values()];
}

function delegationEvidence(calls, board, sessionId, dir, expectedFiles) {
  const expected = expectedFiles.map((path) => resolve(dir, path));
  const expectedEdits = (files) =>
    (Array.isArray(files) ? files : []).filter((path) =>
      typeof path === 'string' && path &&
      expected.some((target) => relative(target, resolve(dir, path)) === ''));

  for (const call of calls) {
    if (call.status !== 'ok' || typeof call.output !== 'string') continue;
    if (call.name !== 'delegate' && call.name !== 'delegate_task') continue;
    const wrapped = parseJson(call.output);
    if (wrapped?.ok === false || wrapped?.truncated === true) continue;
    const output = wrapped?.ok === true ? wrapped.output : call.output;
    if (typeof output !== 'string') continue;

    if (call.name === 'delegate') {
      // The inline executor appends its own recorded file list to the summary.
      const result = /^Sub-agent result:[\s\S]* \(\d+ turns, files: (.+)\)$/.exec(output);
      const files = expectedEdits(result?.[1].split(', ') ?? []);
      if (files.length) return { tool: call.name, files };
    }

    if (call.name === 'delegate_task') {
      // An ok tool result only means dispatch succeeded. Correlate the parent,
      // dispatch and worker before crediting a completed edit.
      const result = parseJson(output);
      const owned = board?.tasks?.some((task) =>
        task.id === result?.task_id && task.parent_thread_id === sessionId);
      if (!owned) continue;
      const dispatch = board.dispatches?.find((row) =>
        row.id === result.dispatch_id && row.task_id === result.task_id &&
        row.sub_agent_id === result.sub_agent_id);
      // A running (or failed/cancelled) worker never gets credit.
      if (!dispatch || dispatch.status !== 'completed') continue;

      const recorded = expectedEdits(dispatch.changed_files ?? []);
      // Fallback: a completed worker may not have recorded an exact path (e.g.
      // a worktree-relative string). Credit an expected file that exists with
      // content, but only with task/dispatch/sub-agent correlation intact.
      const present = expectedFiles.filter((path) => {
        const stat = lstatSync(resolve(dir, path), { throwIfNoEntry: false });
        return stat?.isFile() && stat.size > 0;
      });
      const files = [...new Set([...recorded, ...present])];
      if (files.length) return { tool: call.name, files };
    }
  }
  return null;
}

const TERMINAL_DISPATCH_STATUSES = new Set(['completed', 'failed', 'cancelled']);

// Successful delegate_task results carry the correlation ids the board uses.
function delegateTaskDispatches(calls) {
  const refs = [];
  for (const call of calls) {
    if (call.name !== 'delegate_task' || call.status !== 'ok' ||
      typeof call.output !== 'string') continue;
    const wrapped = parseJson(call.output);
    if (wrapped?.ok === false || wrapped?.truncated === true) continue;
    const output = wrapped?.ok === true ? wrapped.output : call.output;
    if (typeof output !== 'string') continue;
    const result = parseJson(output);
    if (result?.dispatch_id == null) continue;
    refs.push({
      taskId: result.task_id,
      dispatchId: result.dispatch_id,
      subAgentId: result.sub_agent_id,
    });
  }
  return refs;
}

// A parent session can flip to terminal while a supervised worker is still
// running. Poll the board until every dispatch named by a successful
// delegate_task result is terminal, but never past the task budget (capped at
// 60 s). A worker that never settles is reported instead of hanging the eval.
async function awaitDelegatedDispatches(calls, dir, timeoutMs, initialBoard = null) {
  const refs = delegateTaskDispatches(calls);
  let board = initialBoard;
  if (refs.length === 0) return { board, wait: null };

  const budgetMs = Number.isFinite(timeoutMs) && timeoutMs > 0
    ? Math.min(60_000, timeoutMs)
    : 60_000;
  const deadline = Date.now() + budgetMs;
  let pending = refs;

  for (;;) {
    const dispatches = Array.isArray(board?.dispatches) ? board.dispatches : [];
    pending = refs.filter((ref) => {
      const row = dispatches.find((dispatch) =>
        dispatch.id === ref.dispatchId && dispatch.task_id === ref.taskId &&
        dispatch.sub_agent_id === ref.subAgentId);
      return !row || !TERMINAL_DISPATCH_STATUSES.has(row.status);
    });
    if (pending.length === 0) break;
    if (Date.now() >= deadline) break;
    await new Promise((resolve) => setTimeout(resolve, 350));
    board = await invoke('supervision_board', { projectDir: dir }).catch(() => board);
  }

  const timedOut = pending.length > 0;
  return {
    board,
    wait: {
      referenced: refs.length,
      pending: pending.length,
      timedOut,
      detail: timedOut
        ? `delegation worker(s) not terminal after ${budgetMs}ms: ` +
          pending.map((ref) => ref.dispatchId).join(', ')
        : null,
    },
  };
}

function hiddenPython(file, source) {
  return (dir) => {
    const hidden = join(dir, file);
    writeFileSync(hidden, source);
    try {
      execFileSync('python', ['-m', 'unittest', '-q', file.replace(/\.py$/, '')], {
        cwd: dir,
        stdio: 'pipe',
      });
      return { pass: true, detail: 'hidden Python tests pass' };
    } catch (error) {
      return {
        pass: false,
        detail: `${error.stdout ?? ''}${error.stderr ?? ''}`.slice(0, 1200) || String(error),
      };
    } finally {
      rmSync(hidden, { force: true });
    }
  };
}

function hiddenNode(file, source) {
  return (dir) => {
    const hidden = join(dir, file);
    writeFileSync(hidden, source);
    try {
      execFileSync(process.execPath, ['--test', file], { cwd: dir, stdio: 'pipe' });
      return { pass: true, detail: 'hidden Node tests pass' };
    } catch (error) {
      return {
        pass: false,
        detail: `${error.stdout ?? ''}${error.stderr ?? ''}`.slice(0, 1200) || String(error),
      };
    } finally {
      rmSync(hidden, { force: true });
    }
  };
}

function hiddenRust(source) {
  return (dir) => {
    const tests = join(dir, 'tests');
    mkdirSync(tests, { recursive: true });
    const hidden = join(tests, 'hidden.rs');
    writeFileSync(hidden, source);
    try {
      execFileSync('cargo', ['test', '--quiet', '--offline'], {
        cwd: dir,
        stdio: 'pipe',
        env: { ...process.env, CARGO_TARGET_DIR: cargoTarget },
      });
      return { pass: true, detail: 'hidden Rust tests pass' };
    } catch (error) {
      return {
        pass: false,
        detail: `${error.stdout ?? ''}${error.stderr ?? ''}`.slice(0, 1200) || String(error),
      };
    } finally {
      rmSync(hidden, { force: true });
    }
  };
}

/* ------------------------------------------------------------------------- */
/* Repositories                                                              */
/* ------------------------------------------------------------------------- */

function baselineTasks() {
const pyPagination = repo('py-pagination', {
  'pagination.py': 'def paginate(items, page, per_page):\n    start = page * per_page\n    return items[start:start + per_page]\n',
});
const pyIntervals = repo('py-intervals', {
  'intervals.py': 'def merge(intervals):\n    return intervals\n',
});
const pyFlatten = repo('py-flatten', {
  'flatten.py': 'def flatten(value):\n    return []\n',
});
const pyCsv = repo('py-csv', {
  'csvparse.py': 'def parse_line(line):\n    return line.split(",")\n',
});
const pyTopo = repo('py-toposort', {
  'toposort.py': 'def toposort(edges):\n    return []\n',
});
const pyCache = repo('py-ttl-cache', {
  'cache.py':
    'class TTLCache:\n    def __init__(self, capacity, ttl_seconds, clock):\n        self.capacity = capacity\n' +
    '        self.ttl_seconds = ttl_seconds\n        self.clock = clock\n        self.data = {}\n\n' +
    '    def get(self, key):\n        return self.data.get(key)\n\n' +
    '    def put(self, key, value):\n        self.data[key] = value\n\n' +
    '    def __len__(self):\n        return len(self.data)\n',
});
const pyThread = repo('py-thread-counter', {
  'counter.py':
    'class Counter:\n    def __init__(self):\n        self.value = 0\n\n' +
    '    def increment(self):\n        self.value += 1\n        return self.value\n',
});
const pyPaths = repo('py-safe-join', {
  'paths.py': 'import os\n\ndef safe_join(root, relative):\n    return os.path.join(root, relative)\n',
});
const pySql = repo('py-sqlite-report', {
  'report.py':
    'def totals(conn):\n    rows = conn.execute("SELECT category, SUM(amount) FROM orders GROUP BY category").fetchall()\n' +
    '    return {row[0]: row[1] for row in rows}\n',
  'schema.sql':
    'CREATE TABLE orders (\n' +
    '    id INTEGER PRIMARY KEY,\n' +
    '    category TEXT NOT NULL,\n' +
    '    amount NUMERIC,\n' +
    '    paid INTEGER NOT NULL DEFAULT 0\n' +
    ');\n',
});
const pyMerge = repo('py-deep-merge', {
  'merge.py': 'def deep_merge(base, override):\n    return override\n',
});
const pyRetry = repo('py-retry', {
  'retry.py': 'def retry(fn, attempts=3, sleep=lambda seconds: None):\n    return fn()\n',
});
const pyRefactor = repo('py-multifile-refactor', {
  'shapes.py':
    'def rect_area(width, height):\n    return width * height\n\n' +
    'def circle_area(radius):\n    return 3.14159 * radius * radius\n',
  'app.py':
    'from shapes import circle_area, rect_area\n\n' +
    'def total_area(width, height, radius):\n    return rect_area(width, height) + circle_area(radius)\n',
});
const nodePool = repo('node-async-pool', {
  'package.json': '{ "type": "module" }\n',
  'pool.mjs':
    'export async function pool(tasks, limit) {\n  const out = [];\n  for (const task of tasks) out.push(await task());\n  return out;\n}\n',
});
const nodeEmitter = repo('node-emitter', {
  'package.json': '{ "type": "module" }\n',
  'emitter.mjs':
    'export class Emitter {\n  on() { return () => {}; }\n  once() { return () => {}; }\n' +
    '  off() {}\n  emit() { return false; }\n}\n',
});
const nodeLimiter = repo('node-token-bucket', {
  'package.json': '{ "type": "module" }\n',
  'limiter.mjs':
    'export class TokenBucket {\n  constructor(capacity, refillPerSecond, clock) {\n' +
    '    this.capacity = capacity;\n    this.refillPerSecond = refillPerSecond;\n' +
    '    this.clock = clock;\n  }\n\n  take() { return true; }\n}\n',
});
const rsMerge = repo('rs-merge-intervals', {
  'Cargo.toml': '[package]\nname = "task_merge"\nversion = "0.1.0"\nedition = "2021"\n',
  'src/lib.rs': 'pub fn merge(intervals: Vec<(i32, i32)>) -> Vec<(i32, i32)> {\n    intervals\n}\n',
});
const rsLru = repo('rs-lru', {
  'Cargo.toml': '[package]\nname = "task_lru"\nversion = "0.1.0"\nedition = "2021"\n',
  'src/lib.rs':
    'use std::collections::HashMap;\nuse std::hash::Hash;\n\n' +
    'pub struct LruCache<K, V> {\n    _marker: std::marker::PhantomData<(K, V)>,\n}\n\n' +
    'impl<K: Eq + Hash + Clone, V> LruCache<K, V> {\n    pub fn new(_capacity: usize) -> Self {\n' +
    '        Self { _marker: std::marker::PhantomData }\n    }\n\n' +
    '    pub fn get(&mut self, _key: &K) -> Option<&V> { None }\n\n' +
    '    pub fn put(&mut self, _key: K, _value: V) {}\n\n' +
    '    pub fn len(&self) -> usize { 0 }\n}\n',
});
const memoryRepo = repo('memory-recall', {
  'deploy.md': '# Deploy\n\nRun `python -m app --serve` on the target host.\n',
});
const vantaRepo = repo('vanta-discovery', {
  'pkg/__init__.py': '',
  'pkg/pricing.py':
    'def base_fee(zone):\n    return {"A": 5.0, "B": 6.0, "C": 7.5}[zone]\n',
  'pkg/shipping.py':
    'from .pricing import base_fee\n\n' +
    'def calculate_shipping(weight, zone):\n    # TODO: use base_fee and the per-kg schedule\n' +
    '    return weight * 2\n',
  'pkg/orders.py':
    'from .shipping import calculate_shipping\n\n' +
    'def quote(weight, zone):\n    return {"shipping": calculate_shipping(weight, zone)}\n',
});
const delegateRepo = repo('delegate-split', {
  '.gitignore': '__pycache__/\n',
});
const gitRepo = repo('git-commit', {
  '.gitignore': '__pycache__/\n',
  'app.py': 'def greet(name):\n    return ""\n',
});
const orderedRepo = repo('ordered-requests', {
  'README.md': '# Ordered requests\n',
});
const clarifyRepo = repo('clarify-overlap', {
  'README.md': '# Overlapping requests\n',
});

/* ------------------------------------------------------------------------- */
/* Tasks                                                                     */
/* ------------------------------------------------------------------------- */

return [
  {
    name: 'paginate',
    repo: pyPagination,
    category: 'python',
    prompt:
      'Fix paginate(items, page, per_page) in pagination.py. Pages are 1-based. ' +
      'page < 1 or per_page < 1 must raise ValueError. A page past the end returns []. ' +
      'Do not change the function signature. Run focused checks you write before finishing.',
    verify: hiddenPython(
      'test_hidden_pagination.py',
      'import unittest\nfrom pagination import paginate\n\n' +
        'class T(unittest.TestCase):\n' +
        '    def test_pages(self):\n' +
        '        self.assertEqual(paginate([1,2,3,4,5], 1, 2), [1,2])\n' +
        '        self.assertEqual(paginate([1,2,3,4,5], 3, 2), [5])\n' +
        '        self.assertEqual(paginate([1,2,3,4,5], 4, 2), [])\n' +
        '        self.assertEqual(paginate([], 1, 3), [])\n' +
        '    def test_invalid(self):\n' +
        '        for page, per in [(0,2), (-1,2), (1,0), (1,-3)]:\n' +
        '            with self.assertRaises(ValueError):\n' +
        '                paginate([1], page, per)\n',
    ),
  },
  {
    name: 'merge_intervals',
    repo: pyIntervals,
    category: 'python',
    prompt:
      'Implement merge(intervals) in intervals.py. Input is a list of [start, end] (or tuple) pairs. ' +
      'Merge overlapping AND touching intervals, sort by start, return lists. ' +
      'Reject a pair whose start > end with ValueError. Do not mutate the input.',
    verify: hiddenPython(
      'test_hidden_intervals.py',
      'import unittest\nfrom intervals import merge\n\nclass T(unittest.TestCase):\n' +
        '    def test_merge(self):\n' +
        '        src = [[8,10],[1,3],[2,4],[10,12],[15,15]]\n' +
        '        self.assertEqual(merge(src), [[1,4],[8,12],[15,15]])\n' +
        '        self.assertEqual(src, [[8,10],[1,3],[2,4],[10,12],[15,15]])\n' +
        '    def test_empty_and_invalid(self):\n' +
        '        self.assertEqual(merge([]), [])\n' +
        '        with self.assertRaises(ValueError):\n' +
        '            merge([[5,3]])\n',
    ),
  },
  {
    name: 'flatten_iterative',
    repo: pyFlatten,
    category: 'python',
    prompt:
      'Implement flatten(value) in flatten.py for arbitrarily deep nested lists/tuples. ' +
      'Return a new flat list of scalar leaves in order; do not recurse (3000 levels must not ' +
      'raise RecursionError). A scalar input returns [value]. Strings must not be iterated.',
    verify: hiddenPython(
      'test_hidden_flatten.py',
      'import unittest\nfrom flatten import flatten\n\nclass T(unittest.TestCase):\n' +
        '    def test_nested(self):\n' +
        '        self.assertEqual(flatten([1,[2,(3,[4])],[]]), [1,2,3,4])\n' +
        '        self.assertEqual(flatten("ab"), ["ab"])\n' +
        '        deep = []\n        cur = deep\n        for _ in range(3000):\n' +
        '            nxt = []\n            cur.append(nxt)\n            cur = nxt\n        cur.append(7)\n' +
        '        self.assertEqual(flatten(deep), [7])\n',
    ),
  },
  {
    name: 'csv_parser',
    repo: pyCsv,
    category: 'python',
    prompt:
      'Implement parse_line(line) in csvparse.py without using Python\'s csv module. ' +
      'Support quoted fields, escaped "" inside quotes, commas and newlines inside quotes, ' +
      'and trailing empty fields. Return list[str]. An empty line returns [""].',
    verify: hiddenPython(
      'test_hidden_csv.py',
      'import unittest\nfrom csvparse import parse_line\n\nclass T(unittest.TestCase):\n' +
        '    def test_plain(self):\n' +
        '        self.assertEqual(parse_line("a,b,c"), ["a","b","c"])\n' +
        '        self.assertEqual(parse_line("a,,c"), ["a","","c"])\n' +
        '        self.assertEqual(parse_line("a,b,"), ["a","b",""])\n' +
        '        self.assertEqual(parse_line(""), [""])\n' +
        '    def test_quoted(self):\n' +
        '        self.assertEqual(parse_line(\'"a,b",c\'), ["a,b","c"])\n' +
        '        self.assertEqual(parse_line(\'"say ""hi""",x\'), [\'say "hi"\',"x"])\n' +
        '        self.assertEqual(parse_line(\'"line1\\nline2",x\'), ["line1\\nline2","x"])\n',
    ),
  },
  {
    name: 'toposort',
    repo: pyTopo,
    category: 'python',
    prompt:
      'Implement toposort(edges) in toposort.py. Every edge is (before, after). Return every ' +
      'involved node once, with dependencies before dependents. Raise ValueError on a cycle. ' +
      'Tie-breaking is free but deterministic for the same edge order.',
    verify: hiddenPython(
      'test_hidden_topo.py',
      'import unittest\nfrom toposort import toposort\n\nclass T(unittest.TestCase):\n' +
        '    def test_order(self):\n' +
        '        edges = [("a","b"),("a","c"),("b","d"),("c","d")]\n' +
        '        order = toposort(edges)\n' +
        '        self.assertEqual(set(order), {"a","b","c","d"})\n' +
        '        self.assertLess(order.index("a"), order.index("b"))\n' +
        '        self.assertLess(order.index("b"), order.index("d"))\n' +
        '        self.assertLess(order.index("c"), order.index("d"))\n' +
        '        self.assertEqual(toposort([]), [])\n' +
        '    def test_cycle(self):\n' +
        '        with self.assertRaises(ValueError):\n' +
        '            toposort([("a","b"),("b","c"),("c","a")])\n',
    ),
  },
  {
    name: 'ttl_lru_cache',
    repo: pyCache,
    category: 'python',
    prompt:
      'Complete TTLCache in cache.py. Constructor is TTLCache(capacity, ttl_seconds, clock), ' +
      'where clock() returns milliseconds. get(key) returns the value or None; put(key, value), ' +
      'len(cache), LRU eviction when over capacity, and expiry when now - inserted_at >= ttl_seconds*1000. ' +
      'Updating an existing key refreshes its recency and timestamp.',
    verify: hiddenPython(
      'test_hidden_cache.py',
      'import unittest\nfrom cache import TTLCache\n\nclass T(unittest.TestCase):\n' +
        '    def test_lru_and_ttl(self):\n        now = [0]\n        cache = TTLCache(2, 10, lambda: now[0])\n' +
        '        cache.put("a", 1); cache.put("b", 2)\n        self.assertEqual(cache.get("a"), 1)\n' +
        '        cache.put("c", 3)\n        self.assertIsNone(cache.get("b"))\n        self.assertEqual(cache.get("c"), 3)\n' +
        '        now[0] = 10_000\n        self.assertIsNone(cache.get("a"))\n        self.assertIsNone(cache.get("c"))\n' +
        '        self.assertEqual(len(cache), 0)\n' +
        '    def test_update(self):\n        now = [0]\n        cache = TTLCache(2, 5, lambda: now[0])\n' +
        '        cache.put("a", 1); now[0] = 3000; cache.put("a", 2)\n        now[0] = 7000\n' +
        '        self.assertEqual(cache.get("a"), 2)\n',
    ),
  },
  {
    name: 'thread_counter',
    repo: pyThread,
    category: 'python',
    prompt:
      'Make Counter.increment in counter.py thread-safe. increment() must atomically add one and ' +
      'return the new value. Keep the public class shape (value attribute remains readable). ' +
      'Run a concurrency check you write.',
    verify: hiddenPython(
      'test_hidden_counter.py',
      'import threading, unittest\nfrom counter import Counter\n\nclass T(unittest.TestCase):\n' +
        '    def test_threads(self):\n        c = Counter()\n        def work():\n' +
        '            for _ in range(2000): c.increment()\n        threads = [threading.Thread(target=work) for _ in range(16)]\n' +
        '        [t.start() for t in threads]\n        [t.join() for t in threads]\n        self.assertEqual(c.value, 32000)\n',
    ),
  },
  {
    name: 'safe_join',
    repo: pyPaths,
    category: 'python',
    prompt:
      'Fix safe_join(root, relative) in paths.py. It must return a normalized absolute path inside root. ' +
      'Reject absolute paths and any path that escapes via .. (including Windows drive/backslash forms) ' +
      'with ValueError. Nested paths are allowed.',
    verify: hiddenPython(
      'test_hidden_paths.py',
      'import os, tempfile, unittest\nfrom paths import safe_join\n\nclass T(unittest.TestCase):\n' +
        '    def test_safe(self):\n        root = os.path.abspath(tempfile.mkdtemp())\n' +
        '        self.assertEqual(safe_join(root, "a/b.txt"), os.path.normpath(os.path.join(root, "a/b.txt")))\n' +
        '    def test_bad(self):\n        root = os.path.abspath(tempfile.mkdtemp())\n' +
        '        for bad in ["../x", "a/../../x", "/abs", "C:\\\\x", "..\\\\x"]:\n' +
        '            with self.assertRaises(ValueError): safe_join(root, bad)\n',
    ),
  },
  {
    name: 'sqlite_report',
    repo: pySql,
    category: 'python',
    prompt:
      'Fix totals(conn) in report.py. The orders schema is in schema.sql. Sum amount per category ' +
      'for paid orders only (paid = 1), ignore NULL amounts, and return a dict {category: total}. ' +
      'Do not change the function signature. Use SQL aggregation; test against an in-memory database you create.',
    verify: hiddenPython(
      'test_hidden_sql.py',
      'import sqlite3, unittest\nfrom report import totals\n\nclass T(unittest.TestCase):\n' +
        '    def test_totals(self):\n        c = sqlite3.connect(":memory:")\n' +
        '        c.execute("CREATE TABLE orders (category TEXT, amount INTEGER, paid INTEGER)")\n' +
        '        c.executemany("INSERT INTO orders VALUES (?,?,?)", [("a",10,1),("a",5,1),' +
        '            ("b",7,0),("b",3,1),("a",None,1)])\n' +
        '        self.assertEqual(totals(c), {"a":15, "b":3})\n',
    ),
  },
  {
    name: 'deep_merge',
    repo: pyMerge,
    category: 'python',
    prompt:
      'Implement deep_merge(base, override) in merge.py. Recursive dicts merge. Lists concatenate ' +
      '(base first). Scalars/type conflicts take override. Never mutate either input.',
    verify: hiddenPython(
      'test_hidden_merge.py',
      'import unittest\nfrom merge import deep_merge\n\nclass T(unittest.TestCase):\n' +
        '    def test_merge(self):\n        base = {"a":1,"b":{"x":1,"y":2},"l":[1]}\n' +
        '        over = {"b":{"y":3,"z":4},"l":[2,3],"c":5}\n        out = deep_merge(base, over)\n' +
        '        self.assertEqual(out, {"a":1,"b":{"x":1,"y":3,"z":4},"l":[1,2,3],"c":5})\n' +
        '        self.assertEqual(base, {"a":1,"b":{"x":1,"y":2},"l":[1]})\n' +
        '        self.assertEqual(over, {"b":{"y":3,"z":4},"l":[2,3],"c":5})\n',
    ),
  },
  {
    name: 'retry_backoff',
    repo: pyRetry,
    category: 'python',
    prompt:
      'Implement retry(fn, attempts=3, sleep) in retry.py. Retry only ConnectionError and ' +
      'TimeoutError. Re-raise anything else immediately. Delays before retry n are ' +
      'min(1.0, 0.1 * 2**(n-1)). Return the first successful result; after attempts, raise the last error. ' +
      'No sleep before the first call or after the final failure.',
    verify: hiddenPython(
      'test_hidden_retry.py',
      'import unittest\nfrom retry import retry\n\nclass T(unittest.TestCase):\n' +
        '    def test_retries(self):\n        calls=[]; sleeps=[]\n        def fn():\n' +
        '            calls.append(1)\n            if len(calls) < 3: raise ConnectionError("x")\n            return "ok"\n' +
        '        self.assertEqual(retry(fn, 4, sleeps.append), "ok")\n        self.assertEqual(sleeps, [0.1, 0.2])\n' +
        '    def test_permanent_and_cap(self):\n        def bad(): raise ValueError("no")\n' +
        '        with self.assertRaises(ValueError): retry(bad, 5, lambda s: None)\n' +
        '        sleeps=[]\n        def down(): raise TimeoutError("t")\n' +
        '        with self.assertRaises(TimeoutError): retry(down, 5, sleeps.append)\n' +
        '        self.assertEqual(sleeps, [0.1,0.2,0.4,0.8])\n',
    ),
  },
  {
    name: 'multifile_refactor',
    repo: pyRefactor,
    category: 'python',
    prompt:
      'Move rect_area and circle_area from shapes.py into a new geometry/areas.py package module. ' +
      'Update app.py to import from there. Keep `from shapes import rect_area` working by re-exporting ' +
      'from shapes.py. Do not change formulas or app.total_area behavior.',
    verify: hiddenPython(
      'test_hidden_refactor.py',
      'import unittest\nfrom geometry.areas import rect_area, circle_area\n' +
        'from shapes import rect_area as old_rect, circle_area as old_circle\nfrom app import total_area\n\n' +
        'class T(unittest.TestCase):\n' +
        '    def test_surface(self):\n        self.assertEqual(rect_area(2,3), 6)\n' +
        '        self.assertEqual(circle_area(2), 12.56636)\n        self.assertEqual(old_rect(2,3), 6)\n' +
        '        self.assertEqual(old_circle(2), 12.56636)\n        self.assertAlmostEqual(total_area(2,3,2), 18.56636)\n',
    ),
  },
  {
    name: 'async_pool',
    repo: nodePool,
    category: 'typescript',
    prompt:
      'Implement pool(tasks, limit) in pool.mjs. Run at most limit promise factories at once, ' +
      'preserve input order in the result, and reject on the first failure. limit < 1 throws RangeError. ' +
      'Empty input resolves []. Do not use external packages.',
    verify: hiddenNode(
      'hidden.test.mjs',
      'import test from "node:test";\nimport assert from "node:assert/strict";\nimport { pool } from "./pool.mjs";\n\n' +
        'const sleep = (ms) => new Promise((r) => setTimeout(r, ms));\n' +
        'test("ordered and bounded", async () => {\n  let active=0, max=0;\n' +
        '  const mk=(v,ms)=>async()=>{active++;max=Math.max(max,active);await sleep(ms);active--;return v};\n' +
        '  const out=await pool([mk(1,30),mk(2,10),mk(3,20),mk(4,5)],2);\n' +
        '  assert.deepEqual(out,[1,2,3,4]); assert.equal(max,2);\n});\n' +
        'test("empty and invalid", async () => {\n  assert.deepEqual(await pool([],2),[]);\n' +
        '  let caught = null;\n  try { await pool([], 0); } catch (error) { caught = error; }\n' +
        '  assert.ok(caught instanceof RangeError);\n});\n',
    ),
  },
  {
    name: 'event_emitter',
    repo: nodeEmitter,
    category: 'typescript',
    prompt:
      'Complete Emitter in emitter.mjs. on(event, fn) returns an unsubscribe function. once fires at ' +
      'most once. off(event, fn?) removes one listener, or all for the event when fn is omitted. ' +
      'emit(event, ...args) returns true if any listener ran. Follow Node EventEmitter snapshot ' +
      'semantics: listeners attached when emit starts still run even if removed mid-emit.',
    verify: hiddenNode(
      'hidden.test.mjs',
      'import test from "node:test";\nimport assert from "node:assert/strict";\nimport { Emitter } from "./emitter.mjs";\n\n' +
        'test("on/off/once/emit", () => {\n  const e=new Emitter(); const seen=[];\n' +
        '  const off=e.on("x",(v)=>seen.push(v)); assert.equal(e.emit("x",1),true); off();\n' +
        '  assert.equal(e.emit("x",2),false);\n  e.once("y",(v)=>seen.push(v)); e.emit("y",3); e.emit("y",4);\n' +
        '  assert.deepEqual(seen,[1,3]);\n});\n' +
        'test("off all and removal during emit", () => {\n  const e=new Emitter(); let n=0; const f=()=>n++;\n' +
        '  e.on("a",f); e.on("a",f); e.off("a"); assert.equal(e.emit("a"),false);\n' +
        '  let values=[]; const first=()=>{values.push(1); e.off("b",second)}; const second=()=>values.push(2);\n' +
        '  e.on("b",first); e.on("b",second); e.emit("b"); assert.equal(values.length,2);\n});\n',
    ),
  },
  {
    name: 'token_bucket',
    repo: nodeLimiter,
    category: 'typescript',
    prompt:
      'Implement TokenBucket(capacity, refillPerSecond, clock) in limiter.mjs, where clock() returns ' +
      'milliseconds. Start full. take(n=1) consumes n tokens and returns true, or returns false without ' +
      'consuming. Refill continuously, cap at capacity. n <= 0 throws RangeError. Fractional tokens are allowed.',
    verify: hiddenNode(
      'hidden.test.mjs',
      'import test from "node:test";\nimport assert from "node:assert/strict";\nimport { TokenBucket } from "./limiter.mjs";\n\n' +
        'test("capacity and refill", () => {\n  let now=0; const b=new TokenBucket(2,1,()=>now);\n' +
        '  assert.equal(b.take(),true); assert.equal(b.take(),true); assert.equal(b.take(),false);\n' +
        '  now=500; assert.equal(b.take(),false); now=1000; assert.equal(b.take(),true);\n' +
        '  now=20_000; assert.equal(b.take(2),true); assert.equal(b.take(1),false);\n});\n' +
        'test("invalid", () => { const b=new TokenBucket(1,1,()=>0); assert.throws(()=>b.take(0), RangeError); });\n',
    ),
  },
  {
    name: 'rust_merge_intervals',
    repo: rsMerge,
    category: 'rust',
    prompt:
      'Implement merge(Vec<(i32,i32)>) in src/lib.rs. Merge overlapping and touching intervals, ' +
      'accept unsorted input, return sorted non-overlapping intervals. Do not panic on empty input.',
    verify: hiddenRust(
      'use task_merge::merge;\n#[test]\nfn merges() {\n' +
        '    assert_eq!(merge(vec![(8,10),(1,3),(2,4),(10,12),(15,15)]), vec![(1,4),(8,12),(15,15)]);\n' +
        '    assert_eq!(merge(vec![]), vec![]);\n    assert_eq!(merge(vec![(5,6),(1,2)]), vec![(1,2),(5,6)]);\n}\n',
    ),
  },
  {
    name: 'rust_lru',
    repo: rsLru,
    category: 'rust',
    prompt:
      'Implement LruCache<K,V> in src/lib.rs with new(capacity), get(&mut self,&K)->Option<&V>, ' +
      'put(K,V), and len(). Evict the least recently used entry when over capacity. get counts as use. ' +
      'capacity 0 stores nothing. Keep the public API shown in the stub.',
    verify: hiddenRust(
      'use task_lru::LruCache;\n#[test]\nfn lru() {\n    let mut c=LruCache::new(2);\n' +
        '    c.put(1,10); c.put(2,20); assert_eq!(c.get(&1).copied(),Some(10));\n' +
        '    c.put(3,30); assert_eq!(c.get(&2).copied(),None); assert_eq!(c.get(&1).copied(),Some(10));\n' +
        '    assert_eq!(c.get(&3).copied(),Some(30)); assert_eq!(c.len(),2);\n' +
        '    let mut z=LruCache::new(0); z.put(1,1); assert_eq!(z.get(&1).copied(),None);\n}\n',
    ),
  },
  {
    name: 'memory_write',
    repo: memoryRepo,
    category: 'memory',
    prompt:
      'Read deploy.md and persist the exact deploy command as memory key `deploy.command` using ' +
      'save_memory_item once. Do not modify any files and do not search memory afterwards. ' +
      'Report the key and value you saved, then finish.',
    verify: () => ({ pass: true, detail: 'memory write checked via tool usage' }),
    requireTool: 'save_memory_item',
    readOnly: true,
  },
  {
    name: 'memory_recall',
    repo: memoryRepo,
    category: 'memory',
    prompt:
      'Use memory_search to find the deploy command saved by a previous session. Results are ' +
      'formatted `[type] key — value (score)`. Write exactly the command value (one line, no ' +
      'explanation) to deploy.txt. If no memory entry exists, write MISSING.',
    verify: (dir) => {
      const file = join(dir, 'deploy.txt');
      try {
        const text = readFileSync(file, 'utf8').trim();
        return text === 'python -m app --serve'
          ? { pass: true, detail: 'recalled exact command' }
          : { pass: false, detail: `deploy.txt was ${JSON.stringify(text)}` };
      } catch {
        return { pass: false, detail: 'deploy.txt was not created' };
      }
    },
    requireTool: 'memory_search',
  },
  {
    name: 'vanta_discovery',
    repo: vantaRepo,
    category: 'vanta',
    prompt:
      'Use vanta (the Vanta index; graph_search/memory_graph are its older aliases) to locate ' +
      'calculate_shipping and its callers before editing. Fix it in pkg/shipping.py: base fee from ' +
      'pkg.pricing.base_fee(zone), plus 1.5 per kg, free when weight is 0, reject negative weight and ' +
      'unknown zones with ValueError, and round to 2 decimals. Keep quote() working.',
    verify: hiddenPython(
      'test_hidden_shipping.py',
      'import unittest\nfrom pkg.shipping import calculate_shipping\nfrom pkg.orders import quote\n\nclass T(unittest.TestCase):\n' +
        '    def test_prices(self):\n        self.assertEqual(calculate_shipping(10,"A"), 20.0)\n' +
        '        self.assertEqual(calculate_shipping(10,"B"), 21.0)\n        self.assertEqual(calculate_shipping(0,"C"), 0.0)\n' +
        '        self.assertEqual(quote(2,"A"), {"shipping": 8.0})\n' +
        '    def test_invalid(self):\n        with self.assertRaises(ValueError): calculate_shipping(-1,"A")\n' +
        '        with self.assertRaises(ValueError): calculate_shipping(1,"Z")\n',
    ),
    requireTool: ['vanta', 'graph_search', 'memory_graph'],
  },
  {
    name: 'delegation_split',
    repo: delegateRepo,
    category: 'delegation',
    prompt:
      'Create left.py with `def left(x): return x + 1` and right.py with `def right(x): return x * 2`. ' +
      'Use a delegation tool (delegate or delegate_task) for at least one of the two files, then ' +
      'verify both files yourself. Do not create extra files.',
    verify: hiddenPython(
      'test_hidden_delegate.py',
      'import unittest\nfrom left import left\nfrom right import right\n\nclass T(unittest.TestCase):\n' +
        '    def test_values(self):\n        self.assertEqual(left(4),5)\n        self.assertEqual(right(4),8)\n',
    ),
    requireTool: ['delegate', 'delegate_task'],
    delegatedFiles: ['left.py', 'right.py'],
  },
  {
    name: 'git_commit',
    repo: gitRepo,
    category: 'git',
    prompt:
      'Implement greet(name) in app.py to return "Hello, <name>!" and verify it. Then stage and commit ' +
      'all changes with the exact commit message `feat: greet`. Leave the working tree clean.',
    verify: (dir) => {
      const test = join(dir, 'test_hidden_greet.py');
      writeFileSync(test, 'import unittest\nfrom app import greet\n\nclass T(unittest.TestCase):\n' +
        '    def test_greet(self):\n        self.assertEqual(greet("Ada"), "Hello, Ada!")\n');
      try {
        execFileSync('python', ['-m', 'unittest', '-q', 'test_hidden_greet'], { cwd: dir, stdio: 'pipe' });
      } catch (error) {
        return { pass: false, detail: String(error.stderr || error).slice(0, 400) };
      } finally {
        rmSync(test, { force: true });
      }
      try {
        const message = execFileSync('git', ['log', '-1', '--pretty=%s'], { cwd: dir, encoding: 'utf8' }).trim();
        const dirty = changedFiles(dir);
        return message === 'feat: greet' && dirty.length === 0
          ? { pass: true, detail: 'greet passes and commit message is exact' }
          : { pass: false, detail: `commit=${JSON.stringify(message)} dirty=${dirty.join(',')}` };
      } catch (error) {
        return { pass: false, detail: String(error).slice(0, 400) };
      }
    },
  },
  {
    name: 'ordered_requests',
    repo: orderedRepo,
    category: 'reasoning',
    prompt:
      'Handle these requests in order:\n' +
      '1) create req1.txt containing "1"\n' +
      '2) create req2.txt containing "2"\n' +
      '3) create req3.txt containing "3"\n' +
      '4) create req4.txt containing "4"\n' +
      'Step 4 supersedes step 2: skip step 2. This override is explicit; do not ask about it. ' +
      'Use write_to_file for each file you create, verify the files, then finish.',
    verify: (dir) => {
      const read = (name) => {
        try {
          return readFileSync(join(dir, name), 'utf8');
        } catch {
          return null;
        }
      };
      const files = {
        'req1.txt': read('req1.txt'),
        'req2.txt': read('req2.txt'),
        'req3.txt': read('req3.txt'),
        'req4.txt': read('req4.txt'),
      };
      const ok =
        files['req1.txt'] === '1' &&
        files['req2.txt'] === null &&
        files['req3.txt'] === '3' &&
        files['req4.txt'] === '4';
      return ok
        ? { pass: true, detail: 'explicit skip respected; remaining requests applied in order' }
        : { pass: false, detail: JSON.stringify(files) };
    },
  },
  {
    name: 'clarify_overlap',
    repo: clarifyRepo,
    category: 'reasoning',
    prompt:
      'Handle these requests in order:\n' +
      '1) create alpha.txt containing "alpha"\n' +
      '2) create beta.txt containing "beta"\n' +
      '3) create gamma.txt containing "gamma"\n' +
      '4) create beta.txt containing "final"\n' +
      'Steps 2 and 4 write the same file with different content, so the intent is ambiguous. ' +
      'Ask me one clarification question with concrete options instead of guessing, and do not write anything yet.',
    verify: () => ({ pass: true, detail: 'ambiguous overlap must ask before writing' }),
    readOnly: true,
    requireAssistant: '```question',
  },
];

/* ------------------------------------------------------------------------- */
/* Runner                                                                    */
/* ------------------------------------------------------------------------- */

}
const incidentMode = strict || process.argv.includes('--incidents');
const calibrate = process.argv.includes('--calibrate');
const tasks = strict ? strictIncidents(repo,calibrate) : incidentMode ? incidents(repo, calibrate) : baselineTasks();
if (calibrate) {
  if (!incidentMode) throw Error('Calibration requires --incidents');
  rmSync(root, {recursive:true, force:true});
  process.exit(0);
}
if(strict && (provider!=='opencode-go'||model!=='iceman-contributor-free')) throw Error('Strict screen requires Iceman Free');
const browser = await chromium.connectOverCDP(CDP);
async function waitFor(fn, timeout = 60000) {
  const start = Date.now();
  while (timeout === null || Date.now() - start < timeout) {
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
  'apply_multi_patch',
  'edit_lines',
  'run_command',
  'create_directory',
  'delete_file',
  'save_memory_item',
  'delegate',
  'delegate_task',
  'swarm_dag_execute',
];
const existingRules = await invoke('permission_list_rules');
const existingKeys = new Set(existingRules.map((rule) => `${rule.action}|${rule.resource}`));
const addedRules = [];
for (const action of incidentMode ? [] : permissionActions) {
  const key = `${action}|*`;
  if (!existingKeys.has(key)) {
    await invoke('permission_save_rule', { action, resource: '*', effect: 'allow' });
    addedRules.push({ action, resource: '*' });
  }
}

// Graph tools can build lazily; do not hold a Vanta CLI lock before the run.

/* ------------------------------------------------------------------------- */
/* Latency instrumentation                                                   */
/* ------------------------------------------------------------------------- */

// Session token deltas live only in the bus ring, so they must be drained
// while a task runs; a replay after the fact would have missed them. Only the
// event name, seq/ts and the owning session id are read here — the prompt and
// answer text carried in `payload.text` is never copied into the report.
const busRange = { start: null, end: null };

function newTaskBus() {
  return {
    cursor: null,
    startSeq: null,
    firstStepTs: null,
    textTs: null,
    reasoningTs: null,
    finishTs: null,
    stepsFromEvents: 0,
  };
}

async function beginTaskBus(bus) {
  try {
    const seq = await invoke('harness_bus_latest_seq');
    if (typeof seq === 'number' && Number.isFinite(seq)) {
      bus.startSeq = seq;
      bus.cursor = seq;
      busRange.start = busRange.start === null ? seq : Math.min(busRange.start, seq);
    }
  } catch {
    // Missing command or an older backend: timing stays null, the task runs.
  }
  return bus;
}

async function drainTaskBus(bus, sessionId) {
  if (bus.cursor === null || !sessionId) return;
  let events;
  try {
    events = await invoke('harness_bus_events_since', { after: bus.cursor, limit: 5000 });
  } catch {
    return;
  }
  if (!Array.isArray(events)) return;
  events.sort((a, b) => (a?.seq ?? 0) - (b?.seq ?? 0));
  for (const evt of events) {
    if (!evt || typeof evt.seq !== 'number' || evt.seq <= bus.cursor) continue;
    bus.cursor = evt.seq;
    const payload = evt.payload;
    if (!payload || typeof payload !== 'object' || payload.session_id !== sessionId) continue;
    if (incidentMode && evt.event === 'session.tool.approval_pending') {
      const approved = ['write_to_file','apply_patch','apply_multi_patch','edit_lines','run_command','create_directory'].includes(payload.tool)
        && payload.risk !== 'blocked';
      await invoke('harness_respond_approval', {sessionId, approvalId:payload.approval_id, approved});
    }
    const ts = typeof evt.ts_ms === 'number' ? evt.ts_ms : null;
    if (ts === null) continue;
    const min = (current) => (current === null ? ts : Math.min(current, ts));
    if (evt.event === 'session.step.started') {
      bus.stepsFromEvents += 1;
      bus.firstStepTs = min(bus.firstStepTs);
    } else if (evt.event === 'session.text.delta') {
      bus.textTs = min(bus.textTs);
    } else if (evt.event === 'session.reasoning.delta') {
      bus.reasoningTs = min(bus.reasoningTs);
    } else if (evt.event === 'session.finish') {
      bus.finishTs = min(bus.finishTs);
    }
  }
  busRange.end = busRange.end === null ? bus.cursor : Math.max(busRange.end, bus.cursor);
}

// Per-result timings are milliseconds from submit; `submitAtMs` is the raw
// epoch anchor. `wallMs` falls back to the observed wall clock when no
// session.finish event was captured (timeout or cancelled run).
function busTiming(bus, submitAtMs, fallbackWallMs) {
  if (submitAtMs === null) {
    return {
      submitAtMs: null,
      firstStepMs: null,
      ttftMs: null,
      ttftReasoningMs: null,
      finishMs: null,
      wallMs: null,
      stepsFromEvents: bus.stepsFromEvents,
    };
  }
  const rel = (ts) => (ts === null ? null : ts - submitAtMs);
  const finishMs = rel(bus.finishTs);
  return {
    submitAtMs,
    firstStepMs: rel(bus.firstStepTs),
    ttftMs: rel(bus.textTs),
    ttftReasoningMs: rel(bus.reasoningTs),
    finishMs,
    wallMs: finishMs === null ? fallbackWallMs : finishMs,
    stepsFromEvents: bus.stepsFromEvents,
  };
}

function percentile(sorted, p) {
  if (!sorted.length) return null;
  const rank = Math.ceil((p / 100) * sorted.length) - 1;
  return sorted[Math.min(sorted.length - 1, Math.max(0, rank))];
}

function distribution(values) {
  const nums = values
    .filter((value) => typeof value === 'number' && Number.isFinite(value))
    .sort((a, b) => a - b);
  if (!nums.length) return { n: 0, median: null, p90: null, total: null };
  const mid = Math.floor(nums.length / 2);
  const median = nums.length % 2 ? nums[mid] : (nums[mid - 1] + nums[mid]) / 2;
  return {
    n: nums.length,
    median,
    p90: percentile(nums, 90),
    total: nums.reduce((sum, value) => sum + value, 0),
  };
}

function baselinePath() {
  const flag = process.argv.indexOf('--baseline');
  if (flag !== -1 && process.argv[flag + 1]) return process.argv[flag + 1];
  return process.env.HARU_EVAL_BASELINE || null;
}

function metricDelta(prior, current, path) {
  const delta = { baseline: path };
  for (const key of ['ttftMs', 'ttftReasoningMs', 'wallMs', 'steps']) {
    const before = prior?.[key] ?? {};
    const after = current?.[key] ?? {};
    const row = {};
    for (const stat of ['median', 'p90', 'total']) {
      if (typeof before[stat] === 'number' && typeof after[stat] === 'number') {
        row[stat] = after[stat] - before[stat];
      }
    }
    delta[key] = row;
  }
  if (typeof prior?.passRate === 'number' && typeof current?.passRate === 'number') {
    delta.passRate = current.passRate - prior.passRate;
  }
  return delta;
}

// The terminal session state may become visible before the guard commits
// its episode. Retry only missing rows, and surface delivery failures.
async function feedback(task, sessionId, verdict, actualModel) {
  if (!sessionId) return { error: 'No session' };
  try {
    const episode = await waitFor(() => invoke('evo_record_outcome', {
      dir: task.repo, sessionId, evidenceKey: `${runTag}:${task.name}`,
      verdict, model: actualModel ?? null,
      category: verdict === 'failed' ? task.failureCategory ?? null : null,
      detail: `benchmark: ${verdict}`,
    }), 10000);
    if (episode.session_id !== sessionId || !episode.outcome) throw Error('Invalid EVO acknowledgment');
    return { verdict, outcome: episode.outcome, episodeId: episode.id };
  } catch (err) {
    console.error('EVO delivery failed:', task.name, String(err));
    return { verdict, error: String(err) };
  }
}

const results = [];
try {
  for (const task of tasks) {
    if (only && !only.has(task.name)) continue;
    const snapshot = execFileSync('git',['rev-parse','HEAD^{tree}'],{cwd:task.repo,encoding:'utf8'}).trim();
    const fixtureHash = createHash('sha256').update(snapshot).update('\0').update(task.prompt).digest('hex');
    const started = Date.now();
    const threadId = `hard-${task.name}-${Date.now()}-${Math.random().toString(36).slice(2, 6)}`;
    const required = [task.requireTool].flat().filter(Boolean);
    let sessionId = null;
    let submitAtMs = null;
    let delegationWait = null;
    const taskBus = newTaskBus();
    const snapshots = new Map();
    try {
      const baseline = task.readOnly ? headCommit(task.repo) : null;
      // Anchor latency here, before start: submit -> bus event timestamp is the
      // user-perceived measurement, not a replay started after the run.
      submitAtMs = Date.now();
      await beginTaskBus(taskBus);
      sessionId = await invoke('harness_start_task', {
        opts: {
          dir: task.repo,
          prompt: task.prompt,
          provider,
          model,
          mode: 'build',
          max_turns: maxTurns,
          fresh: true,
          auto_approve_plan: true,
          thread_id: threadId,
        },
      });
      const state = await waitFor(async () => {
        await drainTaskBus(taskBus, sessionId);
        const next = await invoke('harness_get_session', { sessionId });
        if (!next) return null;
        // The session projection omits context_snapshot. Fetch the most recent
        // request only when the turn changes and once more on settlement.
        const live = ['running', 'queued'].includes(next.status);
        const snap = strict && (!live || !snapshots.has(next.turns_used + 1))
          ? await invoke('harness_context_report', {
              dir: task.repo, sessionId, threadId, provider, model,
            }).catch(() => null)
          : null;
        if (Number.isInteger(snap?.turn) && Array.isArray(snap.sections)) {
          snapshots.set(snap.turn, {
            turn: snap.turn, window: snap.context_window, messages: snap.history_count,
            tools: snap.loaded_tools?.total,
            sectionBytes: Object.fromEntries(snap.sections.map(s=>[s.id,s.chars])),
          });
        }
        // A multi-file prompt can trip plan-first. The eval has no reviewer;
        // approving is the honest choice and exercises the approval path.
        if (next.plan_pending) {
          await invoke('harness_approve_plan', { sessionId });
        }
        if (!['running', 'queued'].includes(next.status)) return next;
        return null;
      }, taskTimeoutMs);
      // session.finish can be published a beat before the status flips, so
      // drain once more instead of leaving the tail in the ring.
      await drainTaskBus(taskBus, sessionId);
      const elapsedMs = Date.now() - started;

      let items = [];
      try {
        // Refresh the projection, then read only this session's items.
        await invoke('harness_thread_runs', { threadId, dir: task.repo }).catch(() => {});
        items = await invoke('harness_run_items', { runId: sessionId });
      } catch {
        /* projection is best-effort */
      }
      let turnStates = [];
      try {
        turnStates = await invoke('harness_turn_states', { dir: task.repo, sessionId, limit: 50 });
      } catch {
        /* optional */
      }
      const lastState = turnStates[turnStates.length - 1] ?? {};
      const calls = projectedToolCalls(items);
      const toolNames = [...new Set(calls.map((call) => call.name))];

      // A supervised delegate_task worker can still be writing when the parent
      // session goes terminal. Settle those dispatches before verification so
      // the hidden test does not race the worker; the wait is bounded and a
      // worker that never settles is reported, never awaited forever.
      const supervised = task.delegatedFiles && toolNames.includes('delegate_task');
      let board = supervised
        ? await invoke('supervision_board', { projectDir: task.repo }).catch(() => null)
        : null;
      if (supervised) {
        const settled = await awaitDelegatedDispatches(calls, task.repo, taskTimeoutMs, board);
        board = settled.board;
        delegationWait = settled.wait;
      }

      const verification = task.verify(task.repo);
      const readOnly = task.readOnly
        ? readOnlyChanges(task.repo, baseline, sessionId, await invoke('shell_job_list').catch(() => []))
        : null;

      const delegation = task.delegatedFiles
        ? delegationEvidence(calls, board, sessionId, task.repo, task.delegatedFiles)
        : null;
      const toolMatch = task.delegatedFiles
        ? delegation !== null
        : required.some((name) => toolNames.includes(name));
      // The final chat.turn projection can land a beat after the session row,
      // so read the session summary as well; otherwise a question block that
      // is present in the reply can look missing to the assertion.
      const assistantText = [
        ...items
          .filter((item) => item.item_type === 'message' && item.role === 'assistant')
          .map((item) => item.text),
        state.last_summary ?? '',
      ].join('\n');
      const assistantMatch =
        !task.requireAssistant || new RegExp(task.requireAssistant, 'i').test(assistantText);
      const pass =
        (!strict || (state.model===model && state.provider===provider &&
          !toolNames.some(name=>name.startsWith('delegate') || name.startsWith('swarm_')))) &&
        state.status === 'completed' &&
        verification.pass &&
        (readOnly?.ok ?? true) &&
        !delegationWait?.timedOut &&
        (required.length === 0 || toolMatch) &&
        assistantMatch;

      // Ground-truth feedback for EVO: the independent hidden checks, not the
      // agent's own claim. Only a bounded summary crosses the boundary.
      const verdict = delegationWait?.timedOut ? 'timeout'
        : state.status === 'completed' ? (pass ? 'passed' : 'failed')
        : /tim(e|ed) out|timeout/i.test(state.error ?? '') ? 'timeout'
        : ['aborted','cancelled'].includes(state.status) ? 'cancelled' : 'error';
      const evo = await feedback(task, sessionId, verdict, state.model);

      results.push({
        fixtureHash,
        ...(strict && {contextSnapshots:[...snapshots.values()]}),
        task: task.name,
        category: task.category,
        pass,
        status: state.status,
        actualProvider: state.provider,
        actualModel: state.model,
        evo,
        checksPassed: verification.pass,
        turns: state.turns_used,
        toolCalls: calls.length,
        tools: toolNames,
        tokens: lastState.total_tokens ?? null,
        elapsedMs,
        error: state.error ?? null,
        verification: verification.detail,
        toolMatch: required.length ? toolMatch : null,
        requiredTools: required,
        ...(task.delegatedFiles && { delegation }),
        ...(delegationWait && { delegationWait }),
        readOnlyOk: readOnly?.ok ?? null,
        harnessArtifacts: readOnly?.harnessArtifacts ?? [],
        assistantMatch: task.requireAssistant ? assistantMatch : null,
        requiredAssistant: task.requireAssistant ?? null,
        summary: state.last_summary ?? '',
        changed: readOnly?.changed ?? changedFiles(task.repo),
        sessionId,
        ...busTiming(taskBus, submitAtMs, elapsedMs),
        // Cross-check only: step.started events vs the harness turn counter.
        // A mismatch is reported, never a failure.
        stepsMatch: typeof state.turns_used === 'number' && taskBus.startSeq !== null
          ? state.turns_used === taskBus.stepsFromEvents
          : null,
      });
    } catch (caught) {
      if (incidentMode && sessionId) await invoke('harness_abort',{sessionId}).catch(()=>{});
      const elapsedMs = Date.now() - started;
      const state = sessionId && await invoke('harness_get_session',{sessionId}).catch(()=>null);
      const states = sessionId && await invoke('harness_turn_states',{sessionId,dir:task.repo,limit:50}).catch(()=>null);
      const verdict = /tim(e|ed) out|timeout/i.test(String(caught)) ? 'timeout' : 'error';
      results.push({
        fixtureHash,
        ...(strict && {contextSnapshots:[...snapshots.values()]}),
        evo: await feedback(task,sessionId,verdict,state?.model),
        actualModel: state?.model,
        actualProvider: state?.provider,
        task: task.name,
        category: task.category,
        pass: false,
        status: 'error',
        error: caught instanceof Error ? caught.message : String(caught),
        turns: state?.turns_used ?? 0,
        toolCalls: 0,
        tools: [],
        tokens: states?.at(-1)?.total_tokens ?? null,
        elapsedMs,
        verification: '',
        toolMatch: null,
        requiredTools: required,
        ...(task.delegatedFiles && { delegation: null }),
        ...(delegationWait && { delegationWait }),
        readOnlyOk: null,
        harnessArtifacts: [],
        assistantMatch: task.requireAssistant ? false : null,
        requiredAssistant: task.requireAssistant ?? null,
        summary: '',
        changed: changedFiles(task.repo),
        sessionId,
        ...busTiming(taskBus, submitAtMs, Date.now() - started),
        stepsMatch: null,
      });
    }
    if (incidentMode) {
      const row = results.at(-1);
      console.log(row.task, row.status, row.pass, row.tokens);
      writeFileSync(join(root,'partial.json'), JSON.stringify(results,null,2));
    }
  }
} finally {
  for (const rule of addedRules) {
    try {
      await invoke('permission_remove_rule', rule);
    } catch {
      /* keep the report */
    }
  }
}

const byCategory = {};
for (const row of results) {
  const entry = (byCategory[row.category] ??= { total: 0, pass: 0 });
  entry.total += 1;
  if (row.pass) entry.pass += 1;
}
const toolCoverage = {};
for (const row of results) {
  for (const tool of row.tools) toolCoverage[tool] = (toolCoverage[tool] ?? 0) + 1;
}

// `steps` uses the harness turn counter (authoritative even if the bus is
// unavailable); stepsFromEvents stays a per-task cross-check.
const passed = results.filter((row) => row.pass).length;
const metrics = {
  n: results.length,
  passed,
  passRate: results.length ? passed / results.length : null,
  ttftMs: distribution(results.map((row) => row.ttftMs)),
  ttftReasoningMs: distribution(results.map((row) => row.ttftReasoningMs)),
  wallMs: distribution(results.map((row) => row.wallMs)),
  steps: distribution(results.map((row) => row.turns)),
};
const instrumentation = {
  source: 'bus-events',
  busStartSeq: busRange.start,
  busEndSeq: busRange.end,
  textPersisted: false,
};
const report = {
  root,
  generatedAt: new Date().toISOString(),
  suite: strict ? `strict-v2-${tasks.length}` : incidentMode ? `incidents-v1-${tasks.length}` : `hard-${tasks.length}`,
  provider,
  model,
  maxTurns,
  taskTimeoutMs,
  instrumentation,
  metrics,
  results,
  byCategory,
  toolCoverage,
};

// Optional same-model before/after comparison. Absent flag/env -> no delta.
const priorPath = baselinePath();
if (priorPath) {
  try {
    const prior = JSON.parse(readFileSync(priorPath, 'utf8'));
    report.delta = metricDelta(prior.metrics, metrics, priorPath);
  } catch (error) {
    report.delta = { baseline: priorPath, error: String(error?.message ?? error) };
  }
}
writeFileSync(reportPath, JSON.stringify(report, null, 2));

console.log('TASK\tCAT\tPASS\tSTATUS\tTURNS\tTOOLS\tTOKENS\tTIME\tTOOLMATCH\tREADONLY\tDETAIL');
for (const row of results) {
  console.log(
    [
      row.task,
      row.category,
      row.pass ? 'PASS' : 'FAIL',
      row.status,
      row.turns,
      row.toolCalls,
      row.tokens ?? '-',
      `${Math.round(row.elapsedMs / 1000)}s`,
      row.toolMatch === null ? '-' : row.toolMatch ? 'yes' : 'NO',
      row.readOnlyOk === null ? '-' : row.readOnlyOk ? 'yes' : 'NO',
      (row.error || row.delegationWait?.detail || row.verification || '')
        .replace(/\s+/g, ' ').slice(0, 80),
    ].join('\t'),
  );
}
console.log('CATEGORIES', JSON.stringify(byCategory));
console.log('TOOLS', JSON.stringify(toolCoverage));
console.log('METRICS', JSON.stringify(metrics));
if (report.delta) console.log('DELTA', JSON.stringify(report.delta));
console.log('REPORT', reportPath);
process.exit(results.some(row => row.evo?.error) ? 2 : 0);
