#!/usr/bin/env node
// Multi-arm EVO benchmark scorecard.
//
// Reads live loop reports (never prompts, source or model responses), matches
// them by task, and reports accuracy, tokens, speed and paired significance
// against a baseline arm. Exits non-zero only on invalid input; the scorecard
// itself is informational.
//
// usage:
//   node evo-bench.mjs --arm standard=standard.json --arm careful=careful.json
//                     [--baseline standard] [--out scorecard.md]
//   node evo-bench.mjs --self-test

import assert from 'node:assert/strict';
import fs from 'node:fs';
import { fileURLToPath } from 'node:url';

function normalize(row) {
  const ok = row.pass ?? row.ok;
  assert.equal(typeof ok, 'boolean', 'Missing task verdict');
  assert(typeof row.task === 'string' && row.task.trim(), 'Missing task identity');
  assert(!/delegat/i.test(`${row.task} ${row.category ?? ''}`), 'Delegation excluded');
  return { ...row, ok, durationMs: row.elapsedMs ?? row.durationMs,
    falseCompletion: row.falseCompletion === true || (row.status === 'completed' && !ok) };
}

export function armSummary(report) {
  const results = report.results.map(normalize);
  const solved = results.filter((row) => row.ok === true).length;
  const tokens = results.reduce(
    (sum, row) => sum + (Number.isFinite(row.tokens) ? row.tokens : 0),
    0,
  );
  const missing = results.filter((row) => !Number.isFinite(row.tokens)).length;
  const durations = results
    .map((row) => row.durationMs)
    .filter(Number.isFinite)
    .sort((a, b) => a - b);
  const falseCompletions = results.filter(
    (row) => row.falseCompletion === true || row.outcome === 'false_completion',
  ).length;
  return {
    model: report.model ?? null,
    suite: report.suite ?? null,
    attempts: results.length,
    solved,
    passRate: results.length ? solved / results.length : 0,
    tokens,
    tokensPerSolve: missing === 0 && solved > 0 ? Math.round(tokens / solved) : null,
    missingTokens: missing,
    medianDurationMs: durations.length === results.length && durations.length
      ? (durations[Math.floor((durations.length - 1)/2)] + durations[Math.floor(durations.length/2)]) / 2 : null,
    falseCompletions,
  };
}

export function taskMap(report) {
  const map = new Map();
  for (const row of report.results.map(normalize)) {
    const id = JSON.stringify([row.task, row.repetition ?? 0]);
    assert(!map.has(id), `Duplicate task/repetition ${id}`);
    if (row.actualModel) assert.equal(row.actualModel, report.model, 'Model drift');
    if (row.actualProvider) assert.equal(row.actualProvider, report.provider, 'Provider drift');
    map.set(id, row);
  }
  assert(map.size, 'Empty report');
  return map;
}

/** Exact two-sided sign test over discordant pairs. */
export function signTest(wins, losses) {
  const n = wins + losses;
  if (n === 0) return 1;
  const k = Math.min(wins, losses);
  let tail = 0;
  let binom = 1; // C(n, 0)
  for (let i = 0; i <= k; i += 1) {
    if (i > 0) binom = (binom * (n - i + 1)) / i;
    tail += binom;
  }
  return Math.min(1, 2 * tail * Math.pow(0.5, n));
}

export function pairedSign(arm, baseline) {
  for (const field of ['model','suite','provider','maxTurns','taskTimeoutMs']) {
    assert.equal(arm[field], baseline[field], `Mismatched ${field}`);
  }
  const a = taskMap(arm);
  const b = taskMap(baseline);
  assert.equal(a.size,b.size,'Unequal sample sizes');
  const deltas = new Map();
  let wins = 0;
  let losses = 0;
  let ties = 0;
  for (const [task, row] of a) {
    assert(b.has(task), `Unmatched task ${task}`);
    assert.equal(row.fixtureHash,b.get(task).fixtureHash,`Fixture drift ${task}`);
    deltas.set(row.task,(deltas.get(row.task) ?? 0) + Number(row.ok) - Number(b.get(task).ok));
  }
  // Repetitions of one fixture are a single independent unit.
  for (const delta of deltas.values()) {
    if (delta > 0) wins += 1;
    else if (delta < 0) losses += 1;
    else ties += 1;
  }
  return { tasks: wins + losses + ties, wins, losses, ties, p: signTest(wins, losses) };
}

export function matchedTasks(reports) {
  const sets = reports.map(
    (report) => new Set((report.results ?? []).map((row) => row.task).filter(Boolean)),
  );
  const shared = new Set(sets[0] ?? []);
  for (const set of sets.slice(1)) {
    for (const task of [...shared]) if (!set.has(task)) shared.delete(task);
  }
  return shared.size;
}

function markdown(arms, baselineName) {
  assert.equal(new Set(arms.map(a=>a.name)).size,arms.length,'Duplicate arm');
  assert(arms.some(a=>a.name===baselineName),'Unknown baseline');
  for (const arm of arms) taskMap(arm.report);
  const lines = ['# EVO benchmark scorecard', ''];
  lines.push(`Matched tasks: ${matchedTasks(arms.map((arm) => arm.report))}`);
  const warnings = [];
  const models = new Set(arms.map((arm) => arm.report.model).filter(Boolean));
  if (models.size > 1) warnings.push(`arms ran different models: ${[...models].join(', ')}`);
  const suites = new Set(arms.map((arm) => arm.report.suite).filter(Boolean));
  if (suites.size > 1) warnings.push(`arms ran different suites: ${[...suites].join(', ')}`);
  if (warnings.length) lines.push('', ...warnings.map((warning) => `> ${warning}`));
  lines.push(
    '',
    '| Arm | Model | Solved | Pass rate | Tokens | Tokens/solve | Median ms | False completions |',
    '|---|---|---:|---:|---:|---:|---:|---:|',
  );
  for (const arm of arms) {
    const summary = armSummary(arm.report);
    lines.push(
      `| ${arm.name} | ${summary.model ?? '—'} | ${summary.solved}/${summary.attempts} | ` +
        `${(summary.passRate * 100).toFixed(1)}% | ${summary.missingTokens ? 'incomplete' : summary.tokens} | ` +
        `${summary.tokensPerSolve ?? '—'} | ${summary.medianDurationMs ?? '—'} | ` +
        `${summary.falseCompletions} |`,
    );
  }
  const baseline = arms.find((arm) => arm.name === baselineName) ?? arms[0];
  lines.push(
    '',
    `Paired against **${baseline.name}** (exact two-sided sign test)`,
    '',
    '| Arm | Task pairs | Wins | Losses | Ties | p |',
    '|---|---:|---:|---:|---:|---:|',
  );
  for (const arm of arms) {
    if (arm.name === baseline.name) continue;
    const pair = pairedSign(arm.report, baseline.report);
    lines.push(
      `| ${arm.name} | ${pair.tasks} | ${pair.wins} | ${pair.losses} | ${pair.ties} | ${pair.p.toFixed(4)} |`,
    );
  }
  lines.push('', 'A p-value above 0.05 is not evidence of improvement.', '');
  return lines.join('\n');
}

function selfTest() {
  const baseline = {
    model: 'm',
    suite: 's',
    results: [
      { task: 't1', ok: true, tokens: 10 },
      { task: 't2', ok: false, tokens: 20 },
      { task: 't3', ok: false, tokens: 30 },
      { task: 't4', ok: true, tokens: 40 },
    ],
  };
  const challenger = {
    model: 'm',
    suite: 's',
    results: [
      { task: 't1', ok: true, tokens: 12 },
      { task: 't2', ok: true, tokens: 22 },
      { task: 't3', ok: true, tokens: 32 },
      { task: 't4', ok: true, tokens: 42 },
    ],
  };
  const summary = armSummary(baseline);
  assert.equal(summary.solved, 2);
  assert.equal(summary.tokens, 100);
  assert.equal(summary.tokensPerSolve, 50);
  assert.equal(summary.missingTokens, 0);
  const pair = pairedSign(challenger, baseline);
  assert.equal(pair.tasks, 4);
  assert.equal(pair.wins, 2);
  assert.equal(pair.losses, 0);
  assert.ok(Math.abs(signTest(2, 0) - 0.5) < 1e-12);
  assert.ok(signTest(7, 1) > 0.06 && signTest(7, 1) < 0.08);
  assert.equal(signTest(0, 0), 1);
  const live = {results:[{task:'a',pass:false,elapsedMs:10,status:'completed'},
    {task:'a',repetition:1,pass:true,elapsedMs:30}]};
  assert.equal(armSummary(live).falseCompletions,1);
  assert.equal(armSummary(live).medianDurationMs,20);
  assert.equal(pairedSign(live,live).tasks,1);
  assert.throws(()=>pairedSign({...live,maxTurns:3},live));
  assert.throws(()=>taskMap({results:[live.results[0],live.results[0]]}));
  assert.equal(matchedTasks([baseline, challenger]), 4);
  const md = markdown(
    [
      { name: 'standard', report: baseline },
      { name: 'careful', report: challenger },
    ],
    'standard',
  );
  assert.ok(md.includes('| careful | 4 | 2 | 0 | 2 |'));
  console.log('evo-bench self-test: ok');
}

function main() {
  const args = process.argv.slice(2);
  if (args.includes('--self-test')) {
    selfTest();
    return;
  }
  const arms = [];
  let baseline = null;
  let out = null;
  for (let i = 0; i < args.length; i += 1) {
    if (args[i] === '--arm') {
      const [name, path] = String(args[i + 1] ?? '').split('=');
      if (!name || !path) throw new Error('--arm needs name=path');
      arms.push({ name, report: JSON.parse(fs.readFileSync(path, 'utf8')) });
      i += 1;
    } else if (args[i] === '--baseline') {
      baseline = args[i + 1];
      i += 1;
    } else if (args[i] === '--out') {
      out = args[i + 1];
      i += 1;
    } else {
      throw new Error(`unknown argument: ${args[i]}`);
    }
  }
  if (arms.length === 0) {
    throw new Error('at least one --arm name=path is required (or --self-test)');
  }
  const text = markdown(arms, baseline ?? arms[0].name);
  if (out) fs.writeFileSync(out, text);
  else process.stdout.write(text);
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  try {
    main();
  } catch (error) {
    console.error(String(error.message ?? error));
    process.exit(2);
  }
}
