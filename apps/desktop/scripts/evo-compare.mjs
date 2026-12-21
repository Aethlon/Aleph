// Compare matched reports without printing prompts, source, or model responses.
import { readFileSync } from 'node:fs';
import assert from 'node:assert/strict';
import { pathToFileURL } from 'node:url';

export function compare(before, after) {
  for (const key of ['suite', 'provider', 'model', 'maxTurns', 'taskTimeoutMs']) {
    assert.equal(before[key], after[key], `Unmatched ${key}`);
  }
  function index(report) {
    const tasks = new Map();
    for (const row of report.results) {
      assert(!tasks.has(row.task), `Duplicate ${row.task}`);
      assert.equal(typeof row.pass, 'boolean');
      if (row.actualProvider) assert.equal(row.actualProvider, report.provider);
      if (row.actualModel) assert.equal(row.actualModel, report.model);
      tasks.set(row.task, row);
    }
    return tasks;
  }
  const a = index(before);
  const b = index(after);
  assert(a.size > 0 && a.size === b.size);
  const pairs = [...a].map(([task, old]) => {
    const fresh = b.get(task);
    assert(fresh, `Missing ${task}`);
    return { task, before: old.pass, after: fresh.pass,
      outcome: fresh.evo?.outcome ?? 'missing',
      tokenDelta: Number.isFinite(old.tokens) && Number.isFinite(fresh.tokens)
        ? fresh.tokens - old.tokens : null,
      elapsedDeltaMs: fresh.elapsedMs - old.elapsedMs };
  });
  const gains = pairs.filter(p => !p.before && p.after).length;
  const losses = pairs.filter(p => p.before && !p.after).length;
  // Exact two-sided paired sign test; ties contribute no directional evidence.
  const n = gains + losses;
  let term = 2 ** -n;
  let tail = term;
  for (let i = 1; i <= Math.min(gains, losses); i++) {
    term *= (n - i + 1) / i;
    tail += term;
  }
  function summarize({ results }) {
    const solved = results.filter(x => x.pass).length;
    const missing = results.filter(x => !Number.isFinite(x.tokens)).length;
    const tokens = results.reduce((sum, x) => sum + (x.tokens ?? 0), 0);
    return { solved, attempts: results.length, reportedTokens: tokens, missing,
      tokensPerSolve: missing || !solved ? null : Math.round(tokens / solved),
      completedWithoutPass: results.filter(x => x.status === 'completed' && !x.pass).length,
      elapsedMs: results.reduce((sum, x) => sum + x.elapsedMs, 0),
      acknowledged: results.filter(x => x.evo?.episodeId).length };
  }
  return { before: summarize(before), after: summarize(after), gains, losses,
    pairedP: Math.min(1, 2 * tail), pairs };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const reports = process.argv.slice(2).map(path => JSON.parse(readFileSync(path, 'utf8')));
  assert.equal(reports.length, 2, 'Expected before.json and after.json');
  console.log(JSON.stringify(compare(...reports), null, 2));
}
