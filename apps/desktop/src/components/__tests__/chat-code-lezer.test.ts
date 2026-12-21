import { describe, expect, it } from 'vitest';
import { getLanguage, highlightText } from '../chat-code-lezer';

function linesOf(code: string, lang: NonNullable<Awaited<ReturnType<typeof getLanguage>>>): string[] {
  const nodes = highlightText(code, lang);
  const lines: string[] = [''];
  for (const node of nodes) {
    if (node.kind === 'break') lines.push('');
    else lines[lines.length - 1] += node.value;
  }
  return lines;
}

describe('highlightText', () => {
  it('preserves every line break instead of collapsing the block', async () => {
    const lang = await getLanguage('tsx');
    expect(lang).not.toBeNull();
    const code = [
      "import { useState } from 'react';",
      '',
      'export function useThing() {',
      '  const [v] = useState(0);',
      '  return v;',
      '}',
    ].join('\n');

    expect(linesOf(code, lang!)).toEqual([
      "import { useState } from 'react';",
      '',
      'export function useThing() {',
      '  const [v] = useState(0);',
      '  return v;',
      '}',
    ]);
  });

  it('keeps highlighting classes on tokens', async () => {
    const lang = await getLanguage('ts');
    const nodes = highlightText('const answer = 42;', lang!);
    expect(nodes.some((n) => n.kind === 'text' && n.cls.includes('tok-keyword'))).toBe(true);
    expect(nodes.some((n) => n.kind === 'text' && n.cls.includes('tok-number'))).toBe(true);
  });

  it('ends with the trailing newline as an empty line', async () => {
    const lang = await getLanguage('js');
    expect(linesOf('const a = 1;\n', lang!)).toEqual(['const a = 1;', '']);
  });
});
