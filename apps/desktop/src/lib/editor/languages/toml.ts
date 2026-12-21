// TOML language for Monaco (the monaco bundle does not ship a toml grammar).
// Handles sections, arrays-of-tables, dotted keys, single/double/multiline
// strings, numbers, booleans, dates, comments, arrays and inline tables.
import * as monaco from 'monaco-editor';

export function registerTomlLanguage(): void {
  const exists = monaco.languages.getLanguages().some((l) => l.id === 'toml');
  // Monaco can advertise `toml` in its language registry without loading a
  // tokenizer contribution.  That leaves production builds with a recognised
  // language ID but plain-text rendering. Register only when absent, while
  // always installing Haru's bundled Monarch tokenizer below.
  if (!exists) {
    monaco.languages.register({ id: 'toml', extensions: ['.toml'], aliases: ['TOML', 'toml'] });
  }

  monaco.languages.setMonarchTokensProvider('toml', {
    defaultToken: '',
    tokenizer: {
      root: [
        { include: '@whitespace' },
        { include: '@number' },
        { include: '@string' },
        { include: '@section' },
        [/[+-]?inf\b/, 'number'],
        [/[+-]?nan\b/, 'number'],
        [/\b(?:true|false)\b/, 'keyword'],
        [
          /(?:\b[A-Za-z0-9_-]+|"[^"\n]*"|'[^'\n]*')(?:\s*\.\s*(?:[A-Za-z0-9_-]+|"[^"\n]*"|'[^'\n]*'))*(?=\s*=\s*)/,
          'attribute.name',
        ],
        [/[[\]{}()]/, 'delimiter.bracket'],
        [/[=,]/, 'delimiter'],
        [/[+-]/, 'operator'],
      ],
      whitespace: [
        [/\s+/, 'white'],
        [/#.*/, 'comment'],
      ],
      number: [
        [/[+-]?0[xX][0-9a-fA-F_]+/, 'number'],
        [/[+-]?0[oO][0-7_]+/, 'number'],
        [/[+-]?0[bB][01_]+/, 'number'],
        [/\d{4}-\d{2}-\d{2}[Tt ]\d{2}:\d{2}:\d{2}(?:\.\d+)?(?:[Zz]|[+-]\d{2}:\d{2})?/, 'number'],
        [/\d{4}-\d{2}-\d{2}/, 'number'],
        [/\d{2}:\d{2}:\d{2}(?:\.\d+)?/, 'number'],
        [/[+-]?(?:\d[\d_]*\.\d[\d_]*|\.\d[\d_]*)(?:[eE][+-]?\d[\d_]*)?/, 'number'],
        [/[+-]?\d[\d_]*(?:[eE][+-]?\d[\d_]*)?/, 'number'],
      ],
      string: [
        [/"""/, { token: 'string', next: '@mlDouble' }],
        [/'''/, { token: 'string', next: '@mlSingle' }],
        [/"(?:[^"\\\n]|\\.)*"/, 'string'],
        [/'[^'\n]*'/, 'string'],
      ],
      mlDouble: [
        [/"""/, 'string', '@pop'],
        [/[^"]/, 'string'],
        [/"{1,2}(?!""")/, 'string'],
      ],
      mlSingle: [
        [/'''/, 'string', '@pop'],
        [/[^']/, 'string'],
        [/'{1,2}(?!''')/, 'string'],
      ],
      section: [
        [/\[\[(?![0-9])[^[\]\n]*\]\]/, 'keyword'],
        [/\[(?![0-9])[^[\]\n]*\]/, 'keyword'],
      ],
    },
  });

  monaco.languages.setLanguageConfiguration('toml', {
    comments: { lineComment: '#' },
    brackets: [
      ['{', '}'],
      ['[', ']'],
      ['(', ')'],
    ],
    autoClosingPairs: [
      { open: '"', close: '"' },
      { open: "'", close: "'" },
      { open: '{', close: '}' },
      { open: '[', close: ']' },
      { open: '(', close: ')' },
    ],
    surroundingPairs: [
      { open: '"', close: '"' },
      { open: "'", close: "'" },
      { open: '{', close: '}' },
      { open: '[', close: ']' },
      { open: '(', close: ')' },
    ],
  });
}
