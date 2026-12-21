/**
 * Rail letter badge contract.
 *
 * Session rows and project headers paint a letter on one of the shared 8-hue
 * avatar fills. The old `--accent-fg` ink was dark on dark themes (the accent
 * is pastel there) and light on light themes, so it fought the active theme and
 * dropped below readable contrast on several hues. The rail now uses
 * `--text-main` over a `color-mix()` of the tone toward `--bg-deep`; this test
 * reads the real stylesheet + token sources and verifies the contract holds
 * across every built-in palette and the custom-theme defaults.
 */
import { describe, expect, it } from 'vitest';
import { tokensCss } from '../../../packages/ui/tokens/__tests__/tokenSource';
import { CUSTOM_THEME_DEFAULTS, THEMES } from '../../../lib/theme/themes';
import railCss from '../rail.css?raw';

type Vars = Record<string, string>;

/** All declarations in every `.theme-*` / `:root` block, merged per selector. */
function readBlocks(css: string): Record<string, Vars> {
  const blocks: Record<string, Vars> = {};
  for (const match of css.matchAll(/(\.theme-[a-z0-9-]+|:root)\s*\{([^}]*)\}/g)) {
    const vars = (blocks[match[1]] ??= {});
    for (const line of match[2].split(/[;\r\n]/)) {
      const decl = line.match(/--([\w-]+)\s*:\s*(.+)/);
      if (decl) vars[decl[1]] = decl[2].trim();
    }
  }
  return blocks;
}

const blocks = readBlocks(tokensCss);
const root = blocks[':root'];

function hex(value: string | undefined): [number, number, number] | null {
  if (!value) return null;
  const match = /^#([0-9a-f]{3,8})$/i.exec(value.trim());
  if (!match) return null;
  let body = match[1];
  if (body.length === 3) body = [...body].map((c) => c + c).join('');
  if (body.length === 8) body = body.slice(0, 6);
  const n = parseInt(body, 16);
  return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
}

function toHex(rgb: number[]): string {
  return `#${rgb.map((channel) => Math.round(channel).toString(16).padStart(2, '0')).join('')}`;
}

/** CSS `color-mix(in srgb, fg share%, bg)` over gamma-encoded channels. */
function mixSrgb(fg: string, bg: string, share: number): string {
  const a = hex(fg);
  const b = hex(bg);
  if (!a || !b) throw new Error(`cannot mix ${fg} over ${bg}`);
  return toHex(a.map((channel, i) => channel * share + b[i] * (1 - share)));
}

function luminance(value: string | undefined): number | null {
  const rgb = hex(value);
  if (!rgb) return null;
  const [r, g, b] = rgb.map((channel) => {
    const c = channel / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

function contrast(a: string | undefined, b: string | undefined): number | null {
  const first = luminance(a);
  const second = luminance(b);
  if (first == null || second == null) return null;
  return (Math.max(first, second) + 0.05) / (Math.min(first, second) + 0.05);
}

const sharedRule = /\.haw-rail-projmark\[data-tone\],\s*\.haw-rail-project-icon\[data-tone\]\s*\{([^}]*)\}/.exec(
  railCss,
);
const lightRule =
  /:is\(\s*\[data-theme-mode='light'\][\s\S]*?\)\s*:is\(\.haw-rail-projmark\[data-tone\],\s*\.haw-rail-project-icon\[data-tone\]\)\s*\{([^}]*)\}/.exec(
    railCss,
);

function shareFrom(rule: RegExpExecArray | null, label: string): number {
  expect(rule, `${label} badge rule is missing`).toBeTruthy();
  const match = /--rail-badge-share:\s*([\d.]+)%/.exec(rule![1]);
  expect(match, `${label} badge rule has no --rail-badge-share`).toBeTruthy();
  return Number(match![1]) / 100;
}

const darkShare = shareFrom(sharedRule, 'base');
const lightShare = shareFrom(lightRule, 'light');

describe('rail letter badges', () => {
  it('uses theme ink over a tone mixed toward the rail surface, never --accent-fg', () => {
    expect(sharedRule![1]).toMatch(/color:\s*var\(--text-main\)/);
    expect(sharedRule![1]).toMatch(
      /background:\s*color-mix\(in srgb, var\(--rail-badge-hue\) var\(--rail-badge-share\), var\(--bg-deep\)\)/,
    );
    expect(railCss).not.toMatch(/--accent-fg/);
  });

  it('paints no literal colour in the badge rules', () => {
    const badgeRules = railCss.slice(sharedRule!.index, lightRule!.index + lightRule![0].length);
    expect(badgeRules).not.toMatch(/#[0-9a-f]{3,8}\b|\brgba?\(/i);
  });

  it('maps all 8 avatar tones for both badge classes', () => {
    for (let tone = 1; tone <= 8; tone += 1) {
      expect(railCss).toContain(
        `.haw-rail-projmark[data-tone='${tone}'],\n.haw-rail-project-icon[data-tone='${tone}'] { --rail-badge-hue: var(--avatar-${tone}); }`,
      );
    }
  });

  it('keeps the light override in step with the light themes in tokens', () => {
    const group = lightRule![0].slice(0, lightRule![0].indexOf(') :is('));
    expect(group).toContain("[data-theme-mode='light']");
    const named = new Set([...group.matchAll(/\.(theme-[a-z-]+)/g)].map((match) => match[1]));
    const expected = new Set([
      ...THEMES.filter((theme) => theme.mode === 'light').map((theme) => `theme-${theme.id}`),
      'theme-custom-light',
    ]);
    expect([...expected].filter((name) => !named.has(name))).toEqual([]);
    expect([...named].filter((name) => !expected.has(name))).toEqual([]);
  });

  it('keeps >= 4.5:1 letter contrast across every built-in theme and custom defaults', () => {
    const avatars = Object.fromEntries(
      Array.from({ length: 8 }, (_, i) => {
        const value = root[`avatar-${i + 1}`];
        expect(hex(value), `--avatar-${i + 1} is missing from tokens`).not.toBeNull();
        return [i + 1, value];
      }),
    );

    const palettes: Array<{ label: string; mode: 'dark' | 'light'; textMain: string; bgDeep: string }> = [
      ...THEMES.map((theme) => {
        const vars = blocks[`.theme-${theme.id}`];
        expect(vars, `theme-${theme.id} has no token block`).toBeTruthy();
        return {
          label: theme.id,
          mode: theme.mode,
          textMain: vars['text-main'],
          bgDeep: vars['bg-deep'],
        };
      }),
      {
        label: 'custom-dark',
        mode: 'dark',
        textMain: CUSTOM_THEME_DEFAULTS.dark.textMain,
        bgDeep: CUSTOM_THEME_DEFAULTS.dark.bgDeep,
      },
      {
        label: 'custom-light',
        mode: 'light',
        textMain: CUSTOM_THEME_DEFAULTS.light.textMain,
        bgDeep: CUSTOM_THEME_DEFAULTS.light.bgDeep,
      },
    ];

    for (const palette of palettes) {
      const share = palette.mode === 'dark' ? darkShare : lightShare;
      const textLum = luminance(palette.textMain);
      expect(textLum, `${palette.label}: --text-main is not a hex colour`).not.toBeNull();
      for (const [tone, avatar] of Object.entries(avatars)) {
        const bg = mixSrgb(avatar, palette.bgDeep, share);
        const ratio = contrast(palette.textMain, bg);
        expect(ratio, `${palette.label}: tone ${tone} (${bg}) is ${ratio?.toFixed(2)}:1`).not.toBeNull();
        expect(
          ratio!,
          `${palette.label}: --text-main on tone ${tone} (${bg}) is ${ratio!.toFixed(2)}:1`,
        ).toBeGreaterThanOrEqual(4.5);
        const bgLum = luminance(bg)!;
        if (palette.mode === 'dark') {
          expect(textLum!, `${palette.label}: dark themes must use light letters`).toBeGreaterThan(bgLum);
        } else {
          expect(textLum!, `${palette.label}: light themes must use dark letters`).toBeLessThan(bgLum);
        }
      }
    }
  });
});
