import { describe, expect, it } from 'vitest';
import {
  diagnosticTone,
  flattenSymbols,
  isPathInsideRoot,
  normalizeScopePath,
  symbolKindLabel,
} from '../fileLsp';
import type { AgentLspSymbol } from '../../../lib/api/agentLsp';

describe('isPathInsideRoot', () => {
  it('accepts the root itself and descendants on Windows paths', () => {
    expect(isPathInsideRoot('C:/fixture-project', 'C:/fixture-project')).toBe(true);
    expect(isPathInsideRoot('C:/fixture-project', 'C:/fixture-project/src/app.ts')).toBe(true);
    expect(isPathInsideRoot('C:\\fixture-project', 'src\\app.ts')).toBe(true);
    expect(isPathInsideRoot('C:/fixture-project', 'c:/FIXTURE-PROJECT/src/app.ts')).toBe(true);
  });

  it('rejects sibling folders and traversal that leaves the checkout', () => {
    expect(isPathInsideRoot('C:/fixture-project', 'C:/fixture-project-other/app.ts')).toBe(false);
    expect(isPathInsideRoot('C:/fixture-project', '../outside.ts')).toBe(false);
    expect(isPathInsideRoot('C:/fixture-project', 'src/../../outside.ts')).toBe(false);
    expect(isPathInsideRoot('C:/fixture-project', 'C:/elsewhere/app.ts')).toBe(false);
  });

  it('handles POSIX roots and keeps case sensitivity', () => {
    expect(isPathInsideRoot('/repo', '/repo/src/app.ts')).toBe(true);
    expect(isPathInsideRoot('/repo', '/repo2/src/app.ts')).toBe(false);
    expect(isPathInsideRoot('/repo', '/Repo/src/app.ts')).toBe(false);
    expect(normalizeScopePath('/repo/src/../app.ts')).toBe('/repo/app.ts');
  });
});

describe('symbol helpers', () => {
  const tree: AgentLspSymbol[] = [
    {
      name: 'RunGuard',
      kind: 23,
      detail: 'struct',
      line: 10,
      character: 1,
      children: [
        { name: 'settle', kind: 6, detail: 'fn', line: 14, character: 5 },
      ],
    },
    { name: 'run', kind: 12, detail: 'fn', line: 30, character: 1 },
  ];

  it('flattens children with depth for a compact list', () => {
    expect(flattenSymbols(tree)).toEqual([
      { symbol: tree[0], depth: 0 },
      { symbol: tree[0].children![0], depth: 1 },
      { symbol: tree[1], depth: 0 },
    ]);
  });

  it('maps the LSP kind numbers to readable labels', () => {
    expect(symbolKindLabel(12)).toBe('Function');
    expect(symbolKindLabel(23)).toBe('Struct');
    expect(symbolKindLabel(999)).toBe('Symbol');
  });
});

describe('diagnosticTone', () => {
  it('maps severity words onto the four panel tones', () => {
    expect(diagnosticTone('Error')).toBe('error');
    expect(diagnosticTone('Warning')).toBe('warning');
    expect(diagnosticTone('Info')).toBe('info');
    expect(diagnosticTone('Hint')).toBe('hint');
    expect(diagnosticTone('unknown')).toBe('info');
  });
});
