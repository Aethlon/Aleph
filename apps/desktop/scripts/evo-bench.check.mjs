import test from 'node:test';
import assert from 'node:assert/strict';
import { armSummary, pairedSign } from './evo-bench.mjs';

const baseline = {
  model: 'model-a', provider: 'local', suite: 'incident', maxTurns: 32, taskTimeoutMs: 180000,
  results: [{ task: 'recovery', fixtureHash: 'a', pass: false, status: 'completed', tokens: 40, elapsedMs: 100 }],
};

for (const [label, change] of [
  ['fixture changed', {fixtureHash: 'b'}],
  ['provider fallback', {actualProvider: 'other'}],
  ['model fallback', {actualModel: 'model-b'}],
  ['missing verdict', {pass: undefined}],
  ['unmatched repetition', {repetition: 2}],
  ['delegation', {category: 'delegation'}],
]) {
  test(`refuse comparison: ${label}`, () => {
    const results = [{...baseline.results[0], ...change}];
    assert.throws(() => pairedSign({...baseline, results}, baseline));
  });
}

test('missing timeout usage cannot create a token saving', () => {
  const result = armSummary({results: [
    {...baseline.results[0], pass: true},
    {task: 'disconnect', status: 'error', pass: false, tokens: null},
  ]});
  assert.equal(result.tokensPerSolve, null);
  assert.equal(result.medianDurationMs, null);
  assert.equal(result.falseCompletions, 0);
});

test('five runs per fixture still contribute one vote', () => {
  const results = Array.from({length: 5}, (_, repetition) => ({...baseline.results[0], repetition}));
  const fresh = results.map(row=>({...row, pass:true})).reverse();
  assert.deepEqual(pairedSign({...baseline, results:fresh}, {...baseline, results}),
    {tasks:1,wins:1,losses:0,ties:0,p:1});
});
