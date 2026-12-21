/**
 * The memory panel's density, spacing and colour guards.
 *
 * WHY THIS FILE EXISTS. The pass that gave the file tree, the debug panel and the
 * history timeline one row rhythm introduced a shared vocabulary (`.haru-row`,
 * `.haru-badge`, `.haru-section`, `.haru-empty` plus `--row-h`, `--row-gap`,
 * `--row-pad-x`, `--section-h`, `--badge-h`). The memory panel did not join it:
 * every row was hand-padded, every gap was a different literal, and the panel
 * read as a different application from the two surfaces beside it. Re-deriving
 * that by eye is not repeatable, and a mistyped class name is invisible to
 * TypeScript, invisible to jsdom, and green in every test — the same failure mode
 * `components/__tests__/sidebarVocabulary.test.ts` was written for.
 *
 * So this file reads the sources and the sheets, the way that one does, and
 * pins four things:
 *
 *  1. a class the memory sources render that no rule defines  -> class inventory
 *  2. a `var(--typo)` or a literal hex in a memory rule        -> token + colour
 *  3. a row height / padding spelled as a number               -> token-sourced
 *  4. a transition over the 240ms budget                       -> motion budget
 *
 * House style: sources come in as `?raw` imports (no `@types/node` in this
 * project, so nothing here touches `node:fs`).
 */
import { describe, it, expect } from 'vitest';
import { tokensCss } from '../../../packages/ui/tokens/__tests__/tokenSource';
import workspaceCss from '../../../styles/workspace.css?raw';
import memoryCss from '../memory.css?raw';
import memoryPanelSrc from '../MemoryPanel.tsx?raw';
import graphViewSrc from '../GraphView.tsx?raw';
import indexViewSrc from '../IndexView.tsx?raw';
import knowledgeViewSrc from '../KnowledgeView.tsx?raw';
import memorySearchSrc from '../MemorySearch.tsx?raw';
import plansViewSrc from '../PlansView.tsx?raw';
import sessionsViewSrc from '../SessionsView.tsx?raw';
import sharedTabSrc from '../SharedMemoryTab.tsx?raw';
import constraintViewSrc from '../ConstraintView.tsx?raw';
import episodicViewSrc from '../EpisodicMemoryView.tsx?raw';
import decisionViewSrc from '../DecisionGraphView.tsx?raw';
import patternViewSrc from '../PatternMemoryView.tsx?raw';
import reasoningTraceSrc from '../ReasoningTrace.tsx?raw';
import overviewSrc from '../MemoryOverview.tsx?raw';

/**
 * The vocabulary this panel is required to reuse. Prefixes, not exact names,
 * because the failure being guarded is a mistyped prefix: `haru-memory-rowz`
 * would render unstyled and an exact comparison would not notice.
 */
/** The shared vocabulary this panel is required to reuse, by name. */
const SHARED = ['haru-row', 'haru-badge', 'haru-section', 'haru-empty'] as const;

/** Every memory surface, with the file it lives in. */
const SOURCES: ReadonlyArray<readonly [string, string]> = [
  ['MemoryPanel.tsx', memoryPanelSrc],
  ['GraphView.tsx', graphViewSrc],
  ['IndexView.tsx', indexViewSrc],
  ['KnowledgeView.tsx', knowledgeViewSrc],
  ['MemorySearch.tsx', memorySearchSrc],
  ['PlansView.tsx', plansViewSrc],
  ['SessionsView.tsx', sessionsViewSrc],
  ['SharedMemoryTab.tsx', sharedTabSrc],
  ['ConstraintView.tsx', constraintViewSrc],
  ['EpisodicMemoryView.tsx', episodicViewSrc],
  ['DecisionGraphView.tsx', decisionViewSrc],
  ['PatternMemoryView.tsx', patternViewSrc],
  ['ReasoningTrace.tsx', reasoningTraceSrc],
  ['MemoryOverview.tsx', overviewSrc],
];

/** Source with comments stripped: a class in prose is a mention, not code. */
function code(src: string): string {
  return src.replace(/\/\*[\s\S]*?\*\//g, '').replace(/^\s*\/\/.*$/gm, '');
}

/**
 * Class names a source renders, attribute selectors and data values stripped.
 * Template literals count: a conditional class (`haru-row${on ? ' selected' : ''}`)
 * is how most of the vocabulary is applied here, and matching only quoted strings
 * would report those classes as rendered by nothing and invert every guard.
 */
function usedClasses(src: string): Set<string> {
  return new Set(
    [...code(src).matchAll(/className\s*=\s*(?:\{)?\s*[`'"]([^`'"]*)[`'"]/g)]
      .flatMap((m) => m[1].split(/\s+/))
      .map((c) => c.replace(/\$\{.*$/, ''))
      .filter(Boolean),
  );
}

/** Base class names a stylesheet defines, attribute selectors stripped. */
function definedClasses(...sheets: string[]): Set<string> {
  return new Set(
    sheets.flatMap((sheet) => [...code(sheet).matchAll(/\.(haru-[a-z0-9-]+)/g)].map((m) => m[1])),
  );
}

/** In the memory vocabulary: anything this pass added. */
function isMemory(name: string): boolean {
  return name.startsWith('haru-memory');
}

/** Every custom property tokens.css declares (root + all 16 themes). */
function declaredTokens(css: string): Set<string> {
  return new Set([...code(css).matchAll(/(--[a-zA-Z0-9-]+)\s*:/g)].map((m) => m[1]));
}

const memoryTokens = new Set(
  [...declaredTokens(tokensCss)].filter((t) =>
    ['--panel-pad', '--memory-bar-h', '--memory-card-pad', '--memory-card-gap',
      '--graph-fit-pad', '--graph-solo-min-px', '--graph-solo-share'].includes(t),
  ),
);

describe('memory panel - shared vocabulary reuse', () => {
  const defined = definedClasses(workspaceCss, memoryCss);

  it('defines every class the memory sources render', () => {
    const missingByFile = SOURCES.map(([name, src]) => {
      const missing = [...usedClasses(src)].filter((c) => isMemory(c) && !defined.has(c));
      return [name, missing] as const;
    }).filter(([, missing]) => missing.length > 0);

    const detail = missingByFile
      .map(([name, missing]) => `${name}: ${missing.join(', ')}`)
      .join(' | ');
    expect(detail, `class(es) rendered but defined in no rule: ${detail}`).toBe('');
  });

  it('defines no memory class nothing renders', () => {
    const used = new Set(SOURCES.flatMap(([, src]) => [...usedClasses(src)]));
    const dead = [...defined].filter((c) => isMemory(c) && !used.has(c)).sort();
    expect(dead, `class(es) defined but never rendered: ${dead.join(', ')}`).toEqual([]);
  });

  it('wears the shared row vocabulary where it used to hand-roll one', () => {
    // The three lists that were reported as cramped: the panel's own nav, the
    // graph's node list, and the index's two tables. Each must carry the shared
    // row / badge / section classes rather than its own inline geometry.
    const nav = memoryPanelSrc;
    expect(nav).toMatch(/className=\{`haru-row haru-memory-nav-row/);
    expect(nav).toMatch(/className="haru-section"/);
    expect(nav).toMatch(/className="haru-badge"/);

    const nodeList = graphViewSrc;
    expect(nodeList).toMatch(/className=\{`haru-row\$\{isFocus \? ' selected' : ''\}`\}/);
    expect(nodeList).toMatch(/className="haru-badge"/);

    const index = indexViewSrc;
    expect(index).toMatch(/className="haru-section"/);
    expect(index).toMatch(/className="haru-row"/);
  });

  it('gives the panel body one gutter and one block gap', () => {
    // The three ways this used to be spelled — 0.625rem, 1.5rem, and nothing at
    // all — are now `.haru-memory-body`, which reads `--panel-pad` and
    // `--memory-card-gap`. The check is on the *root* element of each sub-view
    // rather than every `padding` in the file: an input's `padding: '0 …'` is a
    // token-sourced horizontal inset with a deliberate zero, and flagging that
    // would be flagging the fix.
    expect(memoryCss).toMatch(/\.haru-memory-body\s*\{[^}]*padding:\s*var\(--panel-pad\)/);
    expect(memoryCss).toMatch(/\.haru-memory-body\s*\{[^}]*gap:\s*var\(--memory-card-gap\)/);
    for (const [name, src] of SOURCES) {
      const ownPadding = [...code(src).matchAll(/^[^/]*?padding:\s*'(0\.625rem|1\.5rem|2rem 1\.5rem|1rem)'/gm)];
      expect(ownPadding.map((m) => `${name}: ${m[0].trim()}`), `${name} still declares its own outer padding`).toEqual([]);
    }
  });

  it('gives the search field one row height', () => {
    expect(memoryCss).toMatch(/\.haru-memory-search\s*\{[^}]*min-height:\s*var\(--row-h\)/);
    // And the graph's search box is the same one, not a second field.
    expect(graphViewSrc).toMatch(/className="haru-memory-search"/);
  });

  it('puts the count badges on the shared chip', () => {
    // The `1` next to Knowledge and Plans in the nav, the edge count on every
    // node row, and the "12 files" chip in the graph header.
    expect(memoryPanelSrc).toMatch(/className="haru-badge">\{badge\}/);
    expect(graphViewSrc).toMatch(/className="haru-badge"/);
  });

  it('gives the two control strips one height', () => {
    // The panel header and the graph toolbar are the same job; if they had
    // different heights, switching to Graph View would change how much of the
    // panel is chrome.
    expect(memoryCss).toMatch(/\.haru-memory-bar\s*\{[^}]*min-height:\s*var\(--memory-bar-h\)/);
    expect(memoryPanelSrc).toMatch(/className="haru-memory-bar"/);
    expect(graphViewSrc).toMatch(/className="haru-memory-bar"/);
  });

  it('leaves the graph painting its own surface edge to edge', () => {
    // A gutter around a canvas is a letterbox, and it is what made the canvas
    // read as a small panel floating in a large one.
    expect(memoryPanelSrc).toMatch(/data-bleed=\{activeTab === 'graph'/);
    expect(memoryCss).toMatch(/\.haru-memory-body\[data-bleed='true'\]\s*\{\s*padding:\s*0/);
  });

  it('renders each shared class at least once, so the reuse is not accidental', () => {
  // The class-inventory checks above would pass on a file that rendered no
  // `haru-row` at all. This asserts the adoption itself: every one of the four
  // shared classes is in use somewhere in the feature.
  const used = new Set(SOURCES.flatMap(([, src]) => [...usedClasses(src)]));
  for (const cls of SHARED) {
    expect([...used].some((u) => u.startsWith(cls)), `${cls} is defined but never worn`).toBe(true);
  }
});

it('renders no class from a vocabulary it does not define at all', () => {
    // A whole-family typo (`haru-memory-` misspelled) would render every rule in
    // this pass inert while leaving every other test green. Pin the prefix.
    for (const [, src] of SOURCES) {
      const strays = [...usedClasses(src)].filter((c) => /^haru[^-\s]/.test(c));
      expect(strays, `non-haru class prefix(es): ${strays.join(', ')}`).toEqual([]);
    }
  });
});

describe('memory panel - tokens and colour', () => {
  it('declares every token this pass adds', () => {
    const expected = [
      '--panel-pad', '--memory-bar-h', '--memory-card-pad', '--memory-card-gap',
      '--graph-fit-pad', '--graph-solo-min-px', '--graph-solo-share',
    ];
    const missing = expected.filter((t) => !declaredTokens(tokensCss).has(t));
    expect(missing, `token(s) not declared in tokens.css: ${missing.join(', ')}`).toEqual([]);
    // And the set this file pins is exactly that set, so a future addition has to
    // be declared here too rather than slipping in undeclared.
    expect([...memoryTokens].sort()).toEqual([...expected].sort());
  });

  it('resolves every var(--*) the memory sheet references', () => {
    const known = declaredTokens(tokensCss);
    // `--vscode-*` / `--monaco-*` are injected at runtime; the rest must exist in
    // a stylesheet or the declaration is silently dropped.
    const foreign = /^--(vscode|monaco)-/;
    const missing = [...new Set([...memoryCss.matchAll(/var\(\s*(--[a-zA-Z0-9-]+)/g)].map((m) => m[1]))]
      .filter((t) => !known.has(t) && !foreign.test(t))
      .sort();
    expect(missing, `undefined token(s): ${missing.join(', ')}`).toEqual([]);
  });

  it('resolves every var(--*) the memory sources reference', () => {
    const known = declaredTokens(tokensCss);
    const referenced = new Set(
      SOURCES.flatMap(([, src]) => [...code(src).matchAll(/var\(\s*(--[a-zA-Z0-9-]+)/g)].map((m) => m[1])),
    );
    const missing = [...referenced].filter((t) => !known.has(t)).sort();
    expect(missing, `undefined token(s): ${missing.join(', ')}`).toEqual([]);
  });

  it('paints no literal colour in a memory rule', () => {
    // 16 themes: a hex or rgba() literal survives all of them as a foreign
    // colour. `transparent` and `color-mix()` over `var(--*)` are the sanctioned
    // ways to say "no paint" and "derived from a token".
    const literals = [...memoryCss.matchAll(/#[0-9a-fA-F]{3,8}\b|\brgba?\(/g)].map((m) => m[0]);
    expect(literals, `hardcoded colour(s) in memory.css: ${literals.join(', ')}`).toEqual([]);
  });

  it('paints no literal colour in an inline style it owns', () => {
    // The one exception, and it is deliberate: the canvas palette is resolved
    // from tokens into concrete strings (canvas cannot resolve `var()`), so the
    // graph's colours live in `graph/graphModel.ts` and are audited there.
    const literals = SOURCES
      .filter(([name]) => !name.endsWith('GraphView.tsx'))
      .flatMap(([name, src]) => [...code(src).matchAll(/(?:color|background)\s*:\s*['"`]?(#[0-9a-fA-F]{3,8}\b|rgba?\()/g)]
        .map((m) => `${name}: ${m[1]}`));
    expect(literals, `hardcoded colour(s): ${literals.join(', ')}`).toEqual([]);
  });

  it('takes every row height and padding from a token, not a number', () => {
    // The load-bearing check for "cramped with no spacing": a `minHeight: '20px'`
    // or `padding: '0.3rem 0.45rem'` on a list row is the defect this pass exists
    // to remove, whatever the number is. Scoped deliberately:
    //
    //  - row heights: `minHeight` on anything, and `height` on a row/chip.
    //  - paddings on a row, card, chip or field — not on an inline element that
    //    only needs a zero vertical edge (an input's `padding: '0 …'`).
    //  - block gaps on a sub-view root.
    //
    // `MemoryOverview` is a dashboard of bespoke editorial cards rather than a
    // list of records, so it is audited for its outer padding (the test above)
    // and its tokens rather than for every inner radius.
    /* The rule is one line: a spacing declaration in a memory source must not
     *contain a number that is doing spacing work*. Three things are exempt, and
     *each for a stated reason rather than by convenience:
     *
     *  - `0` as the vertical edge of a token-sourced horizontal inset. A field is
     *    `min-height: var(--row-h)` with `padding: '0 var(--row-pad-x)'`: the
     *    height is the token, and the zero says "do not add to it".
     *  - `margin: '0 auto'`, which centres a wide measure and spaces nothing.
     *  - `MemoryOverview`, a dashboard of bespoke editorial cards rather than a
     *    list of records; it is audited for its outer padding above.
     */
    const SPACING = /(?:min-?[hH]eight|[pP]adding|[gG]ap):\s*'([^']*)'/g;
    const NUMERIC = /-?(?:\d*\.)?\d+(?:rem|px|em)/;
    const offenders = SOURCES
      .filter(([name]) => !name.endsWith('MemoryOverview.tsx'))
      .flatMap(([name, src]) => {
        const hits: string[] = [];
        for (const m of code(src).matchAll(SPACING)) {
          const value = m[1].trim();
          // Strip the components that are token expressions or a bare zero; what
          // survives is a literal that is doing spacing work.
          const literal = value.replace(/var\(--[a-zA-Z0-9-]+\)/g, '').replace(/\b0\b/g, '').trim();
          if (!NUMERIC.test(literal)) continue;
          hits.push(`${m[0]} → '${value}'`);
        }
        return hits.map((hit) => `${name}: ${hit}`);
      });
    expect(offenders, `hardcoded metric(s): ${offenders.join(' | ')}`).toEqual([]);
  });

  it('sources the row rhythm in memory.css from the shared tokens', () => {
    // One row height, one section height, one chip height — the same three the
    // file tree reads. If a memory rule declared its own, the panels would drift.
    const block = (selector: string) =>
      memoryCss.match(new RegExp(`\\${selector}\\s*\\{([^}]*)\\}`))?.[1] ?? '';
    expect(block('.haru-memory-search')).toMatch(/var\(--row-h\)/);
    expect(block('.haru-memory-search')).toMatch(/var\(--row-pad-x\)/);
    expect(block('.haru-memory-fact')).toMatch(/var\(--badge-h\)/);
    expect(block('.haru-memory-chip')).toMatch(/var\(--badge-h\)/);
    expect(block('.haru-memory-tool-btn')).toMatch(/var\(--badge-h\)/);
    expect(block('.haru-memory-icon-btn')).toMatch(/var\(--badge-h\)/);
    expect(block('.haru-memory-stat')).toMatch(/var\(--row-h\)/);
    expect(block('.haru-memory-conn')).toMatch(/var\(--row-h\)/);
    expect(block('.haru-memory-nav-scroll')).toMatch(/var\(--section-gap\)/);
  });

  it('declares each token this pass uses exactly once', () => {
    // A second `--memory-card-gap:` anywhere would mean two list gaps and the
    // panel would stop matching itself.
    for (const token of memoryTokens) {
      const occurrences = [...tokensCss.matchAll(new RegExp(`${token}\\s*:`, 'g'))].length;
      expect(occurrences, `${token} is declared ${occurrences} times in tokens.css`).toBe(1);
    }
  });
});

describe('memory panel - motion budget', () => {
  it('keeps every memory transition inside the 240ms budget', () => {
    // docs/UI_STYLE_GUIDE.md §5: content transitions <= 240ms, micro-interactions
    // 0.12-0.18s.
    const over = [...memoryCss.matchAll(/transition:\s*([^;]+);/g)]
      .flatMap(([, decl]) => [...decl.matchAll(/(\d*\.?\d+)(ms|s)\b/g)])
      .map(([, value, unit]) => ({ value: Number(value), ms: unit === 's' ? Number(value) * 1000 : Number(value) }))
      .filter((d) => d.ms > 240);
    expect(over.map((d) => `${d.ms}ms`), `transition(s) over budget: ${over.map((d) => d.ms).join(', ')}`).toEqual([]);
  });

  it('animates the panel on the shell easing curve', () => {
    // Every new transition reads `--ease-out`, which is [0.16, 1, 0.3, 1] — the
    // curve §5 names. A bare `ease` here is what made the nav collapse read as
    // a different app next to the shell's own motion.
    //
    // The reduced-motion block is excluded and not by name-matching the selector:
    // it is read from the *front* of the sheet, because `transition: none` is the
    // point of that block and there is no curve left to assert there.
    const animated = memoryCss.slice(0, memoryCss.indexOf('@media (prefers-reduced-motion: reduce)'));
    const transitions = [...animated.matchAll(/transition:\s*([^;]+);/g)].map((m) => m[1]);
    expect(transitions.length).toBeGreaterThan(0);
    for (const decl of transitions) {
      expect(decl, `transition does not read --ease-out: ${decl}`).toContain('var(--ease-out)');
    }
  });

  it('respects prefers-reduced-motion for every new transition', () => {
    const block = memoryCss.slice(memoryCss.indexOf('@media (prefers-reduced-motion: reduce)'));
    expect(block, 'the reduced-motion block is missing').not.toBe('');
    for (const cls of ['.haru-memory-nav', '.haru-memory-icon-btn', '.haru-memory-search', '.haru-memory-card']) {
      expect(block, `${cls} still animates under reduced motion`).toContain(cls);
    }
  });

  it('moves the sub-tab transition on the same curve, inside the budget', () => {
    // The panel's own framer-motion transition; CSS `transition: none` cannot
    // reach it, which is why the panel reads the media query into state.
    expect(memoryPanelSrc).toMatch(/transition=\{\{ duration: prefersReduced \? 0\.1 : 0\.18, ease: \[0\.16, 1, 0\.3, 1\] \}\}/);
    expect(memoryPanelSrc).toMatch(/prefers-reduced-motion: reduce/);
  });
});