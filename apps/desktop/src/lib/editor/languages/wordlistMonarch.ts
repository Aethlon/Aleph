// Generic Monarch tokenizer generator for languages the monaco bundle does
// not ship. Each spec is a small wordlist config; see extraLanguages.ts for
// the top-100 coverage list that uses this.
import * as monaco from 'monaco-editor';

export interface WordlistLanguageSpec {
  id: string;
  extensions?: string[];
  aliases?: string[];
  keywords?: string[];
  types?: string[];
  builtins?: string[];
  constants?: string[];
  commentLine?: string | null;
  commentBlock?: { start: string; end: string } | null;
  nestedComments?: boolean;
  strings?: ('double' | 'single' | 'triple-double' | 'triple-single')[];
  doubleEscape?: boolean;
  caseInsensitive?: boolean;
  operators?: string;
}

const DEFAULT_OPERATOR_CHARS = '+-*/%=&|^~!<>?:@';
const DELIMITERS = ';,.';

function esc(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

/** Escape a string for use inside a [] character class (safe for `-` ranges). */
function charClassEscape(s: string): string {
  let out = '';
  for (const ch of s) {
    out += /[A-Za-z0-9]/.test(ch) ? ch : '\\' + ch;
  }
  return out;
}

export function defineWordlistLanguage(spec: WordlistLanguageSpec): void {
  const exists = monaco.languages.getLanguages().some((l) => l.id === spec.id);
  if (exists) return;

  monaco.languages.register({
    id: spec.id,
    extensions: spec.extensions ?? [],
    aliases: spec.aliases,
  });

  const hasDouble = (spec.strings ?? ['double']).includes('double');
  const hasSingle = (spec.strings ?? []).includes('single');
  const hasTripleDouble = (spec.strings ?? []).includes('triple-double');
  const hasTripleSingle = (spec.strings ?? []).includes('triple-single');

  const stateNames: Record<string, string> = {};
  if (hasTripleDouble) stateNames.tripleDouble = '@tripleDouble';
  if (hasTripleSingle) stateNames.tripleSingle = '@tripleSingle';

  const states: monaco.languages.IMonarchLanguage['tokenizer'] = {
    root: [{ include: '@whitespace' }, { include: '@comments' }, { include: '@strings' }],
    whitespace: [[/[\s]+/, 'white']],
    comments: [],
    strings: [],
  };

  const comments = states.comments!;
  if (spec.commentLine) {
    comments.push([new RegExp(esc(spec.commentLine) + '.*'), 'comment']);
  }
  if (spec.commentBlock) {
    const { start, end } = spec.commentBlock;
    states.block = [
      [esc(end), 'comment', '@pop'],
      [/[^]/, 'comment'],
    ];
    if (spec.nestedComments) {
      states.blockNested = [
        [esc(end), 'comment', '@pop'],
        [esc(start), 'comment', '@push'],
        [/[^]/, 'comment'],
      ];
      comments.push([esc(start), 'comment', '@blockNested']);
    } else {
      comments.push([esc(start), 'comment', '@block']);
    }
  }

  const strings = states.strings!;
  if (hasTripleDouble) {
    strings.push([/"""/, { token: 'string', next: '@tripleDouble' }]);
    states.tripleDouble = [
      [/"""/, 'string', '@pop'],
      [/[^]/, 'string'],
    ];
  }
  if (hasTripleSingle) {
    strings.push([/'''/, { token: 'string', next: '@tripleSingle' }]);
    states.tripleSingle = [
      [/'''/, 'string', '@pop'],
      [/[^]/, 'string'],
    ];
  }
  if (hasDouble) {
    if (spec.doubleEscape) {
      strings.push([/"([^"]|"")*"/, 'string']);
    } else {
      strings.push([/"(?:[^"\\]|\\.)*"/, 'string']);
    }
  }
  if (hasSingle) {
    strings.push([/'[^'\n]*'/, 'string']);
  }

  const root = states.root!;
  root.push(
    [/(0[xX][0-9a-fA-F_]+|0[bB][01_]+|0[oO][0-7_]+)/, 'number'],
    [/[0-9][0-9_]*(?:\.[0-9_]*)?(?:[eEdDqQ][+-]?[0-9_]+)?/, 'number'],
    [/\.[0-9_]+(?:[eEdDqQ][+-]?[0-9_]+)?/, 'number'],
    [
      /[A-Za-z_][A-Za-z0-9_]*/,
      {
        cases: {
          '@types': 'type',
          '@constants': 'constant',
          '@builtins': 'builtin',
          '@keywords': 'keyword',
          '@default': 'variable',
        },
      },
    ],
    [/[[\]{}()]/, 'delimiter.bracket'],
    [new RegExp('[' + charClassEscape(DELIMITERS) + ']'), 'delimiter'],
    [new RegExp('[' + charClassEscape(DEFAULT_OPERATOR_CHARS + (spec.operators ?? '')) + ']+'), 'operator'],
  );

  monaco.languages.setMonarchTokensProvider(spec.id, {
    defaultToken: '',
    ignoreCase: spec.caseInsensitive ?? false,
    keywords: spec.keywords ?? [],
    types: spec.types ?? [],
    builtins: spec.builtins ?? [],
    constants: spec.constants ?? [],
    tokenizer: states,
  });

  const pairs: { open: string; close: string }[] = [
    { open: '{', close: '}' },
    { open: '[', close: ']' },
    { open: '(', close: ')' },
  ];
  if (hasDouble || hasTripleDouble) pairs.push({ open: '"', close: '"' });
  if (hasSingle || hasTripleSingle) pairs.push({ open: "'", close: "'" });

  monaco.languages.setLanguageConfiguration(spec.id, {
    comments: {
      lineComment: spec.commentLine ?? undefined,
      blockComment: spec.commentBlock ? [spec.commentBlock.start, spec.commentBlock.end] : undefined,
    },
    brackets: [
      ['{', '}'],
      ['[', ']'],
      ['(', ')'],
    ],
    autoClosingPairs: pairs,
    surroundingPairs: pairs,
  });
}
