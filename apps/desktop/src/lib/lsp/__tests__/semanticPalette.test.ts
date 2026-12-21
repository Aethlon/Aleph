/**
 * The semantic palette is the difference between "the language server is
 * running" and "the code is readable": a call, a receiver, a parameter, a
 * struct field and a type must not all be the same colour. These guard the
 * failure that made it invisible - every role resolving onto the same
 * `--syntax-*` hue the tokenizer had already chosen, and a rule builder that
 * skipped every type a Monarch rule happened to share a name with.
 */
import { describe, it, expect, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }));
vi.mock('@tauri-apps/api/event', () => ({ listen: () => Promise.resolve(() => {}) }));
vi.mock('monaco-editor', () => ({ editor: { getModels: () => [] } }));

import {
  LSP_SEMANTIC_TOKEN_TYPES,
  LSP_SEMANTIC_TOKEN_MODIFIERS,
  SEMANTIC_TOKEN_THEME_VARS,
  type LspSemanticTokenType,
} from '../lspClient';

const raw = import.meta.glob('../../../**/*.{css,ts}', {
  query: '?raw',
  import: 'default',
  eager: true,
}) as Record<string, string>;
const tokensCss = Object.entries(raw)
  .filter(([key]) => key.includes('/packages/ui/tokens/') && key.endsWith('.css'))
  .map(([, css]) => css)
  .join('\n');
const setupTs = raw['../../editor/monacoSetup.ts'] ?? '';
const ruleBuilder = setupTs.slice(setupTs.indexOf('function semanticTokenRules'));

/** The roles a Go/Python/TS reader must be able to tell apart at a glance. */
const ROLES: LspSemanticTokenType[] = [
  'function',
  'method',
  'type',
  'parameter',
  'property',
  'variable',
  'enumMember',
  'namespace',
  'decorator',
  'macro',
];

const SYNTACTIC_ONLY = new Set(['string', 'number', 'comment', 'keyword', 'regexp']);

describe('semantic palette', () => {
  it('reads the sources it audits', () => {
    expect(tokensCss).toContain('--syntax-keyword');
    expect(setupTs).toContain('semanticTokenRules');
  });

  it('gives every spec token type a theme token', () => {
    for (const type of LSP_SEMANTIC_TOKEN_TYPES) {
      expect(SEMANTIC_TOKEN_THEME_VARS[type], `no theme token for "${type}"`).toBeDefined();
      expect(SEMANTIC_TOKEN_THEME_VARS[type].length).toBeGreaterThan(0);
    }
  });

  it('emits a rule for every type, including names a Monarch rule also claims', () => {
    // Regression: the builder used to skip any type a Monarch rule shared a name
    // with, which is most of them, so the server's answer never reached the
    // theme. Assert neither the skip nor a narrowed push has come back.
    expect(ruleBuilder).not.toMatch(/TOKEN_RULE_VARS\.some\(/);
    expect(ruleBuilder).toMatch(/rules\.push\(\{\s*token:\s*type,\s*foreground\s*\}\)/);
  });

  it('resolves each role to a distinct colour, not one shared hue', () => {
    const primaries = ROLES.map((t) => SEMANTIC_TOKEN_THEME_VARS[t][0]);
    expect(new Set(primaries).size).toBeGreaterThanOrEqual(7);
  });

  it('does not lead a role with a Monarch hue', () => {
    // Only the genuinely syntactic roles may lead with a --syntax-* token; the
    // rest must reach a --sem-* slot or they collapse onto the regex colour.
    for (const type of ROLES) {
      if (SYNTACTIC_ONLY.has(type)) continue;
      expect(SEMANTIC_TOKEN_THEME_VARS[type][0], `"${type}" leads with a --syntax-* hue`).toMatch(
        /^--sem-/,
      );
    }
  });

  it('declares every --sem-* token it references', () => {
    const referenced = new Set<string>();
    for (const type of LSP_SEMANTIC_TOKEN_TYPES) {
      for (const v of SEMANTIC_TOKEN_THEME_VARS[type]) {
        if (v.startsWith('--sem-')) referenced.add(v);
      }
    }
    for (const v of referenced) {
      expect(tokensCss, `${v} is used but never declared`).toMatch(new RegExp(`${v}\\s*:`));
    }
  });

  it('derives the slots from theme hues so one definition covers every theme', () => {
    // A literal hex here would freeze the palette to one theme and leak into
    // the other fifteen.
    const decls = tokensCss.match(/--sem-[a-z-]+\s*:[^;]+;/g) ?? [];
    expect(decls.length).toBeGreaterThan(0);
    for (const d of decls) {
      expect(d, `${d.trim()} is a literal colour`).not.toMatch(/#[0-9a-f]{3,8}\s*;/i);
      expect(d, `${d.trim()} is not theme-derived`).toMatch(/var\(--/);
    }
  });

  it('styles the modifiers that change how a symbol should read', () => {
    for (const mod of [
      'declaration',
      'deprecated',
      'documentation',
      'defaultLibrary',
      'readonly',
    ] as const) {
      expect(LSP_SEMANTIC_TOKEN_MODIFIERS).toContain(mod);
      expect(ruleBuilder, `no rule for the "${mod}" modifier`).toContain(`.${mod}\``);
    }
  });
});
