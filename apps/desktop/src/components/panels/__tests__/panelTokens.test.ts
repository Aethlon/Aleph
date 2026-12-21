/**
 * Token + palette guards for the activity rail and the files panel.
 *
 * BUG 1 was invisible precisely because a missing custom property fails
 * silently: `var(--typo)` computes to nothing, the declaration is dropped, and
 * the surface just looks off in a packaged build. These assertions read the
 * sources and the stylesheets instead of a computed style, because jsdom has no
 * cascade for custom properties.
 */
import { describe, it, expect } from 'vitest';
import { tokensCss } from '../../../packages/ui/tokens/__tests__/tokenSource';
import shadcnCss from '../../../styles/shadcn.css?raw';
import windowChromeCss from '../../../styles/window-chrome.css?raw';
import workspaceCss from '../../../styles/workspace.css?raw';
import fileTreeSrc from '../FileTree.tsx?raw';
import materialIconsSrc from '../MaterialIcons.tsx?raw';
import leftSidebarSrc from '../../../layouts/workspace/LeftSidebar.tsx?raw';

/** Every custom property the shell's own stylesheets define. */
function definedTokens(): Set<string> {
  const sheets = [tokensCss, shadcnCss, windowChromeCss, workspaceCss];
  const out = new Set<string>();
  for (const sheet of sheets) {
    for (const m of sheet.matchAll(/(--[a-zA-Z0-9-]+)\s*:/g)) out.add(m[1]);
  }
  return out;
}

/** var(--x) references in a source, with a fallback stripped. */
function referencedTokens(src: string): string[] {
  return [...src.matchAll(/var\(\s*(--[a-zA-Z0-9-]+)/g)].map((m) => m[1]);
}

describe('rail + files panel - token resolution', () => {
  it('resolves every var(--*) the rail and the file tree reference', () => {
    const defined = definedTokens();
    // --vscode-*/--monaco-* are injected by Monaco at runtime; the rest must
    // exist in a stylesheet or the declaration is silently dropped.
    const foreign = /^--(vscode|monaco)-/;
    const missing = [
      ...new Set([
        ...referencedTokens(fileTreeSrc),
        ...referencedTokens(materialIconsSrc),
        ...referencedTokens(leftSidebarSrc),
        ...referencedTokens(workspaceCss),
      ]),
    ]
      .filter((t) => !defined.has(t) && !foreign.test(t))
      .sort();
    expect(missing, `undefined token(s): ${missing.join(', ')}`).toEqual([]);
  });

  it('derives --border-subtle instead of pinning a dark-only hairline', () => {
    // It has 8 consumers (rail footer, tree connectors, context menu, problems
    // panel) and used to resolve to a literal #1B1B19 in all 16 themes, which
    // drew a near-black line on every light theme.
    const decl = tokensCss.match(/--border-subtle:\s*([^;]+);/)?.[1] ?? '';
    expect(decl).toContain('color-mix');
    expect(decl).toContain('var(--text-main)');
  });

  it('keeps the glyph pole flipped per theme polarity', () => {
    expect(tokensCss).toMatch(/--glyph-keep:\s*\d+%/);
    expect(tokensCss).toMatch(/--glyph-shift-to:\s*#ffffff/);
    // The light group must come after :root to win at equal specificity, and
    // must name every light flavor plus the custom light theme.
    const lightGroup = tokensCss.slice(tokensCss.indexOf('.theme-gruvbox-light'));
    for (const flavor of [
      'theme-light',
      'theme-nord-light',
      'theme-solarized-light',
      'theme-github-light',
      'theme-catppuccin-latte',
      'theme-tokyo-day',
      'theme-rose-pine-dawn',
      'theme-gruvbox-light',
      'theme-custom-light',
    ]) {
      expect(lightGroup, `${flavor} is missing from the light glyph group`).toContain(`.${flavor}`);
    }
    expect(lightGroup).toMatch(/--glyph-keep:\s*\d+%/);
    expect(lightGroup).toMatch(/--glyph-shift-to:\s*#000000/);
  });
});

describe('file tree glyphs - theme-independent palette, theme-aware paint', () => {
  it('never paints a raw palette hex', () => {
    // The hues stay hardcoded (they are data), but every one of them must reach
    // the icon through glyph(), or the light themes lose the glyphs.
    expect(materialIconsSrc).toContain('color={glyph(color)}');
    expect(materialIconsSrc).not.toMatch(/color=\{color\}/);
    expect(materialIconsSrc).toMatch(/color-mix\(in oklch, \$\{hue\} var\(--glyph-keep\), var\(--glyph-shift-to\)\)/);
  });

  it('uses the real file glyphs it imports', () => {
    // .gradle / *.properties used to render a padlock via a placeholder alias.
    expect(materialIconsSrc).not.toContain('FileCogIconAlias');
    expect(materialIconsSrc).toMatch(/icon: FileCogIcon/);
  });
});

describe('activity rail - geometry contract', () => {
  it('is a ~60px rail with no divider in the floating pill', () => {
    expect(tokensCss.match(/--rail-w:\s*([\d.]+)rem/)?.[1]).toBe('4.25');
    const rail = workspaceCss.match(/\.haru-sidebar\s*\{([^}]*)\}/)?.[1] ?? '';
    expect(rail).toMatch(/flex:\s*0 0 var\(--rail-w\)/);
    expect(rail).toMatch(/min-width:\s*var\(--rail-w\)/);
    expect(rail).toMatch(/max-width:\s*var\(--rail-w\)/);

    // The rail surface is the inset ::before pill; the footer adds spacing and
    // no second divider.
    const footer = workspaceCss.match(/\.haru-sidebar-footer\s*\{([^}]*)\}/)?.[1] ?? '';
    expect(footer).not.toMatch(/border-top:/);
    expect(footer).not.toMatch(/box-shadow:/);
  });
});
