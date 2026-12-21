import { describe, expect, it } from 'vitest';
import {
  parseInline,
  parseMarkdown,
  markdownToText,
  type MdInline,
  type MdNode,
} from '../../../packages/markdown/markdown-ast';

const text = (v: string): MdInline => ({ type: 'text', value: v });
const code = (v: string): MdInline => ({ type: 'code', value: v });
const link = (href: string, label: string): MdInline => ({
  type: 'link',
  href,
  children: [text(label)],
});

const first = (nodes: MdNode[], type: MdNode['type']): MdNode => {
  const n = nodes.find((x) => x.type === type);
  if (!n) throw new Error(`no ${type} in ${JSON.stringify(nodes.map((x) => x.type))}`);
  return n;
};

// -----------------------------------------------------------------------------
// Fenced code
// -----------------------------------------------------------------------------

describe('fenced code blocks', () => {
  it('parses a language-tagged fence and keeps the body verbatim', () => {
    const nodes = parseMarkdown('```ts\nconst a = 1;\n```');
    expect(nodes).toHaveLength(1);
    const node = nodes[0];
    expect(node.type).toBe('code');
    if (node.type !== 'code') return;
    expect(node.lang).toBe('ts');
    expect(node.code).toBe('const a = 1;');
    expect(node.closed).toBe(true);
  });

  it('treats a nested ``` inside a ~~~ fence as content, not a new fence', () => {
    const src = ['~~~markdown', '```js', 'const a = 1;', '```', '~~~'].join('\n');
    const node = parseMarkdown(src)[0];
    expect(node.type).toBe('code');
    if (node.type !== 'code') return;
    expect(node.lang).toBe('markdown');
    expect(node.code).toBe('```js\nconst a = 1;\n```');
    expect(node.closed).toBe(true);
  });

  it('requires the closing fence to be at least as long as the opener', () => {
    const src = ['````', '```', 'still inside', '````'].join('\n');
    const node = parseMarkdown(src)[0];
    expect(node.type).toBe('code');
    if (node.type !== 'code') return;
    expect(node.code).toBe('```\nstill inside');
    expect(node.closed).toBe(true);
  });

  it('marks an unterminated fence as unclosed and consumes the rest of the input', () => {
    const src = 'intro\n\n```py\nprint(1)\nprint(2)\n\ntrailing prose';
    const nodes = parseMarkdown(src);
    const node = first(nodes, 'code');
    if (node.type !== 'code') return;
    expect(node.closed).toBe(false);
    expect(node.code).toBe('print(1)\nprint(2)\n\ntrailing prose');
    expect(nodes[0].type).toBe('paragraph');
  });

  it('does not let a closing fence with trailing text close the block', () => {
    const src = ['```js', 'a();', '``` js', 'b();', '```'].join('\n');
    const node = parseMarkdown(src)[0];
    if (node.type !== 'code') return;
    expect(node.code).toBe('a();\n``` js\nb();');
  });

  it('strips the fence indentation but keeps deeper indentation', () => {
    const src = ['  ```', '  a', '    b', '  ```'].join('\n');
    const node = parseMarkdown(src)[0];
    if (node.type !== 'code') return;
    expect(node.code).toBe('a\n  b');
  });

  it('does not open a fence at 4+ spaces of indent (that is an indented code block)', () => {
    const node = parseMarkdown('    ```\n    not a fence').find((n) => n.type === 'code');
    expect(node).toBeDefined();
    if (node?.type !== 'code') return;
    expect(node.lang).toBe('');
    expect(node.code).toBe('```\nnot a fence');
  });
});

// -----------------------------------------------------------------------------
// Inline code
// -----------------------------------------------------------------------------

describe('inline code', () => {
  it('parses a simple span', () => {
    expect(parseInline('run `npm test` now')).toEqual([text('run '), code('npm test'), text(' now')]);
  });

  it('supports a backtick inside a double-backtick span', () => {
    expect(parseInline('``a ` b``')).toEqual([code('a ` b')]);
  });

  it('supports double backticks inside a triple-backtick span', () => {
    expect(parseInline('```x``y```')).toEqual([code('x``y')]);
  });

  it('leaves an unmatched backtick run as literal text', () => {
    expect(parseInline('a ` b')).toEqual([text('a ` b')]);
  });

  it('does not consume the rest of the line on an unmatched long run', () => {
    expect(parseInline('``` unclosed then **bold**')).toEqual([
      text('``` unclosed then '),
      { type: 'strong', children: [text('bold')] },
    ]);
  });

  it('trims the single padding space CommonMark removes', () => {
    expect(parseInline('`` ` ``')).toEqual([code('`')]);
  });

  it('keeps emphasis markers inside a code span literal', () => {
    expect(parseInline('`**not bold**`')).toEqual([code('**not bold**')]);
  });
});

// -----------------------------------------------------------------------------
// Links, images, autolinks
// -----------------------------------------------------------------------------

describe('links', () => {
  it('parses an inline link', () => {
    expect(parseInline('see [docs](https://haru.dev)')).toEqual([
      text('see '),
      { type: 'link', href: 'https://haru.dev', children: [text('docs')] },
    ]);
  });

  it('parses a link with a title', () => {
    const n = parseInline('[a](/b "Title")')[0];
    expect(n).toMatchObject({ type: 'link', href: '/b', title: 'Title' });
  });

  it('parses an angle-bracket destination containing a space', () => {
    const n = parseInline('[a](</my file.md>)')[0];
    expect(n).toMatchObject({ type: 'link', href: '/my file.md' });
  });

  it('parses a parenthesised destination with balanced parens', () => {
    const n = parseInline('[a](/b(c))')[0];
    expect(n).toMatchObject({ type: 'link', href: '/b(c)' });
  });

  it('parses bold text inside a link label', () => {
    const n = parseInline('[**bold**](https://x.dev)')[0];
    if (n.type !== 'link') throw new Error('expected link');
    expect(n.children).toEqual([{ type: 'strong', children: [text('bold')] }]);
  });

  it('leaves a bracketed run without a destination as text', () => {
    expect(parseInline('[todo] and [more]')).toEqual([text('[todo] and [more]')]);
  });

  it('parses an angle autolink', () => {
    expect(parseInline('<https://haru.dev/x>')).toEqual([link('https://haru.dev/x', 'https://haru.dev/x')]);
  });

  it('autolinks a bare URL but not a trailing full stop', () => {
    expect(parseInline('go to https://haru.dev/docs.')).toEqual([
      text('go to '),
      link('https://haru.dev/docs', 'https://haru.dev/docs'),
      text('.'),
    ]);
  });

  it('parses an image and uses alt text for the label', () => {
    const n = parseInline('![the *chart*](./c.png)')[0];
    expect(n).toEqual({ type: 'image', src: './c.png', alt: 'the chart' });
  });
});

// -----------------------------------------------------------------------------
// Emphasis
// -----------------------------------------------------------------------------

describe('emphasis', () => {
  it('parses strong, em, del and nested emphasis', () => {
    expect(parseInline('**b** *i* ~~d~~')).toEqual([
      { type: 'strong', children: [text('b')] },
      text(' '),
      { type: 'em', children: [text('i')] },
      text(' '),
      { type: 'del', children: [text('d')] },
    ]);
  });

  it('nests strong inside em', () => {
    const n = parseInline('*outer **inner** end*')[0];
    if (n.type !== 'em') throw new Error('expected em');
    expect(n.children).toEqual([
      text('outer '),
      { type: 'strong', children: [text('inner')] },
      text(' end'),
    ]);
  });

  it('does not treat snake_case words as emphasis', () => {
    expect(parseInline('call some_long_name here')).toEqual([text('call some_long_name here')]);
  });

  it('leaves an empty emphasis run as literal text', () => {
    expect(parseInline('a ** b')).toEqual([text('a ** b')]);
  });

  it('honours a backslash escape', () => {
    expect(parseInline('\\*not em\\*')).toEqual([text('*not em*')]);
  });

  it('marks a two-space line ending as a hard break', () => {
    expect(parseInline('one  \ntwo')).toEqual([text('one'), { type: 'break', hard: true }, text('two')]);
  });

  it('marks a single newline as a soft break', () => {
    expect(parseInline('one\ntwo')).toEqual([text('one'), { type: 'break', hard: false }, text('two')]);
  });
});

// -----------------------------------------------------------------------------
// Headings, rules, math
// -----------------------------------------------------------------------------

describe('headings, rules and math', () => {
  it('parses all six ATX levels and strips a closing hash run', () => {
    const nodes = parseMarkdown('# a\n## b\n### c\n#### d\n##### e\n###### f');
    expect(nodes.map((n) => (n.type === 'heading' ? n.depth : 0))).toEqual([1, 2, 3, 4, 5, 6]);
    expect(nodes[0]).toMatchObject({ type: 'heading', children: [text('a')] });
  });

  it('does not treat seven hashes as a heading', () => {
    const nodes = parseMarkdown('####### not a heading');
    expect(nodes[0].type).toBe('paragraph');
  });

  it('parses a setext heading from the preceding paragraph', () => {
    const nodes = parseMarkdown('Title\n=====\n\nSub\n---');
    expect(nodes[0]).toMatchObject({ type: 'heading', depth: 1 });
    expect(nodes[1]).toMatchObject({ type: 'heading', depth: 2 });
  });

  it('parses thematic breaks written three ways', () => {
    const nodes = parseMarkdown('---\n\n***\n\n___');
    expect(nodes.filter((n) => n.type === 'hr')).toHaveLength(3);
  });

  it('parses a $$ block and marks an unterminated one', () => {
    const a = parseMarkdown('$$\nE = mc^2\n$$')[0];
    expect(a).toMatchObject({ type: 'math', tex: 'E = mc^2', closed: true });
    const b = parseMarkdown('$$\nE = mc^2')[0];
    expect(b).toMatchObject({ type: 'math', closed: false });
  });

  it('parses inline math but leaves currency prose alone', () => {
    expect(parseInline('$x^2$')).toEqual([{ type: 'math', tex: 'x^2' }]);
    expect(parseInline('costs $5 and $6 total')).toEqual([text('costs $5 and $6 total')]);
  });
});

// -----------------------------------------------------------------------------
// Blockquotes
// -----------------------------------------------------------------------------

describe('blockquotes', () => {
  it('parses a one-line quote', () => {
    const n = first(parseMarkdown('> quoted'), 'blockquote');
    if (n.type !== 'blockquote') return;
    expect(n.children[0]).toMatchObject({ type: 'paragraph', children: [text('quoted')] });
  });

  it('joins consecutive quoted lines into one paragraph', () => {
    const n = first(parseMarkdown('> one\n> two'), 'blockquote');
    if (n.type !== 'blockquote') return;
    expect(n.children).toHaveLength(1);
  });

  it('parses a lazy continuation line inside the quote', () => {
    const n = first(parseMarkdown('> one\ntwo'), 'blockquote');
    if (n.type !== 'blockquote') return;
    expect(n.children[0]).toMatchObject({ type: 'paragraph', children: [text('one'), { type: 'break', hard: false }, text('two')] });
  });

  it('parses a nested quote', () => {
    const n = first(parseMarkdown('> outer\n> > inner'), 'blockquote');
    if (n.type !== 'blockquote') return;
    expect(first(n.children, 'blockquote')).toBeDefined();
  });

  it('parses a fenced block inside a quote', () => {
    const n = first(parseMarkdown('> ```js\n> a();\n> ```'), 'blockquote');
    if (n.type !== 'blockquote') return;
    expect(first(n.children, 'code')).toMatchObject({ lang: 'js', code: 'a();' });
  });

  it('parses a list inside a quote', () => {
    const n = first(parseMarkdown('> - a\n> - b'), 'blockquote');
    if (n.type !== 'blockquote') return;
    expect(first(n.children, 'list')).toMatchObject({ ordered: false });
  });

  it('keeps prose after a blank line out of the quote', () => {
    const nodes = parseMarkdown('> quoted\n\noutside');
    expect(nodes.map((n) => n.type)).toEqual(['blockquote', 'paragraph']);
  });
});

// -----------------------------------------------------------------------------
// Tables
// -----------------------------------------------------------------------------

describe('tables', () => {
  const src = ['| Name | Count |', '| :--- | ----: |', '| a | 1 |', '| b | 22 |'].join('\n');

  it('parses header, alignment and rows', () => {
    const n = first(parseMarkdown(src), 'table');
    if (n.type !== 'table') return;
    expect(n.align).toEqual(['left', 'right']);
    expect(n.header.map((c) => (c[0] as MdInline & { value: string }).value)).toEqual(['Name', 'Count']);
    expect(n.rows).toHaveLength(2);
    expect(n.rows[1][1][0]).toEqual(text('22'));
  });

  it('recognises a centre alignment cell', () => {
    const n = first(parseMarkdown('| a |\n| :-: |\n| 1 |'), 'table');
    if (n.type !== 'table') return;
    expect(n.align).toEqual(['center']);
  });

  it('works without the outer pipes', () => {
    const n = first(parseMarkdown('a | b\n--- | ---\n1 | 2'), 'table');
    expect(n).toBeDefined();
  });

  it('supports an escaped pipe inside a cell', () => {
    const n = first(parseMarkdown('| a | b |\n| --- | --- |\n| x \\| y | z |'), 'table');
    if (n.type !== 'table') return;
    expect(n.rows[0][0][0]).toEqual(text('x | y'));
  });

  it('pads a ragged body row instead of shifting columns', () => {
    const n = first(parseMarkdown('| a | b |\n| --- | --- |\n| 1 |'), 'table');
    if (n.type !== 'table') return;
    expect(n.rows[0]).toHaveLength(2);
  });

  it('is not a table when the header and delimiter disagree on column count', () => {
    const nodes = parseMarkdown('| a | b |\n| --- |\n| 1 | 2 |');
    expect(nodes.some((n) => n.type === 'table')).toBe(false);
  });

  it('is not a table when the delimiter row is prose', () => {
    const nodes = parseMarkdown('| a | b |\nnot a | delimiter |\n| 1 | 2 |');
    expect(nodes.some((n) => n.type === 'table')).toBe(false);
  });

  it('parses inline formatting inside cells', () => {
    const n = first(parseMarkdown('| a | b |\n| --- | --- |\n| `x` | **y** |'), 'table');
    if (n.type !== 'table') return;
    expect(n.rows[0][0][0]).toEqual(code('x'));
    expect(n.rows[0][1][0]).toEqual({ type: 'strong', children: [text('y')] });
  });
});

// -----------------------------------------------------------------------------
// Lists
// -----------------------------------------------------------------------------

describe('lists', () => {
  it('parses an unordered list', () => {
    const n = first(parseMarkdown('- a\n- b\n- c'), 'list');
    if (n.type !== 'list') return;
    expect(n.ordered).toBe(false);
    expect(n.items).toHaveLength(3);
    expect(n.tight).toBe(true);
  });

  it('parses an ordered list and keeps its start number', () => {
    const n = first(parseMarkdown('3. c\n4. d'), 'list');
    if (n.type !== 'list') return;
    expect(n.ordered).toBe(true);
    expect(n.start).toBe(3);
    expect(n.items).toHaveLength(2);
  });

  it('accepts every bullet marker', () => {
    for (const bullet of ['-', '*', '+']) {
      const n = first(parseMarkdown(`${bullet} a\n${bullet} b`), 'list');
      expect(n.type).toBe('list');
    }
  });

  it('parses task-list items and records their checked state', () => {
    const n = first(parseMarkdown('- [x] done\n- [ ] todo\n- plain'), 'list');
    if (n.type !== 'list') return;
    expect(n.items.map((i) => i.checked)).toEqual([true, false, undefined]);
  });

  it('strips the task marker out of the rendered text', () => {
    const n = first(parseMarkdown('- [x] done'), 'list');
    if (n.type !== 'list') return;
    const p = first(n.items[0].children, 'paragraph');
    if (p.type !== 'paragraph') return;
    expect(p.children).toEqual([text('done')]);
  });

  it('nests an unordered list two spaces deep', () => {
    const n = first(parseMarkdown('- a\n  - a1\n  - a2\n- b'), 'list');
    if (n.type !== 'list') return;
    expect(n.items).toHaveLength(2);
    const inner = first(n.items[0].children, 'list');
    expect(inner.type).toBe('list');
    if (inner.type !== 'list') return;
    expect(inner.items).toHaveLength(2);
  });

  it('nests an ordered list four spaces deep under a bullet', () => {
    const n = first(parseMarkdown('- a\n    1. one\n    2. two\n- b'), 'list');
    if (n.type !== 'list') return;
    expect(n.items).toHaveLength(2);
    const inner = first(n.items[0].children, 'list');
    if (inner.type !== 'list') return;
    expect(inner.ordered).toBe(true);
    expect(inner.items).toHaveLength(2);
  });

  it('nests a list three levels deep', () => {
    const n = first(parseMarkdown('- a\n  - b\n    - c\n- d'), 'list');
    if (n.type !== 'list') return;
    const l2 = first(n.items[0].children, 'list');
    if (l2.type !== 'list') return;
    const l3 = first(l2.items[0].children, 'list');
    expect(l3.type).toBe('list');
    expect(n.items).toHaveLength(2);
  });

  it('keeps a paragraph continuation inside its list item', () => {
    const n = first(parseMarkdown('- first line\n  continued\n- second'), 'list');
    if (n.type !== 'list') return;
    expect(n.items).toHaveLength(2);
    const p = first(n.items[0].children, 'paragraph');
    if (p.type !== 'paragraph') return;
    expect(p.children.map((c) => (c.type === 'text' ? c.value : '')).join('')).toContain('continued');
  });

  it('parses a fenced block inside a list item', () => {
    const n = first(parseMarkdown('- item\n\n  ```js\n  a();\n  ```\n\n- next'), 'list');
    if (n.type !== 'list') return;
    expect(n.items).toHaveLength(2);
    expect(first(n.items[0].children, 'code')).toMatchObject({ lang: 'js', code: 'a();' });
  });

  it('marks a blank-line-separated list as loose', () => {
    const n = first(parseMarkdown('- a\n\n- b'), 'list');
    if (n.type !== 'list') return;
    expect(n.tight).toBe(false);
  });

  it('keeps a tight list tight', () => {
    const n = first(parseMarkdown('- a\n- b'), 'list');
    if (n.type !== 'list') return;
    expect(n.tight).toBe(true);
  });

  it('does not swallow a following paragraph into the list', () => {
    const nodes = parseMarkdown('- a\n- b\n\nafter');
    expect(nodes.map((n) => n.type)).toEqual(['list', 'paragraph']);
  });

  it('does not treat a hyphen used as prose as a bullet', () => {
    const nodes = parseMarkdown('well - not a list\nnext');
    expect(nodes.every((n) => n.type !== 'list')).toBe(true);
  });

  it('separates a bullet list from a following ordered list', () => {
    const nodes = parseMarkdown('- a\n1. b');
    expect(nodes.filter((n) => n.type === 'list')).toHaveLength(2);
  });
});

// -----------------------------------------------------------------------------
// Mixed / regression documents
// -----------------------------------------------------------------------------

describe('mixed documents', () => {
  const doc = [
    '## Summary',
    '',
    'We changed `useEffect` and added a **guard**:',
    '',
    '```ts',
    'const x = 1;',
    '```',
    '',
    '| file | change |',
    '| :--- | ---: |',
    '| a.ts | +3 |',
    '',
    '- first',
    '  - nested',
    '- second',
    '',
    '> note: see [the spec](https://haru.dev/spec).',
    '',
    '```',
    'unterminated',
  ].join('\n');

  it('keeps every block in document order', () => {
    expect(parseMarkdown(doc).map((n) => n.type)).toEqual([
      'heading',
      'paragraph',
      'code',
      'table',
      'list',
      'blockquote',
      'code',
    ]);
  });

  it('reports the trailing fence as unclosed', () => {
    const parsed = parseMarkdown(doc);
    const last = parsed[parsed.length - 1];
    expect(last).toMatchObject({ type: 'code', lang: '', closed: false });
  });

  it('does not treat markdown syntax inside a fence as structure', () => {
    const nodes = parseMarkdown('```\n# not a heading\n- not a list\n> not a quote\n```');
    expect(nodes).toHaveLength(1);
    expect(nodes[0].type).toBe('code');
  });

  it('handles an empty and a whitespace-only document', () => {
    expect(parseMarkdown('')).toEqual([]);
    expect(parseMarkdown('   \n\n  ')).toEqual([]);
  });

  it('flattens to plain text for the copy affordance', () => {
    expect(markdownToText('# T\n\n- a')).toBe('T\n- a');
  });
});
