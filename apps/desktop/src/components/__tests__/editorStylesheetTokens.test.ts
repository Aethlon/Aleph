/**
 * Token audit for the editor chrome stylesheets.
 *
 * A missing custom property is the one class of UI bug that survives review
 * and a screenshot: `var(--haru-editor-guid)` computes to nothing, the whole
 * declaration is dropped, and the surface merely looks off. Every editor
 * affordance added here - caret, selection tint, current line, guides, inlay
 * hints, minimap slider, sticky scroll, scrollbars - is a `color-mix()` chain
 * over theme tokens, so one typo in one token name silently removes a rule
 * that a computed-style test in jsdom could never catch (jsdom has no cascade
 * for custom properties). Hence: read the sources.
 *
 * House style follows `components/panels/__tests__/panelTokens.test.ts`.
 */
import { describe, it, expect } from 'vitest';
import { tokensCss } from '../../packages/ui/tokens/__tests__/tokenSource';
import baseCss from '../../styles/base.css?raw';
import workspaceCss from '../../styles/workspace.css?raw';
import editorOverlaysCss from '../editor/editor-overlays.css?raw';
import editorHoverCss from '../editor/editor-hover.css?raw';
import blameGutterCss from '../editor/blame-gutter.css?raw';

const SHEETS: ReadonlyArray<readonly [string, string]> = [
  ['components/editor/editor-overlays.css', editorOverlaysCss],
  ['components/editor/editor-hover.css', editorHoverCss],
  ['components/editor/blame-gutter.css', blameGutterCss],
  ['styles/workspace.css', workspaceCss],
];

/** Every custom property a stylesheet declares itself. */
function declares(css: string): Set<string> {
  return new Set([...css.matchAll(/(--[a-zA-Z0-9-]+)\s*:/g)].map((m) => m[1]));
}

/** var(--x) references; the fallback inside var() is a second match, not noise. */
function references(css: string): string[] {
  return [...css.matchAll(/var\(\s*(--[a-zA-Z0-9-]+)/g)].map((m) => m[1]);
}

// Monaco injects the `--vscode-*` block itself (standaloneThemeService.js,
// into a <style> appended to <head> at runtime) and `--guide-color` /
// `--indent-color` are set by its indent-guide theming participant.
const RUNTIME_INJECTED = /^--(vscode|monaco|guide|indent)-/;

describe('editor chrome - token resolution', () => {
  it('resolves every var(--*) the editor stylesheets reference', () => {
    const known = new Set([...declares(tokensCss), ...declares(baseCss)]);
    const missingBySheet = SHEETS.map(([name, css]) => {
      const local = declares(css);
      return [
        name,
        [...new Set(references(css))].filter((t) => !known.has(t) && !local.has(t) && !RUNTIME_INJECTED.test(t)),
      ] as const;
    }).filter(([, missing]) => missing.length > 0);

    const detail = missingBySheet.map(([name, missing]) => `${name}: ${missing.join(', ')}`).join(' | ');
    expect(detail, `undefined token(s) — ${detail}`).toBe('');
  });

  it('keeps the editor sheets on tokens.css / base.css, not on shadcn or window-chrome', () => {
    // Stricter than the rail audit: those two sheets are chrome-scoped, so a
    // dependency on shadcn.css or window-chrome.css would resolve in the app
    // but break the moment either is loaded without the editor.
    const canonical = new Set([...declares(tokensCss), ...declares(baseCss)]);
    const leaks = SHEETS.flatMap(([name, css]) => {
      const local = declares(css);
      return [...new Set(references(css))]
        .filter((t) => !local.has(t) && !RUNTIME_INJECTED.test(t) && !canonical.has(t))
        .map((t) => `${name} -> ${t}`);
    });
    expect(leaks, `non-canonical token(s): ${leaks.join(', ')}`).toEqual([]);
  });

  it('paints no literal colour in the overlay + hover sheets', () => {
    // Every colour must be a var(--*) token or a color-mix() of one; a hex or
    // rgba() literal here survives all 16 themes as a foreign colour.
    for (const name of ['components/editor/editor-overlays.css', 'components/editor/editor-hover.css'] as const) {
      const css = SHEETS.find(([n]) => n === name)?.[1] ?? '';
      const literals = [...css.matchAll(/#[0-9a-fA-F]{3,8}\b|\brgba?\(/g)].map((m) => m[0]);
      expect(literals, `${name} has a hardcoded colour: ${literals.join(', ')}`).toEqual([]);
    }
  });

  it('gives every --haru-editor-* a :root default as well as the light-flavor override', () => {
    // The light group is an override, never the only definition: a theme added
    // to tokens.css but not to the group below would otherwise inherit nothing.
    const rootBlock = editorOverlaysCss.slice(0, editorOverlaysCss.indexOf(':root:is('));
    const rootDecls = declares(rootBlock);
    const all = declares(editorOverlaysCss);
    const scoped = [...all]
      .filter((t) => t.startsWith('--haru-editor-'))
      .filter((t) => !rootDecls.has(t));
    expect(scoped, `declared only inside the light group: ${scoped.join(', ')}`).toEqual([]);
  });

  it('keeps the light-flavor group in step with the one in tokens.css', () => {
    // A light theme added to tokens.css but not to the group below would
    // silently keep the dark-theme shares, so the two lists must match.
    const flavorsIn = (css: string) => {
      const start = css.indexOf(':is(');
      expect(start, 'no :is() flavor group found').toBeGreaterThan(-1);
      const end = css.indexOf(')', start);
      return new Set([...css.slice(start, end).matchAll(/\.(theme-[a-z-]+)/g)].map((m) => m[1]));
    };
    const groupStart = editorOverlaysCss.indexOf(':root:is(');
    expect(groupStart).toBeGreaterThan(-1);

    const expected = flavorsIn(tokensCss);
    expect(expected.size).toBeGreaterThan(0);
    const actual = flavorsIn(editorOverlaysCss);
    expect([...expected].filter((f) => !actual.has(f)), 'light flavor(s) missing from the editor group').toEqual([]);
    expect([...actual].filter((f) => !expected.has(f)), 'editor group names a flavor tokens.css does not define').toEqual([]);
  });
});

/** One foundation ladder rung: `--editor-x: color-mix(in srgb, var(--hue) N%, var(--bg-base))`. */
function ladderRung(css: string, token: string): { hue: string; share: number } {
  const match = new RegExp(
    `--${token}:\\s*color-mix\\(in srgb, var\\(--([\\w-]+)\\)\\s*([\\d.]+)%,\\s*var\\(--bg-base\\)\\)`,
  ).exec(css);
  expect(match, `${token} is not a color-mix rung over --bg-base in the token source`).toBeTruthy();
  return { hue: match![1], share: Number(match![2]) };
}

describe('editor highlight ladder - CSS tokens', () => {
  it('declares every rung at its ladder share in foundation.css', () => {
    // Source of truth for the ladder percentages (monacoSetup.ts mirrors them
    // for Monaco's hex-literal theme API; themePalettes.test.ts asserts the
    // per-theme effect of these exact shares).
    const cases: ReadonlyArray<readonly [string, string, number, number]> = [
      // token, hue, min %, max %
      ['editor-selection', 'accent', 18, 22],
      ['editor-selection-idle', 'text-main', 8, 10],
      ['editor-occurrence', 'accent', 10, 12],
      ['editor-occurrence-strong', 'accent', 10, 13],
      ['editor-find-match', 'warning', 23, 27],
      ['editor-find-active', 'warning', 43, 47],
      ['editor-range-highlight', 'accent', 4, 8],
    ];
    for (const [token, hue, min, max] of cases) {
      const rung = ladderRung(tokensCss, token);
      expect(rung.hue, `${token} hue`).toBe(hue);
      expect(rung.share, `${token} share`).toBeGreaterThanOrEqual(min);
      expect(rung.share, `${token} share`).toBeLessThanOrEqual(max);
    }
    expect(tokensCss).toMatch(/--editor-selection-edge:\s*var\(--accent\)/);
  });

  it('aliases the editor selection tokens to the foundation ladder (one source)', () => {
    expect(editorOverlaysCss).toMatch(/--haru-editor-selection:\s*var\(--editor-selection\)/);
    expect(editorOverlaysCss).toMatch(/--haru-editor-selection-idle:\s*var\(--editor-selection-idle\)/);
    expect(editorOverlaysCss).toMatch(/--haru-editor-selection-edge:\s*var\(--editor-selection-edge\)/);
    // The old saturated fills must not come back as literals.
    expect(editorOverlaysCss).not.toMatch(/--haru-editor-selection:\s*color-mix\(in srgb, var\(--accent\)\s*(?:[3-9]\d|\d{3})%/);
  });

  it('paints the focused selection with a solid 1px edge, vertical-only', () => {
    const rule = /\.monaco-editor\.focused \.selected-text\s*\{([^}]*)\}/.exec(editorOverlaysCss);
    expect(rule, 'focused .selected-text rule missing').toBeTruthy();
    expect(rule![1]).toContain('inset 1px 0 0 0 var(--haru-editor-selection-edge)');
    expect(rule![1]).toContain('inset -1px 0 0 0 var(--haru-editor-selection-edge)');
    // No horizontal insets: they would draw ruled seams through multi-line selections.
    expect(rule![1]).not.toMatch(/inset 0 1px|inset 0 -1px/);
  });

  it('paints fully covered lines with the same ladder rungs, focused vs idle distinct', () => {
    // The whole-line decoration (`.haru-selected-line`) extends a covered
    // line edge to edge behind the glyph-sized `.selected-text` pieces; it
    // must reuse the ladder tokens, never a new fill.
    const idle = /\.monaco-editor \.haru-selected-line\s*\{([^}]*)\}/.exec(editorOverlaysCss);
    expect(idle, 'idle .haru-selected-line rule missing').toBeTruthy();
    expect(idle![1]).toContain('background-color: var(--haru-editor-selection-idle)');
    const focused = /\.monaco-editor\.focused \.haru-selected-line\s*\{([^}]*)\}/.exec(editorOverlaysCss);
    expect(focused, 'focused .haru-selected-line rule missing').toBeTruthy();
    expect(focused![1]).toContain('background-color: var(--haru-editor-selection)');
    expect(focused![1]).not.toContain('--haru-editor-selection-idle');
    // No width/clip of its own: Monaco sizes the piece (left:0;width:100% per
    // view line); a width here would desync wrapped/scrolled rows.
    expect(idle![1]).not.toMatch(/(?:^|;)\s*(width|overflow)\s*:/);
  });

  it('aligns app-wide ::selection with the editor ladder, foreground unchanged', () => {
    const selection = /::selection\s*\{([^}]*)\}/.exec(baseCss);
    expect(selection, '::selection rule missing from base.css').toBeTruthy();
    expect(selection![1]).toContain('background: var(--selection-fill');
    // No colour override: selected text keeps its own foreground, as in the editor.
    expect(selection![1]).not.toMatch(/(?:^|;)\s*color\s*:/);
    // The fill is the ladder token, defined once in foundation.css — base.css
    // must not pin its own hex/ink pair over it (that pair was theme-blind).
    expect(baseCss).not.toMatch(/--selection-(?:fill|ink):\s*#/);
    expect(baseCss).not.toContain('--selection-ink');
    expect(tokensCss).toMatch(/--selection-fill:\s*var\(--editor-selection\)/);
  });
});
