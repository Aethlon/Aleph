/**
 * The semantic syntax palette is the single source of code colour. These tests
 * pin the three properties that make it worth having:
 *
 *   - every role clears its WCAG floor on every one of the 20 built-in themes
 *     (plus both custom slots), against both the editor and the chat background;
 *   - the tokens stay distinguishable from each other instead of collapsing
 *     onto one accent hue;
 *   - the lezer classes in syntax.css are exactly the palette's own mapping -
 *     chat code blocks cannot drift from the editor.
 *
 * The palette math is pure, so the theme values are read straight from the
 * token stylesheets rather than from a running document.
 */
import { describe, expect, it, vi } from 'vitest';
import {
  CONTRAST_CODE,
  SYNTAX_ROLES,
  buildSyntaxPalette,
  contrastRatio,
  ensureChatSyntaxPalette,
  hexToHsl,
  resetChatSyntaxPaletteForTests,
  resetSyntaxPaletteCache,
  type SyntaxPaletteInput,
} from '../syntaxPalette';
import { CUSTOM_THEME_DEFAULTS, CUSTOM_THEME_TOKENS, THEMES } from '../../theme/themes';
import {
  HIGHLIGHT_LINE_LIMIT,
  exceedsHighlightLimit,
  getLanguage,
  highlightText,
} from '../../../components/chat-code-lezer';
import syntaxCss from '../../../styles/syntax.css?raw';

// -- Theme resolution from the token stylesheets ------------------------------

const rawCss = import.meta.glob('../../../packages/ui/tokens/*.css', {
  query: '?raw',
  import: 'default',
  eager: true,
}) as Record<string, string>;

const byName = (name: string): string =>
  Object.entries(rawCss).find(([path]) => path.endsWith(`/${name}`))?.[1] ?? '';

interface ThemeBlock {
  selector: string;
  decls: Map<string, string>;
}

function parseBlocks(css: string): ThemeBlock[] {
  const blocks: ThemeBlock[] = [];
  const re = /([^{}]+)\{([^{}]*)\}/g;
  let match: RegExpExecArray | null;
  while ((match = re.exec(css))) {
    const selector = match[1].trim();
    if (selector.startsWith('@')) continue;
    const decls = new Map<string, string>();
    for (const part of match[2].split(';')) {
      const colon = part.indexOf(':');
      if (colon < 0) continue;
      const name = part.slice(0, colon).trim();
      const value = part.slice(colon + 1).trim();
      if (name.startsWith('--') && value) decls.set(name, value);
    }
    blocks.push({ selector, decls });
  }
  return blocks;
}

const foundationBlocks = parseBlocks(byName('foundation.css'));
const themeBlocks = parseBlocks(byName('themes.css'));
const customBlocks = parseBlocks(byName('custom-themes.css'));

const rootVars = new Map<string, string>();
for (const block of foundationBlocks) {
  if (!block.selector.includes(':root')) continue;
  for (const [name, value] of block.decls) rootVars.set(name, value);
}

function varsForTheme(id: string): Map<string, string> {
  const vars = new Map(rootVars);
  for (const block of themeBlocks) {
    if (!block.selector.includes(`.theme-${id}`)) continue;
    for (const [name, value] of block.decls) vars.set(name, value);
  }
  return vars;
}

function varsForCustom(mode: 'dark' | 'light'): Map<string, string> {
  const vars = new Map(rootVars);
  for (const block of customBlocks) {
    if (!block.selector.includes(`.theme-custom-${mode}`)) continue;
    for (const [name, value] of block.decls) vars.set(name, value);
  }
  // applyCustomTheme() writes these inline on <html>; inline wins over the sheet.
  for (const meta of CUSTOM_THEME_TOKENS) {
    const value = CUSTOM_THEME_DEFAULTS[mode][meta.key];
    if (value) vars.set(meta.cssVar, value);
  }
  return vars;
}

/** Resolve a token to `#rrggbb`, following var() chains and simple color-mix. */
function resolveToken(name: string, vars: Map<string, string>, depth = 0): string | null {
  if (depth > 12) return null;
  const value = vars.get(name);
  if (!value) return null;
  return resolveValue(value, vars, depth + 1);
}

function resolveValue(value: string, vars: Map<string, string>, depth: number): string | null {
  const v = value.trim();
  const varMatch = /^var\(\s*(--[\w-]+)\s*(?:,\s*(.+))?\)$/.exec(v);
  if (varMatch) {
    return resolveToken(varMatch[1], vars, depth) ?? (varMatch[2] ? resolveValue(varMatch[2], vars, depth) : null);
  }
  const mix = /^color-mix\(in srgb,\s*(.+?)\s+([\d.]+)%,\s*(.+?)\s+([\d.]+)%\)$/.exec(v);
  if (mix) {
    const a = resolveValue(mix[1], vars, depth);
    const b = resolveValue(mix[3], vars, depth);
    const p1 = Number(mix[2]);
    const p2 = Number(mix[4]);
    if (!a || !b) return null;
    const pa = parseHex(a);
    const pb = parseHex(b);
    if (!pa || !pb) return null;
    const wa = p1 / (p1 + p2);
    const wb = 1 - wa;
    const to2 = (n: number) => Math.round(n).toString(16).padStart(2, '0');
    return `#${to2(pa.r * wa + pb.r * wb)}${to2(pa.g * wa + pb.g * wb)}${to2(pa.b * wa + pb.b * wb)}`;
  }
  const hex = /^#[0-9a-f]{6}$/i.exec(v);
  if (hex) return v.toLowerCase();
  const short = /^#([0-9a-f]{3})$/i.exec(v);
  if (short) return `#${short[1].split('').map((c) => c + c).join('')}`.toLowerCase();
  return null;
}

function parseHex(hex: string): { r: number; g: number; b: number } | null {
  const m = /^#([0-9a-f]{6})$/i.exec(hex);
  if (!m) return null;
  const n = parseInt(m[1], 16);
  return { r: (n >> 16) & 0xff, g: (n >> 8) & 0xff, b: n & 0xff };
}

function inputFor(themeKey: string, vars: Map<string, string>): SyntaxPaletteInput {
  const background = resolveToken('--bg-base', vars) ?? '#101010';
  const surface = resolveToken('--bg-surface', vars) ?? background;
  const isDark = contrastRatio(background, '#ffffff') > contrastRatio(background, '#000000');
  return {
    themeKey,
    background,
    surface,
    isDark,
    getToken: (name) => resolveToken(name, vars) ?? undefined,
  };
}

const BUILTIN_INPUTS = THEMES.map((theme) => inputFor(theme.id, varsForTheme(theme.id)));

// -- Tests -------------------------------------------------------------------

describe('semantic syntax palette', () => {
  it('defines every Monaco scope and lezer class exactly once', () => {
    const monacoScopes = SYNTAX_ROLES.flatMap((role) => role.monaco);
    expect(new Set(monacoScopes).size, 'a Monaco scope is claimed by two roles').toBe(monacoScopes.length);
    const lezerClasses = SYNTAX_ROLES.flatMap((role) => role.lezer);
    expect(new Set(lezerClasses).size, 'a lezer class is claimed by two roles').toBe(lezerClasses.length);
  });

  it.each(BUILTIN_INPUTS.map((input) => [input.themeKey, input] as const))(
    'keeps every role readable on %s',
    (_id, input) => {
      resetSyntaxPaletteCache();
      const palette = buildSyntaxPalette(input);
      for (const role of SYNTAX_ROLES) {
        const color = palette.entries[role.id].color;
        expect(color, `${role.id} is not a hex colour`).toMatch(/^#[0-9a-f]{6}$/i);
        for (const bg of [palette.background, palette.surface]) {
          const ratio = contrastRatio(color, bg);
          expect(
            ratio,
            `${role.id} ${color} on ${bg} is ${ratio.toFixed(2)}:1 (needs ${role.minContrast})`,
          ).toBeGreaterThanOrEqual(role.minContrast - 0.05);
        }
      }
    },
  );

  it.each(['dark', 'light'] as const)('keeps every role readable on the custom %s slot', (mode) => {
    const input = inputFor(`custom-${mode}`, varsForCustom(mode));
    resetSyntaxPaletteCache();
    const palette = buildSyntaxPalette(input);
    expect(palette.isDark).toBe(mode === 'dark');
    for (const role of SYNTAX_ROLES) {
      for (const bg of [palette.background, palette.surface]) {
        expect(
          contrastRatio(palette.entries[role.id].color, bg),
          `${role.id} on ${bg}`,
        ).toBeGreaterThanOrEqual(role.minContrast - 0.05);
      }
    }
  });

  it('snapshots the semantic mapping', () => {
    expect(
      SYNTAX_ROLES.map((role) => ({ id: role.id, monaco: role.monaco, lezer: role.lezer })),
    ).toMatchSnapshot();
  });

  it('gives light and dark themes different, internally distinct palettes', () => {
    resetSyntaxPaletteCache();
    const dark = buildSyntaxPalette(inputFor('dark', varsForTheme('dark')));
    const light = buildSyntaxPalette(inputFor('light', varsForTheme('light')));
    expect(dark.isDark).toBe(true);
    expect(light.isDark).toBe(false);

    for (const role of SYNTAX_ROLES) {
      expect(dark.entries[role.id].color, `${role.id} is identical in light and dark`).not.toBe(
        light.entries[role.id].color,
      );
      // Light themes get darker, saturated variants. Neutrals are exempt: a
      // comment may sit at 0.55 lightness on paper and 0.49 on graphite while
      // both clear their own contrast floor.
      const darkHsl = hexToHsl(dark.entries[role.id].color);
      const lightHsl = hexToHsl(light.entries[role.id].color);
      if (darkHsl.s >= 0.2 && lightHsl.s >= 0.2) {
        expect(lightHsl.l, `${role.id} is not darker on the light theme`).toBeLessThan(darkHsl.l);
      }
    }

    const distinct = new Set(Object.values(dark.entries).map((entry) => entry.color));
    expect(distinct.size, 'roles collapsed onto one another').toBeGreaterThanOrEqual(12);
  });

  it('memoises by theme key: the same theme costs one build', () => {
    resetSyntaxPaletteCache();
    const input = BUILTIN_INPUTS[0];
    const first = buildSyntaxPalette(input);
    const second = buildSyntaxPalette({ ...input });
    expect(second).toBe(first);
    const other = buildSyntaxPalette({ ...input, themeKey: `${input.themeKey}-other` });
    expect(other).not.toBe(first);
  });

  it('drives the chat CSS: every lezer class maps to its role variable', () => {
    const rules = [...syntaxCss.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map((m) => ({
      selectors: m[1],
      body: m[2],
    }));
    for (const role of SYNTAX_ROLES) {
      for (const cls of role.lezer) {
        const owners = rules.filter((rule) => new RegExp(`\\.${cls}(?![\\w-])`).test(rule.selectors));
        expect(owners.length, `${cls} has no rule in syntax.css`).toBeGreaterThan(0);
        expect(
          owners.some((rule) => rule.body.includes(`var(--syn-${role.id})`)),
          `${cls} does not paint var(--syn-${role.id})`,
        ).toBe(true);
      }
    }
    // No second palette: the old per-class saturation hack must not come back.
    expect(syntaxCss).not.toContain('filter: saturate');
  });

  it('caps highlighting for huge blocks instead of parsing them', async () => {
    const parse = vi.fn();
    const fake = { parser: { parse } } as unknown as Awaited<ReturnType<typeof getLanguage>>;
    const huge = 'const a = 1;\n'.repeat(30_000);
    const nodes = highlightText(huge, fake!);
    expect(parse).not.toHaveBeenCalled();
    expect(nodes.filter((node) => node.kind === 'break').length).toBe(30_000);

    const manyLines = 'x\n'.repeat(HIGHLIGHT_LINE_LIMIT + 1);
    expect(exceedsHighlightLimit(manyLines)).toBe(true);
    expect(exceedsHighlightLimit('const a = 1;')).toBe(false);

    const lang = await getLanguage('ts');
    expect(lang).not.toBeNull();
    expect(highlightText('const a = 1;', lang!).some((node) => node.kind === 'text')).toBe(true);
  });

  it('keeps a stated contrast floor for ordinary code', () => {
    expect(CONTRAST_CODE).toBe(4.5);
  });
});

describe('theme observer lifecycle', () => {
  it('disconnects its observer on reset instead of leaking one per reset', () => {
    const disconnect = vi.spyOn(MutationObserver.prototype, 'disconnect');
    try {
      ensureChatSyntaxPalette(document);
      resetChatSyntaxPaletteForTests();
      expect(disconnect).toHaveBeenCalled();
    } finally {
      disconnect.mockRestore();
    }
  });
});
