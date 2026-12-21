import { describe, it, expect, beforeEach } from 'vitest';
import {
  CUSTOM_THEME_TOKENS,
  CUSTOM_THEME_DEFAULTS,
  applyCustomTheme,
  clearCustomTheme,
  completeCustomTheme,
  readBuiltinThemeTokens,
  setCustomThemeAppearance,
  customThemeAppearance,
  resolveEffectiveTheme,
  type CustomThemeMode,
} from '../themes';
import {
  CUSTOM_THEME_SCHEMA_VERSION,
  blankCustomTheme,
  customThemeFileName,
  customThemeFromBuiltin,
  isThemeColorValue,
  parseCustomThemeDocument,
  parseCustomThemeFile,
  resolveCustomTheme,
  serializeCustomThemeFile,
  type CustomThemeDocument,
} from '../schema';

const MODES: CustomThemeMode[] = ['dark', 'light'];

beforeEach(() => {
  clearCustomTheme();
});

describe('full coverage', () => {
  it('gives every token a per-mode default', () => {
    for (const mode of MODES) {
      for (const meta of CUSTOM_THEME_TOKENS) {
        expect(CUSTOM_THEME_DEFAULTS[mode][meta.key], `${mode}.${meta.key}`).toMatch(/^#[0-9a-f]{6}$/i);
      }
    }
  });

  it('declares the whole surface ladder in every mode', () => {
    for (const mode of MODES) {
      for (const key of ['bgDeep', 'bgBase', 'bgSurface', 'bgPanel', 'bgCard', 'bgElevated']) {
        expect(CUSTOM_THEME_DEFAULTS[mode][key], `${mode}.${key}`).toBeTruthy();
      }
    }
  });

  it('fills gaps so a partial map can never reach the DOM as-is', () => {
    const complete = completeCustomTheme({ accent: '#ff0000' }, 'dark');
    expect(complete.accent).toBe('#ff0000');
    for (const meta of CUSTOM_THEME_TOKENS) {
      expect(complete[meta.key], meta.key).toBeTruthy();
    }
  });

  it('drops unknown keys and blank values rather than writing them', () => {
    const complete = completeCustomTheme({ accent: '  ', nope: '#fff' } as Record<string, string>, 'light');
    expect(complete.nope).toBeUndefined();
    expect(complete.accent).toBe(CUSTOM_THEME_DEFAULTS.light.accent);
  });

  it('tolerates a null or missing map', () => {
    expect(completeCustomTheme(null, 'dark')).toEqual(CUSTOM_THEME_DEFAULTS.dark);
    expect(completeCustomTheme(undefined, 'light')).toEqual(CUSTOM_THEME_DEFAULTS.light);
  });
});

describe('applyCustomTheme', () => {
  it('writes every token onto <html>', () => {
    const complete = completeCustomTheme({ accent: '#123456' }, 'dark');
    applyCustomTheme({ accent: '#123456' }, 'dark');
    const root = document.documentElement;
    for (const meta of CUSTOM_THEME_TOKENS) {
      expect(root.style.getPropertyValue(meta.cssVar), meta.cssVar).toBe(complete[meta.key]);
    }
  });

  it('applies both modes and sets the matching theme class', () => {
    applyCustomTheme({}, 'light');
    expect(document.documentElement.classList.contains('theme-custom-light')).toBe(true);
    applyCustomTheme({}, 'dark');
    expect(document.documentElement.classList.contains('theme-custom-dark')).toBe(true);
    expect(document.documentElement.classList.contains('theme-custom-light')).toBe(false);
  });

  it('removes every token it wrote on clear', () => {
    applyCustomTheme({ accent: '#abcdef' }, 'dark', 'contrast');
    clearCustomTheme();
    const root = document.documentElement;
    for (const meta of CUSTOM_THEME_TOKENS) {
      expect(root.style.getPropertyValue(meta.cssVar), meta.cssVar).toBe('');
    }
    expect(root.style.getPropertyValue('--dock-ring')).toBe('');
    expect(root.style.getPropertyValue('--overlay-hover')).toBe('');
    expect(root.classList.contains('theme-custom-dark')).toBe(false);
  });

  it('writes the high-contrast overlay only for a contrast theme', () => {
    applyCustomTheme({}, 'dark', 'contrast');
    expect(document.documentElement.style.getPropertyValue('--dock-ring')).not.toBe('');
    applyCustomTheme({}, 'dark', 'base');
    expect(document.documentElement.style.getPropertyValue('--dock-ring')).toBe('');
  });

  it('remembers the appearance so a two-argument re-apply keeps it', () => {
    setCustomThemeAppearance('light', 'contrast');
    expect(customThemeAppearance('light')).toBe('contrast');
    applyCustomTheme({}, 'light');
    expect(customThemeAppearance('light')).toBe('contrast');
    expect(document.documentElement.style.getPropertyValue('--overlay-active')).not.toBe('');
  });
});

describe('readBuiltinThemeTokens', () => {
  it('produces a complete map for every built-in theme', () => {
    for (const id of ['dark', 'light', 'nord', 'github-light']) {
      const tokens = readBuiltinThemeTokens(id, 'dark');
      for (const meta of CUSTOM_THEME_TOKENS) {
        expect(tokens[meta.key], `${id}.${meta.key}`).toBeTruthy();
      }
    }
  });
});

describe('colour validation', () => {
  it('accepts hex in every length and the functional forms', () => {
    for (const v of ['#fff', '#ffff', '#ffffff', '#ffffffff', 'rgb(1,2,3)', 'rgba(1 2 3 / 50%)', 'hsl(0 0% 0%)']) {
      expect(isThemeColorValue(v), v).toBe(true);
    }
  });

  it('rejects anything that is not plainly a colour', () => {
    for (const v of ['', '   ', 'red', '#ff', '#gggggg', 'url(javascript:alert(1))', 'var(--x)', 12, null, undefined]) {
      expect(isThemeColorValue(v), String(v)).toBe(false);
    }
  });
});

describe('parseCustomThemeDocument', () => {
  const valid = {
    version: 1,
    name: 'Nord Deep',
    mode: 'dark',
    appearance: 'contrast',
    base: 'nord',
    tokens: { bgDeep: '#0f1116', accent: '#88c0d0' },
  };

  it('accepts a well-formed document and stamps the schema version', () => {
    const result = parseCustomThemeDocument(valid);
    expect(result.ok).toBe(true);
    if (!result.ok) return;
    expect(result.document.name).toBe('Nord Deep');
    expect(result.document.appearance).toBe('contrast');
    expect(result.document.base).toBe('nord');
    expect(result.document.version).toBe(CUSTOM_THEME_SCHEMA_VERSION);
    expect(result.document.tokens).toEqual({ bgDeep: '#0f1116', accent: '#88c0d0' });
  });

  it('defaults appearance and base when they are omitted', () => {
    const result = parseCustomThemeDocument({ name: 'x', mode: 'light', tokens: {} });
    expect(result.ok).toBe(true);
    if (!result.ok) return;
    expect(result.document.appearance).toBe('base');
    expect(result.document.base).toBeNull();
  });

  it('reports every problem with a field path instead of throwing', () => {
    const result = parseCustomThemeDocument({
      version: 99,
      mode: 'purple',
      appearance: 'neon',
      base: 'not-a-theme',
      tokens: { accent: 'chartreuse', bgDeep: 5, wat: '#fff' },
    });
    expect(result.ok).toBe(false);
    if (result.ok) return;
    const paths = result.errors.map((e) => e.path);
    expect(paths).toContain('name');
    expect(paths).toContain('version');
    expect(paths).toContain('mode');
    expect(paths).toContain('appearance');
    expect(paths).toContain('base');
    expect(paths).toContain('tokens.accent');
    expect(paths).toContain('tokens.bgDeep');
    expect(paths).toContain('tokens.wat');
    expect(result.errors.every((e) => e.message.length > 0)).toBe(true);
  });

  it('refuses a base whose mode contradicts the document', () => {
    const result = parseCustomThemeDocument({ name: 'x', mode: 'dark', base: 'github-light', tokens: {} });
    expect(result.ok).toBe(false);
    if (result.ok) return;
    expect(result.errors.some((e) => e.path === 'base' && /light theme/.test(e.message))).toBe(true);
  });

  it('refuses a non-object root and a missing tokens map', () => {
    expect(parseCustomThemeDocument(null).ok).toBe(false);
    expect(parseCustomThemeDocument([]).ok).toBe(false);
    const noTokens = parseCustomThemeDocument({ name: 'x', mode: 'dark' });
    expect(noTokens.ok).toBe(false);
    if (noTokens.ok) return;
    expect(noTokens.errors.some((e) => e.path === 'tokens')).toBe(true);
  });

  it('gives every parsed document a fresh library id', () => {
    const a = parseCustomThemeDocument(valid);
    const b = parseCustomThemeDocument(valid);
    expect(a.ok && b.ok).toBe(true);
    if (!a.ok || !b.ok) return;
    expect(a.document.id).not.toBe(b.document.id);
  });
});

describe('parseCustomThemeFile', () => {
  it('reports a JSON syntax error as a validation error', () => {
    const result = parseCustomThemeFile('{ not json');
    expect(result.ok).toBe(false);
    if (result.ok) return;
    expect(result.errors[0].message).toMatch(/Not valid JSON/);
  });

  it('reports an empty file', () => {
    const result = parseCustomThemeFile('   ');
    expect(result.ok).toBe(false);
    if (result.ok) return;
    expect(result.errors[0].message).toMatch(/empty/);
  });

  it('round-trips through serialize', () => {
    const document = customThemeFromBuiltin('tokyo-night');
    const round = parseCustomThemeFile(serializeCustomThemeFile(document));
    expect(round.ok).toBe(true);
    if (!round.ok) return;
    expect(resolveCustomTheme(round.document)).toEqual(resolveCustomTheme(document));
  });
});

describe('resolveCustomTheme', () => {
  it('is always complete, even for a two-colour document', () => {
    const document: CustomThemeDocument = {
      id: 'a',
      version: 1,
      name: 'tiny',
      mode: 'dark',
      appearance: 'base',
      base: 'nord',
      tokens: { accent: '#ff0000' },
    };
    const resolved = resolveCustomTheme(document);
    for (const meta of CUSTOM_THEME_TOKENS) {
      expect(resolved[meta.key], meta.key).toBeTruthy();
    }
    expect(resolved.accent).toBe('#ff0000');
  });

  it('fills a blank document entirely from the per-mode defaults', () => {
    const resolved = resolveCustomTheme(blankCustomTheme('light'));
    expect(resolved).toEqual(CUSTOM_THEME_DEFAULTS.light);
  });

  it('lets the document override the base it was forked from', () => {
    const document = customThemeFromBuiltin('nord');
    const forked = readBuiltinThemeTokens('nord', 'dark');
    expect(document.tokens.bgDeep).toBe(forked.bgDeep);
    document.tokens.bgDeep = '#010203';
    expect(resolveCustomTheme(document).bgDeep).toBe('#010203');
  });

  it('inherits the base for every token the document does not author', () => {
    const document = customThemeFromBuiltin('nord');
    document.tokens = { accent: '#ffffff' };
    const resolved = resolveCustomTheme(document);
    const forked = readBuiltinThemeTokens('nord', 'dark');
    expect(resolved.accent).toBe('#ffffff');
    expect(resolved.bgDeep).toBe(forked.bgDeep);
  });
});

describe('serializeCustomThemeFile', () => {
  it('writes the full resolved token set so the file is self-contained', () => {
    const document = customThemeFromBuiltin('nord');
    document.tokens = { accent: '#abcdef' };
    const parsed = JSON.parse(serializeCustomThemeFile(document));
    expect(Object.keys(parsed.tokens).sort()).toEqual(CUSTOM_THEME_TOKENS.map((t) => t.key).sort());
    expect(parsed.tokens.accent).toBe('#abcdef');
    expect(parsed.tokens.bgDeep).toBe(resolveCustomTheme(document).bgDeep);
    expect(parsed.base).toBe('nord');
  });

  it('builds a filesystem-safe file name', () => {
    expect(customThemeFileName('Nord / Deep?')).toBe('nord-deep.haru-theme.json');
    expect(customThemeFileName('***')).toBe('theme.haru-theme.json');
  });
});

describe('resolveEffectiveTheme', () => {
  it('falls back to the built-in when the custom slot has no tokens', () => {
    const resolved = resolveEffectiveTheme({ themeMode: 'dark', darkThemeId: 'custom-dark' }, true);
    expect(resolved.custom).toBeNull();
    expect(resolved.id).toBe('crew');
  });

  it('keeps a partially stored custom theme, completing it on apply', () => {
    const resolved = resolveEffectiveTheme(
      { themeMode: 'dark', darkThemeId: 'custom-dark', customDarkTheme: { accent: '#ff0000' } },
      true,
    );
    expect(resolved.id).toBe('custom-dark');
    const complete = completeCustomTheme(resolved.custom, resolved.mode);
    expect(complete.accent).toBe('#ff0000');
    expect(complete.bgDeep).toBe(CUSTOM_THEME_DEFAULTS.dark.bgDeep);
  });

  it('follows the system mode', () => {
    expect(resolveEffectiveTheme({ themeMode: 'system', lightThemeId: 'light' }, true).mode).toBe('dark');
    expect(resolveEffectiveTheme({ themeMode: 'system', lightThemeId: 'light' }, false).mode).toBe('light');
  });
});
