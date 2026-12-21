/**
 * Guard for the shared rail + sidebar vocabulary in `styles/workspace.css`.
 *
 * THE BUG THIS EXISTS FOR: a class name is a string. TypeScript cannot see it,
 * jsdom has no cascade to evaluate it, and `activityRail.test.tsx` can only
 * assert the rules it already knows about. So when the file tree, the outline,
 * the project-context strip and the history timeline were given one shared row /
 * header / badge / empty-state vocabulary, a single mistyped prefix
 * (`haruu-row` instead of `haru-row`) would have left four panels rendering as
 * unstyled text and every test green. This file reads the sources and the sheet
 * instead, the same way `components/debug/__tests__/runDebugStylesheet.test.ts`
 * does for its panel, and pins the four things that can put the vocabulary back
 * on the floor:
 *
 *   1. a class a component renders that no rule defines  -> class inventory
 *   2. a rule nothing renders (a rename left the old name) -> class inventory
 *   3. a `var(--typo)` / literal hex in a vocabulary rule -> token + colour audit
 *   4. a transition over the 240ms budget                   -> motion budget
 *
 * House style: sources come in as `?raw` imports (no `@types/node` in this
 * project, so nothing here touches `node:fs`).
 */
import { describe, it, expect } from 'vitest';
import { tokensCss } from '../../packages/ui/tokens/__tests__/tokenSource';
import workspaceCss from '../../styles/workspace.css?raw';
import leftSidebarSrc from '../../layouts/workspace/LeftSidebar.tsx?raw';
import activityBarSrc from '../../packages/workbench/navigation/ActivityBar.tsx?raw';
import appShellSrc from '../../layouts/AppShell.tsx?raw';
import fileTreeSrc from '../panels/FileTree.tsx?raw';
import outlineSrc from '../panels/OutlinePanel.tsx?raw';
import projectContextSrc from '../panels/ProjectContextPanel.tsx?raw';
import historySrc from '../HistoryPanel.tsx?raw';

/**
 * The class namespaces this pass owns. Matching is by PREFIX, not by exact
 * name, because the failure this file exists for is a mistyped prefix: an exact
 * comparison would shrug at `haru-rowz` and let four panels render unstyled.
 *
 * The rail's own geometry rules (`.haru-sidebar`, `.haru-sidebar-item`) are
 * deliberately not here - `activityRail.test.tsx` asserts those, and prefixing
 * them here would double-count the same rules.
 */
const VOCABULARY = [
  'haru-row',
  'haru-badge',
  'haru-section',
  'haru-empty',
  'haru-sidebar-item-tooltip',
  'haru-sidebar-item-badge',
  'haru-side-panel',
] as const;

/** Components that render the vocabulary. */
const COMPONENTS: ReadonlyArray<readonly [string, string]> = [
  ['layouts/workspace/LeftSidebar.tsx', leftSidebarSrc],
  ['packages/workbench/navigation/ActivityBar.tsx', activityBarSrc],
  ['layouts/AppShell.tsx', appShellSrc],
  ['components/panels/FileTree.tsx', fileTreeSrc],
  ['components/panels/OutlinePanel.tsx', outlineSrc],
  ['components/panels/ProjectContextPanel.tsx', projectContextSrc],
  ['components/HistoryPanel.tsx', historySrc],
];

/** Source with comments removed: a class in prose is a mention, not code. */
function code(src: string): string {
  return src.replace(/\/\*[\s\S]*?\*\//g, '').replace(/^\s*\/\/.*$/gm, '');
}

/** Base class names a component renders, attribute selectors stripped. */
function usedClasses(src: string): Set<string> {
  const out = new Set<string>();
  for (const m of code(src).matchAll(/haru-[a-z0-9-]+/g)) {
    // `haru-sidebar-item-tooltip` and `haru-row-label-mono` are distinct classes;
    // the vocabulary list is matched by prefix below, so keep them whole.
    out.add(m[0]);
  }
  return out;
}

/** Base class names a stylesheet defines, attribute selectors stripped. */
function definedClasses(css: string): Set<string> {
  return new Set(
    [...code(css).matchAll(/\.(haru-[a-z0-9-]+)/g)].map((m) => m[1]),
  );
}

/** In the vocabulary: the class name, or anything extending its prefix. */
function isVocabulary(name: string): boolean {
  return VOCABULARY.some((c) => name.startsWith(c));
}

/** The declaration blocks whose selector names a vocabulary class. */
function vocabularyBlocks(css: string): string {
  return css
    .split('}')
    .filter((block) => VOCABULARY.some((c) => block.includes(`.${c}`)))
    .join('}');
}

/** Every custom property tokens.css declares (root + all 16 themes). */
function declaredTokens(css: string): Set<string> {
  return new Set([...code(css).matchAll(/(--[a-zA-Z0-9-]+)\s*:/g)].map((m) => m[1]));
}

describe('rail + sidebar vocabulary - class inventory', () => {
  const defined = definedClasses(workspaceCss);

  it('defines every vocabulary class the components render', () => {
    const missingByComponent = COMPONENTS.map(([name, src]) => {
      const missing = [...usedClasses(src)].filter((c) => isVocabulary(c) && !defined.has(c));
      return [name, missing] as const;
    }).filter(([, missing]) => missing.length > 0);

    const detail = missingByComponent
      .map(([name, missing]) => `${name}: ${missing.join(', ')}`)
      .join(' | ');
    expect(detail, `class(es) rendered but defined in no rule: ${detail}`).toBe('');
  });

  it('defines no vocabulary class nothing renders', () => {
    const used = new Set(COMPONENTS.flatMap(([, src]) => [...usedClasses(src)]));
    const dead = [...defined].filter((c) => isVocabulary(c) && !used.has(c)).sort();
    expect(dead, `class(es) defined but never rendered: ${dead.join(', ')}`).toEqual([]);
  });

  it('serves every badge tone a component asks for', () => {
    // The tone is data on the element and a colour on the sheet, so a typo in
    // either place is invisible. Pair them up here instead.
    const asked = new Set<string>();
    for (const [, src] of COMPONENTS) {
      for (const m of code(src).matchAll(/data-tone=['"]([a-z]+)['"]/g)) asked.add(m[1]);
    }
    const offered = new Set(
      [...workspaceCss.matchAll(/\.haru-badge\[data-tone=['"]([a-z]+)['"]\]/g)].map((m) => m[1]),
    );
    expect([...asked].filter((t) => !offered.has(t)).sort(), 'undefined badge tone(s)').toEqual([]);
  });

  it('gives one row rhythm to every panel, from one token', () => {
    const row = workspaceCss.match(/^\.haru-row\s*\{([^}]*)\}/m)?.[1] ?? '';
    expect(row, 'the .haru-row rule is missing').toMatch(/min-height:\s*var\(--row-h\)/);
    // One declaration in tokens.css: a second --row-h anywhere would mean two
    // rhythms and the panels would drift apart again.
    expect(tokensCss.match(/--row-h\s*:/g)).toHaveLength(1);
  });
});

describe('rail + sidebar vocabulary - tokens, colour and motion', () => {
  const blocks = vocabularyBlocks(workspaceCss);

  it('resolves every var(--*) the vocabulary references', () => {
    const known = declaredTokens(tokensCss);
    const missing = [...new Set([...blocks.matchAll(/var\(\s*(--[a-zA-Z0-9-]+)/g)].map((m) => m[1]))]
      .filter((t) => !known.has(t))
      .sort();
    expect(missing, `undefined token(s): ${missing.join(', ')}`).toEqual([]);
  });

  it('paints no literal colour in a vocabulary rule', () => {
    // 16 themes: a hex or rgba() literal survives all of them as a foreign
    // colour. `transparent` and `color-mix()` over var(--*) are the sanctioned
    // ways to say "no paint" and "derived from a token".
    const literals = [...blocks.matchAll(/#[0-9a-fA-F]{3,8}\b|\brgba?\(/g)].map((m) => m[0]);
    expect(literals, `hardcoded colour(s) in the vocabulary: ${literals.join(', ')}`).toEqual([]);
  });

  it('keeps every vocabulary transition inside the 240ms budget', () => {
    // docs/UI_STYLE_GUIDE.md §5: content transitions <= 240ms, micro-interactions
    // 0.12-0.18s.
    const over = [...blocks.matchAll(/transition:\s*([^;]+);/g)]
      .flatMap(([, decl]) => [...decl.matchAll(/(\d*\.?\d+)(ms|s)\b/g)])
      .map(([, value, unit]) => ({ value: Number(value), ms: unit === 's' ? Number(value) * 1000 : Number(value) }))
      .filter((d) => d.ms > 240);
    expect(over.map((d) => `${d.ms}ms`), `transition(s) over budget: ${over.map((d) => d.ms).join(', ')}`).toEqual([]);
  });

  it('signals a selected row with a shape as well as a wash', () => {
    // A colour change alone is not a selection: it disappears in a greyscale
    // screenshot and in a colour-blind reader's eye.
    const marker = workspaceCss.match(/\.haru-row\[aria-selected='true'\]::before\s*,\s*\.haru-row\.selected::before\s*\{([^}]*)\}/)?.[1]
      ?? workspaceCss.match(/\.haru-row\.selected::before\s*\{([^}]*)\}/)?.[1]
      ?? '';
    expect(marker, 'the selected-row accent bar is missing').toMatch(/background:\s*var\(--accent\)/);
  });

  it('respects prefers-reduced-motion for every new transition', () => {
    const block = workspaceCss.slice(workspaceCss.indexOf('@media (prefers-reduced-motion: reduce)'));
    for (const cls of ['.haru-row', '.haru-section', '.haru-sidebar-item-tooltip']) {
      expect(block.slice(0, 900), `${cls} still animates under reduced motion`).toContain(cls);
    }
  });
});
