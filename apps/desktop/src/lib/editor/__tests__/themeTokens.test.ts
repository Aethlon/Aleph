import { describe, it, expect, vi, beforeEach } from 'vitest';

// -- Worker mocks (Vite ?worker&url imports can't run in jsdom) --------------
vi.mock('../workers/editor.worker?worker&url', () => ({ default: 'mock-editor-worker' }));
vi.mock('../workers/ts.worker?worker&url', () => ({ default: 'mock-ts-worker' }));
vi.mock('../workers/json.worker?worker&url', () => ({ default: 'mock-json-worker' }));
vi.mock('../workers/css.worker?worker&url', () => ({ default: 'mock-css-worker' }));
vi.mock('../workers/html.worker?worker&url', () => ({ default: 'mock-html-worker' }));

vi.mock('../languages/toml', () => ({ registerTomlLanguage: vi.fn() }));
vi.mock('../languages/extraLanguages', () => ({ registerExtraLanguages: vi.fn() }));
vi.mock('../../api/diagnostics', () => ({
  pushDiagnostics: vi.fn().mockResolvedValue(undefined),
}));

const defineThemeSpy = vi.fn();
const setThemeSpy = vi.fn();

vi.mock('monaco-editor', () => ({
  editor: {
    defineTheme: defineThemeSpy,
    setTheme: setThemeSpy,
    getModel: vi.fn(() => null),
    getModels: vi.fn(() => []),
    setModelMarkers: vi.fn(),
    OverviewRulerLane: { Right: 1 },
  },
  Uri: { parse: (s: string) => ({ toString: () => s, path: s.replace(/^file:\/\/\//, '/') }) },
  KeyMod: { CtrlCmd: 0 },
  KeyCode: { KeyS: 0 },
  MarkerSeverity: { Error: 8, Warning: 4, Info: 2, Hint: 1 },
  languages: {
    getLanguages: vi.fn(() => []),
    CompletionItemKind: { Text: 0, Method: 1, Function: 2, Constructor: 3, Field: 4, Variable: 5 },
    SymbolKind: { Module: 1, Namespace: 2, Class: 4, Method: 5, Variable: 13 },
  },
}));

vi.mock('@monaco-editor/react', () => ({ loader: { config: vi.fn() }, default: vi.fn() }));

// A representative dark palette. Deliberately NOT grey: the bug being guarded
// against is every token collapsing onto one neutral value.
const TOKENS: Record<string, string> = {
  '--bg-deep': '#0d0d0b',
  '--bg-base': '#141416',
  '--bg-surface': '#1b1b1e',
  '--bg-panel': '#232327',
  '--text-main': '#f0ede8',
  '--text-muted': '#b5b0a8',
  '--text-dim': '#8a8880',
  '--border': '#2a2a2e',
  '--border-strong': '#3a3a40',
  '--border-subtle': '#232327',
  '--accent': '#6baf8b',
  '--info': '#7aa2f7',
  '--success': '#9ece6a',
  '--warning': '#e0af68',
  '--error': '#f7768e',
  '--syntax-comment': '#6a6a72',
  '--syntax-keyword': '#bb9af7',
  '--syntax-string': '#9ece6a',
  '--syntax-number': '#ff9e64',
  '--syntax-type': '#7dcfff',
  '--syntax-function': '#7aa2f7',
};

const toRgb = (hex: string): string => {
  const h = hex.replace('#', '');
  const full = h.length === 3 ? h.split('').map((c) => c + c).join('') : h;
  const n = parseInt(full.slice(0, 6), 16);
  return `rgb(${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255})`;
};

const realGetComputedStyle = window.getComputedStyle.bind(window);

beforeEach(() => {
  defineThemeSpy.mockClear();
  setThemeSpy.mockClear();
  // jsdom has no CSS custom-property support, so both the custom-property read
  // (cssVar) and the color normalisation (resolveColor's getComputedStyle probe)
  // have to be served by hand for the theme pipeline to be exercised at all.
  vi.stubGlobal('getComputedStyle', (el: Element) => {
    const style = realGetComputedStyle(el);
    return new Proxy(style, {
      get(target, prop) {
        if (prop === 'getPropertyValue') {
          return (name: string) => TOKENS[name] ?? realGetComputedStyle(el).getPropertyValue(name);
        }
        const v = Reflect.get(target, prop);
        return typeof v === 'function' ? v.bind(target) : v;
      },
      set(target, prop, value) {
        // resolveColor probes with `el.style.color = cssValue`; the real
        // cssstyle engine normalises it, which is what the guard below relies on.
        if (prop === 'color' && typeof value === 'string') {
          Reflect.set(target, prop, TOKENS[value] ? toRgb(TOKENS[value]) : value);
          return true;
        }
        return Reflect.set(target, prop, value);
      },
    });
  });
});

function lastThemeRules(): { foreground?: string }[] {
  const calls = defineThemeSpy.mock.calls;
  const data = calls[calls.length - 1]?.[1] as { rules?: { foreground?: string }[] };
  return data?.rules ?? [];
}

describe('haru editor theme reads the ambient theme tokens', () => {
  // The first dynamic `import('../monacoSetup')` in a jsdom file has to resolve
  // the whole CSS-var palette and costs 10-17 s; under full-suite parallelism
  // that crosses the 20 s default and reports a phantom timeout.
  it('applyHaruTheme() produces many distinct token foregrounds', { timeout: 90_000 }, async () => {
    const { applyHaruTheme } = await import('../monacoSetup');
    applyHaruTheme();

    const rules = lastThemeRules();
    expect(rules.length).toBeGreaterThan(20);

    const distinct = new Set(rules.map((r) => r.foreground).filter(Boolean));
    // A monochrome theme has exactly 1. Anything above 3 proves the CSS-var
    // palette reached the token rules.
    expect(distinct.size).toBeGreaterThan(3);
  });

  it('the base theme resolves from the theme tokens, not a fixed palette', async () => {
    // defineStaticBaseTheme() early-returns once a refined theme exists, so
    // re-import the module to observe the bootstrap call it makes at init.
    // The base theme used to ignore the theme entirely and hardcode every
    // colour, so switching HARU themes never reached an editor that mounted
    // before the refined pass ran.
    vi.resetModules();
    defineThemeSpy.mockClear();

    await import('../monacoSetup');

    const first = defineThemeSpy.mock.calls[0]?.[1] as
      | { base?: string; rules?: { foreground?: string }[]; colors?: Record<string, string> }
      | undefined;
    expect(first, 'module init must define a base theme').toBeTruthy();

    expect(first?.rules?.length ?? 0).toBeGreaterThan(20);
    // It must have read the ambient theme, not a constant: the stubbed token
    // palette's editor background is #141416.
    expect(first?.colors?.['editor.background']?.toLowerCase()).toBe('#141416');
  });

  it('a rejected colour value does not resolve to the inherited body colour', async () => {
    const { resolveColor } = await import('../monacoSetup');
    // An unparseable value must not silently become --text-main (white).
    expect(resolveColor('not-a-color', '#123456')).toBe('#123456');
  });
});
