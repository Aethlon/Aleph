import { describe, expect, it } from 'vitest';
import {
  computeLanes,
  parseCommitMessage,
  parseMergeSubject,
  parseRichLogLine,
} from '../lanes';

describe('git lanes and commit timeline helpers', () => {
  it('parses rich git log lines including merge parents and refs', () => {
    const line =
      'abc12345|parent1 parent2|Yuki Sato|38m ago|Merge pull request #12 from acme/invoice-pdf|HEAD -> main, tag: v1.2|164|8';
    const parsed = parseRichLogLine(line);
    expect(parsed).not.toBeNull();
    expect(parsed?.hash).toBe('abc12345');
    expect(parsed?.parents).toEqual(['parent1', 'parent2']);
    expect(parsed?.refs).toEqual(['HEAD -> main', 'tag: v1.2']);
    expect(parsed?.insertions).toBe(164);
    expect(parsed?.deletions).toBe(8);
  });

  it('extracts source and target branch pills for merge subjects', () => {
    expect(parseMergeSubject("Merge branch 'invoice-pdf' into main")).toEqual({
      source: 'invoice-pdf',
      target: 'main',
    });
    expect(parseMergeSubject('Merge pull request #42 from feature/tax-rates')).toEqual({
      source: '#42 (feature/tax-rates)',
      target: '',
    });
    expect(parseMergeSubject('Fix rounding in proration.ts')).toBeNull();
  });

  it('parses conventional commit prefixes cleanly', () => {
    const parsed = parseCommitMessage('fix(billing): Bump version in package.json');
    expect(parsed).not.toBeNull();
    expect(parsed?.tag).toBe('fix');
    expect(parsed?.text).toBe('Bump version in package.json');
  });

  it('assigns parallel merge lanes for branched commits', () => {
    const raw = [
      parseRichLogLine('c3|c2 c1b|Alice|10m ago|Merge feature into main|HEAD -> main|10|2')!,
      parseRichLogLine('c1b|c1|Alice|15m ago|Add feature file||8|0')!,
      parseRichLogLine('c2|c1|Bob|20m ago|Main tweak||2|2')!,
      parseRichLogLine('c1||Bob|30m ago|Initial commit||1|0')!,
    ];
    const laid = computeLanes(raw);
    expect(laid[0].lane).toBe(0);
    expect(laid[0].outgoing.length).toBeGreaterThanOrEqual(2);
    expect(laid[1].lane).toBe(1);
    expect(laid[2].lane).toBe(0);
  });
});
