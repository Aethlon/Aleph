/**
 * Blast-radius projection.
 *
 * `projectBlastRadius` is what turns the backend's three flat lists
 * (dependents, closure, cycle members) into the depth-ordered tree the panel
 * draws. These assertions pin the parts that are easy to get quietly wrong:
 * merging a file that appears in both lists, ordering by hop distance, banding
 * the *unnormalised* `risk_score`, and the leaf case - which must read as "the
 * index knows of nothing", never as "safe to change".
 */
import { describe, it, expect } from 'vitest';
import {
  classifyImpactError,
  depthLabel,
  describeBlastRadius,
  projectBlastRadius,
  riskLevel,
  type ImpactResult,
} from '../../../lib/api/impact';

function result(over: Partial<ImpactResult> = {}): ImpactResult {
  return {
    direct_deps: [],
    dependents: [],
    transitive_impact: [],
    risk_score: 0,
    in_cycle: false,
    cycle_members: [],
    ...over,
  };
}

const CALLER = (name: string, path: string, line = 10) => ({ name, file_path: path, kind: 'function', line });

describe('riskLevel', () => {
  it('bands the backend score, which is unbounded on the Rust side', () => {
    // risk_score = dependents*0.3 + coupling*0.3 + maxDepth*0.2 + files*0.2
    // (impact_analyzer.rs:381) has no normalisation, so 1.0 is not the top.
    expect(riskLevel(0)).toBe('low');
    expect(riskLevel(1.9)).toBe('low');
    expect(riskLevel(2)).toBe('moderate');
    expect(riskLevel(4.9)).toBe('moderate');
    expect(riskLevel(5)).toBe('high');
    expect(riskLevel(9.9)).toBe('high');
    expect(riskLevel(10)).toBe('severe');
    expect(riskLevel(40)).toBe('severe');
  });

  it('never bands a symbol in a dependency cycle below high', () => {
    // A member of a strongly-connected component cannot be changed alone, so
    // the graph shape outranks a small numeric score.
    expect(riskLevel(0.4, true)).toBe('high');
    expect(riskLevel(1.9, true)).toBe('high');
    expect(riskLevel(7, true)).toBe('severe');
    expect(riskLevel(12, true)).toBe('severe');
  });

  it('treats a missing or non-finite score as zero', () => {
    expect(riskLevel(Number.NaN)).toBe('low');
    expect(riskLevel(-3)).toBe('low');
  });
});

describe('projectBlastRadius', () => {
  it('returns an empty, leaf projection for a symbol nothing references', () => {
    const blast = projectBlastRadius('orphan', result(), 'src/orphan.ts');
    expect(blast.isLeaf).toBe(true);
    expect(blast.affectedFileCount).toBe(0);
    expect(blast.groups).toEqual([]);
    expect(blast.maxDepth).toBe(0);
    // The wording has to stay honest: this is a statement about the index.
    expect(describeBlastRadius(blast)).toMatch(/Nothing in the index/);
  });

  it('survives a null result without throwing', () => {
    const blast = projectBlastRadius('missing', null, null);
    expect(blast.isLeaf).toBe(true);
    expect(blast.riskScore).toBe(0);
    expect(blast.riskLevel).toBe('low');
  });

  it('puts direct dependents at depth 1 and transitive-only files at their own depth', () => {
    const blast = projectBlastRadius(
      'computeTotal',
      result({
        dependents: [CALLER('renderInvoice', 'src/ui/invoice.ts', 42)],
        transitive_impact: [
          { path: 'src/reports/daily.ts', affected_symbols: ['dailyReport'], depth: 2 },
          { path: 'src/api/client.ts', affected_symbols: ['fetchInvoice'], depth: 1 },
        ],
      }),
      'src/billing/compute.ts',
    );

    expect(blast.maxDepth).toBe(2);
    expect(blast.groups.map((g) => g.depth)).toEqual([1, 2]);
    expect(blast.groups[0].label).toBe('Direct dependents');
    expect(blast.groups[1].label).toBe('One hop out');
    expect(blast.groups[0].nodes.map((n) => n.path)).toEqual(['src/api/client.ts', 'src/ui/invoice.ts']);
    expect(blast.groups[1].nodes.map((n) => n.path)).toEqual(['src/reports/daily.ts']);
    expect(blast.affectedFileCount).toBe(3);
  });

  it('marks a file that is both a direct dependent and in the closure as "both"', () => {
    const blast = projectBlastRadius(
      'loadConfig',
      result({
        dependents: [CALLER('readSettings', 'src/app/settings.ts', 7)],
        transitive_impact: [
          { path: 'src/app/settings.ts', affected_symbols: ['readSettings', 'watch'], depth: 1 },
          { path: 'src/app/watch.ts', affected_symbols: ['watch'], depth: 2 },
        ],
      }),
      'src/app/config.ts',
    );
    const settings = blast.groups[0].nodes.find((n) => n.path === 'src/app/settings.ts');
    expect(settings?.bucket).toBe('both');
    expect(settings?.dependentSymbols).toEqual(['readSettings']);
    expect(settings?.affectedSymbols).toEqual(expect.arrayContaining(['readSettings', 'watch']));
  });

  it('keeps the minimum depth when the closure and the dependents disagree', () => {
    const blast = projectBlastRadius(
      'handler',
      result({
        dependents: [CALLER('route', 'src/router.ts', 3)],
        transitive_impact: [{ path: 'src/router.ts', affected_symbols: ['route'], depth: 3 }],
      }),
      'src/handler.ts',
    );
    expect(blast.groups[0].depth).toBe(1);
    expect(blast.affectedFiles).toEqual(['src/router.ts']);
  });

  it('excludes the file the symbol was resolved in from the blast radius', () => {
    const blast = projectBlastRadius(
      'total',
      result({
        dependents: [
          CALLER('total', 'src/billing.ts', 1),
          CALLER('render', 'src/ui.ts', 9),
        ],
      }),
      'src/billing.ts',
    );
    expect(blast.affectedFiles).toEqual(['src/ui.ts']);
    expect(blast.affectedFileCount).toBe(1);
  });

  it('carries cycle membership and the other members through to the panel', () => {
    const blast = projectBlastRadius(
      'ping',
      result({ in_cycle: true, cycle_members: ['pong', 'loop'], risk_score: 0.2 }),
    );
    expect(blast.inCycle).toBe(true);
    expect(blast.cycleMembers).toEqual(['pong', 'loop']);
    expect(blast.riskLevel).toBe('high');
  });

  it('drops a closure node that names no symbols at all', () => {
    const blast = projectBlastRadius(
      'x',
      result({ transitive_impact: [{ path: 'src/empty.ts', affected_symbols: [], depth: 2 }] }),
    );
    expect(blast.isLeaf).toBe(true);
  });

  it('sorts within a depth group by path so the tree is stable across refreshes', () => {
    const blast = projectBlastRadius(
      'x',
      result({
        transitive_impact: [
          { path: 'src/z.ts', affected_symbols: ['z'], depth: 1 },
          { path: 'src/a.ts', affected_symbols: ['a'], depth: 1 },
          { path: 'src/m.ts', affected_symbols: ['m'], depth: 1 },
        ],
      }),
    );
    expect(blast.affectedFiles).toEqual(['src/a.ts', 'src/m.ts', 'src/z.ts']);
  });

  it('describes a direct-only blast radius without claiming a hop count', () => {
    const blast = projectBlastRadius(
      'total',
      result({ dependents: [CALLER('render', 'src/ui.ts', 9)] }),
      'src/billing.ts',
    );
    expect(describeBlastRadius(blast)).toBe('1 symbol in 1 file reference this.');
  });

  it('describes a travelling blast radius with its reach', () => {
    const blast = projectBlastRadius(
      'total',
      result({
        dependents: [CALLER('render', 'src/ui.ts', 9)],
        transitive_impact: [{ path: 'src/api.ts', affected_symbols: ['fetch'], depth: 3 }],
      }),
      'src/billing.ts',
    );
    expect(describeBlastRadius(blast)).toMatch(/1 symbol reference this directly/);
    expect(describeBlastRadius(blast)).toMatch(/2 files up to 3 hops out/);
  });
});

describe('depthLabel', () => {
  it('names the near rings in words and counts the rest', () => {
    expect(depthLabel(1)).toBe('Direct dependents');
    expect(depthLabel(2)).toBe('One hop out');
    expect(depthLabel(3)).toBe('Two hops out');
    expect(depthLabel(9)).toBe('8 hops out');
  });
});

describe('classifyImpactError', () => {
  it('separates "not indexed" from a real backend failure', () => {
    // The backend errors rather than returning an empty result for an unknown
    // name (impact_analyzer.rs:236/246). Collapsing the two would let the panel
    // claim "nothing uses this" about a symbol it simply has never seen.
    expect(classifyImpactError(new Error("Symbol 'foo' not found in 'src/a.ts'"))).toMatchObject({
      failure: 'not-indexed',
    });
    expect(classifyImpactError('Symbol foo not found')).toMatchObject({ failure: 'not-indexed' });
    expect(classifyImpactError(new Error('database is locked'))).toMatchObject({ failure: 'backend' });
    expect(classifyImpactError({ message: 'database is locked' })).toMatchObject({ failure: 'backend' });
  });

  it('always returns a printable message', () => {
    expect(classifyImpactError(new Error('')).message.length).toBeGreaterThan(0);
    expect(classifyImpactError(undefined).message.length).toBeGreaterThan(0);
  });
});
