import { describe, expect, it } from 'vitest';
import {
  parseInline,
  parseMarkdown,
  MAX_MARKDOWN_NESTING,
  TABLE_COLUMN_CAP,
  TABLE_ROW_CAP,
} from '../markdown-ast';

/**
 * Payload caps. The parser recurses through quotes, lists and inline labels,
 * so a pathological stream must stop at the depth limit instead of
 * overflowing the stack and blanking the transcript.
 */
describe('markdown payload limits', () => {
  it('keeps a 5000-level quote chain from overflowing', () => {
    const source = `${'>'.repeat(5000)} deep`;
    expect(() => parseMarkdown(source)).not.toThrow();
    const text = JSON.stringify(parseMarkdown(source));
    expect(text).toContain('deep');
  });

  it('keeps deeply nested lists from overflowing', () => {
    const source = Array.from({ length: 400 }, (_, i) => `${'  '.repeat(i)}- item ${i}`).join('\n');
    expect(() => parseMarkdown(source)).not.toThrow();
  });

  it('keeps deeply nested inline markers from overflowing', () => {
    const brackets = `${'['.repeat(3000)}x${']'.repeat(3000)}`;
    expect(() => parseInline(brackets)).not.toThrow();
    const images = `${'!['.repeat(3000)}x${'](x.png)'.repeat(3000)}`;
    expect(() => parseMarkdown(images)).not.toThrow();
  });

  it('stops nesting at the documented depth', () => {
    const source = `${'>'.repeat(MAX_MARKDOWN_NESTING + 10)} tail`;
    const text = JSON.stringify(parseMarkdown(source));
    expect(text).toContain('nested content truncated at the depth limit');
  });

  it('caps a runaway table by rows and columns and says so', () => {
    const cols = TABLE_COLUMN_CAP + 10;
    const row = `| ${Array.from({ length: cols }, (_, i) => `c${i}`).join(' | ')} |`;
    const header = `| ${Array.from({ length: cols }, (_, i) => `h${i}`).join(' | ')} |`;
    const delim = `| ${Array.from({ length: cols }, () => '---').join(' | ')} |`;
    const nodes = parseMarkdown([header, delim, ...Array.from({ length: TABLE_ROW_CAP + 5 }, () => row)].join('\n'));
    const table = nodes.find((node) => node.type === 'table');
    expect(table?.type).toBe('table');
    if (table?.type !== 'table') return;
    expect(table.header).toHaveLength(TABLE_COLUMN_CAP);
    expect(table.rows).toHaveLength(TABLE_ROW_CAP);
    expect(table.rows[0]).toHaveLength(TABLE_COLUMN_CAP);
    expect(table.truncated).toBe(true);
  });

  it('leaves an ordinary table untruncated', () => {
    const nodes = parseMarkdown('| a | b |\n| --- | --- |\n| 1 | 2 |');
    const table = nodes.find((node) => node.type === 'table');
    expect(table?.type).toBe('table');
    if (table?.type !== 'table') return;
    expect(table.truncated).toBeUndefined();
    expect(table.rows).toHaveLength(1);
  });
});
