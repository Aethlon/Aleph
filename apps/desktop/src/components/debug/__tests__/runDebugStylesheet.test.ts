/**
 * Stylesheet guard for the Run & Debug surfaces.
 *
 * THE BUG THIS EXISTS FOR: `DebugPanel.tsx` and `DebugConsole.tsx` shipped
 * with ten `haru-debug-*` classes plus `haru-bp-jump` that were defined in no
 * stylesheet anywhere in the repo. A class name is a string — TypeScript
 * cannot see it, jsdom has no cascade to evaluate it, and the panel rendered
 * as unstyled 16px text that only a human looking at the screen would catch.
 * So the inventory is asserted against the sources, the same way
 * `components/__tests__/editorStylesheetTokens.test.ts` and
 * `components/panels/__tests__/panelTokens.test.ts` do it for their sheets.
 *
 * Three things can put this panel back on the floor, and each has an
 * assertion here:
 *   1. a class used by a component and never defined  -> class inventory
 *   2. a class defined in a sheet that never loads     -> static import chain
 *   3. a `var(--typo)` / literal hex in the sheet      -> token + colour audit
 *
 * No `@types/node` in this project, so nothing here touches `node:fs`: the
 * sources come in as `?raw` string imports, which is the house pattern
 * (see `panelTokens.test.ts`).
 */
import { describe, it, expect } from 'vitest';
import debugPanelSrc from '../DebugPanel.tsx?raw';
import debugConsoleSrc from '../DebugConsole.tsx?raw';
import debugVocabularySrc from '../debugVocabulary.tsx?raw';
import sheet from '../run-debug.css?raw';
import { tokensCss } from '../../../packages/ui/tokens/__tests__/tokenSource';
import mainSrc from '../../../main.tsx?raw';
import appSrc from '../../../App.tsx?raw';
import appShellSrc from '../../../layouts/AppShell.tsx?raw';
import bottomDockSrc from '../../../features/terminal/BottomDock.tsx?raw';

/** Components whose class inventory this test owns. */
const COMPONENTS: ReadonlyArray<readonly [string, string]> = [
  ['components/debug/DebugPanel.tsx', debugPanelSrc],
  ['components/debug/DebugConsole.tsx', debugConsoleSrc],
];

/**
 * Every source that RENDERS a `haru-debug-*` class, which is a wider set than
 * the two entry components: `debugVocabulary.tsx` owns the session strip, the
 * section header and the empty block that both surfaces share. A class used
 * there and defined nowhere is the same unstyled panel this file was written
 * after, so it has to fail the same guard. Ordering matters only for the
 * static-import checks below, which are about the entry chain.
 */
const CLASS_SOURCES: ReadonlyArray<readonly [string, string]> = [
  ...COMPONENTS,
  ['components/debug/debugVocabulary.tsx', debugVocabularySrc],
];

/** The two classes the panel uses that are not `haru-debug-*` prefixed. */
const EXTRA_CLASSES = ['haru-bp-jump'] as const;

/**
 * Source with comments removed. Every scan below runs on this: a class name in
 * prose, a `var(--typo)` in a comment and a commented-out `import` are all
 * mentions, not code, and counting them as code is how a deleted rule or an
 * unwired sheet slips through a guard.
 */
function code(src: string): string {
  return src.replace(/\/\*[\s\S]*?\*\//g, '').replace(/^\s*\/\/.*$/gm, '');
}

/**
 * Class names a component renders. Scans the whole file for the prefix rather
 * than only `className="..."` so a template literal (`haru-debug-row ${x}`) and
 * a class added by a rename are both picked up.
 */
function usedClasses(src: string): Set<string> {
  return new Set([...code(src).matchAll(/\bharu-debug-[a-z0-9-]+\b/g)].map((m) => m[0]));
}

/** Class names a stylesheet defines: `.foo` in a selector position. */
function definedClasses(css: string): Set<string> {
  return new Set([...code(css).matchAll(/\.(haru-debug-[a-z0-9-]+)/g)].map((m) => m[1]));
}

/** Every custom property the token sheet declares (root + all 16 themes). */
function declaredTokens(css: string): Set<string> {
  return new Set([...code(css).matchAll(/(--[a-zA-Z0-9-]+)\s*:/g)].map((m) => m[1]));
}

/** var(--x) references. A fallback inside var() is a second match, not noise. */
function referencedTokens(css: string): string[] {
  return [...code(css).matchAll(/var\(\s*(--[a-zA-Z0-9-]+)/g)].map((m) => m[1]);
}

/**
 * True when `source` pulls `specifier` in with a *static* import.
 * `import(` deliberately does not match: the required whitespace after the
 * keyword rejects it, and that is the point - Vite/Rollup code-splits a lazily
 * imported stylesheet into a fetched chunk, which is precisely how a sheet
 * ends up "present in the repo but not applied" at first paint.
 */
function staticallyImports(source: string, specifier: string): boolean {
  return new RegExp(`(?:^|[\\s;}])import\\s+[^;'"]*['"]${specifier}['"]`).test(code(source));
}

describe('run + debug - class inventory', () => {
  const defined = definedClasses(sheet);

  it('defines every haru-debug-* class the components render', () => {
    const missingByComponent = CLASS_SOURCES.map(([name, src]) => {
      const missing = [...usedClasses(src)].filter((c) => !defined.has(c));
      return [name, missing] as const;
    }).filter(([, missing]) => missing.length > 0);

    const detail = missingByComponent
      .map(([name, missing]) => `${name}: ${missing.join(', ')}`)
      .join(' | ');
    expect(detail, `class(es) used but defined in no rule: ${detail}`).toBe('');
  });

  it('defines the non-prefixed classes the panel also relies on', () => {
    // `haru-bp-jump` was in the same state of limbo as the prefixed ones: a
    // class on the only clickable part of a breakpoint row, defined nowhere.
    const used = CLASS_SOURCES.some(([, src]) => EXTRA_CLASSES.some((c) => code(src).includes(c)));
    expect(used, 'none of the components uses haru-bp-jump any more - drop it from this test').toBe(true);

    const missing = EXTRA_CLASSES.filter((c) => !code(sheet).includes(`.${c}`));
    expect(missing, `class(es) used but defined in no rule: ${missing.join(', ')}`).toEqual([]);
  });

  it('defines no class the components never render', () => {
    // Catches the other direction of the same drift: a rule left behind after
    // a rename, which reads as "styled" in review while doing nothing.
    const used = new Set(CLASS_SOURCES.flatMap(([, src]) => [...usedClasses(src)]));
    const dead = [...defined].filter((c) => !used.has(c)).sort();
    expect(dead, `class(es) defined but never rendered: ${dead.join(', ')}`).toEqual([]);
  });

  it('covers the full class list the components were written against', () => {
    // The ten from the bug report, pinned so a future delete cannot quietly
    // shrink the surface. The two classes the components gained afterwards -
    // `haru-debug-panel` and `haru-debug-row-active` - are covered by the two
    // scans above rather than named here.
    for (const c of [
      'haru-debug-btn',
      'haru-debug-row',
      'haru-debug-dim',
      'haru-debug-empty',
      'haru-debug-console',
      'haru-debug-status',
      'haru-debug-file-label',
      'haru-debug-icon-btn',
      'haru-debug-error-box',
      'haru-debug-scope-row',
    ]) {
      expect(defined.has(c), `${c} is no longer defined in run-debug.css`).toBe(true);
    }
  });
});

describe('run + debug - the sheet actually loads', () => {
  it('is imported by the components, not merely present on disk', () => {
    // A stylesheet nobody imports is a file in the repo, not CSS in the app.
    // Both components import it so neither can outrun the other.
    for (const [name, src] of COMPONENTS) {
      expect(
        staticallyImports(src, './run-debug.css'),
        `${name} does not statically import ./run-debug.css`,
      ).toBe(true);
    }
  });

  it('reaches the main entry through static imports only', () => {
    // Rollup hoists a statically imported stylesheet into the entry's CSS
    // bundle; behind a dynamic import it becomes a separate fetched chunk and
    // the panel paints unstyled until it lands. This walks the current
    // import graph (main -> App -> AppShell -> DebugPanel, and
    // main -> App -> AppShell -> BottomDock -> DebugConsole) so the property
    // is asserted, not assumed.
    expect(staticallyImports(mainSrc, './App'), 'main.tsx must import ./App statically').toBe(true);
    expect(staticallyImports(appSrc, './layouts/AppShell'), 'App.tsx must import ./layouts/AppShell statically').toBe(true);
    expect(
      staticallyImports(appShellSrc, '../components/debug/DebugPanel'),
      'AppShell.tsx must import DebugPanel statically (or this test needs the new anchor)',
    ).toBe(true);
    expect(
      staticallyImports(appShellSrc, '../features/terminal/BottomDock'),
      'AppShell.tsx must import BottomDock statically',
    ).toBe(true);
    expect(
      staticallyImports(bottomDockSrc, '../../components/debug/DebugConsole'),
      'BottomDock.tsx must import DebugConsole statically (or this test needs the new anchor)',
    ).toBe(true);
  });
});

describe('run + debug - token resolution', () => {
  it('resolves every var(--*) the sheet references', () => {
    // A custom property left undefined makes the WHOLE declaration invalid at
    // computed-value time, so a typo does not fall back - it deletes the rule.
    const known = declaredTokens(tokensCss);
    const missing = [...new Set(referencedTokens(sheet))].filter((t) => !known.has(t)).sort();
    expect(missing, `undefined token(s): ${missing.join(', ')}`).toEqual([]);
  });

  it('paints no literal colour in the sheet', () => {
    // 16 themes, so a hex or rgba() literal survives all of them as a foreign
    // colour. `transparent` and `color-mix()` over var(--*) are the sanctioned
    // ways to say "no paint" and "derived from a token".
    const paint = code(sheet);
    const literals = [...paint.matchAll(/#[0-9a-fA-F]{3,8}\b|\brgba?\(/g)].map((m) => m[0]);
    expect(literals, `hardcoded colour(s) in run-debug.css: ${literals.join(', ')}`).toEqual([]);
  });

  it('keeps every transition inside the 240ms budget', () => {
    // docs/UI_STYLE_GUIDE.md §5: content transitions <= 240ms on
    // [0.16, 1, 0.3, 1] (which is --ease-out), micro-interactions 0.12-0.18s.
    const over = [...code(sheet).matchAll(/transition:\s*([^;]+);/g)]
      .flatMap(([, decl]) => [...decl.matchAll(/(\d*\.?\d+)(ms|s)\b/g)])
      .map(([, value, unit]) => ({ value: Number(value), ms: unit === 's' ? Number(value) * 1000 : Number(value) }))
      .filter((d) => d.ms > 240);
    expect(
      over.map((d) => `${d.ms}ms`),
      `transition(s) over the 240ms budget: ${over.map((d) => d.ms).join(', ')}`,
    ).toEqual([]);
  });
});
