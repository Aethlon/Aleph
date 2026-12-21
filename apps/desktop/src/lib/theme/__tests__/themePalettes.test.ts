/**
 * Palette contract for the built-in themes.
 *
 * `tokens.css` is a stylesheet, so TypeScript cannot see a missing surface, a
 * status colour that vanishes on a light background, or swatch metadata that
 * drifts from the palette it claims to preview. These checks read the real
 * sheet with `?raw`, the same way the sidebar/editor token tests do.
 */
import { describe, expect, it } from 'vitest';
import { tokensCss } from '../../../packages/ui/tokens/__tests__/tokenSource';
import { THEMES } from '../themes';

type Vars = Record<string, string>;

/** All declarations in every `.theme-*` / `:root` block, merged per selector. */
function readBlocks(css: string): Record<string, Vars> {
    const blocks: Record<string, Vars> = {};
    for (const match of css.matchAll(/(\.theme-[a-z0-9-]+|:root)\s*\{([^}]*)\}/g)) {
        const vars = blocks[match[1]] ?? {};
        for (const line of match[2].split(/[;\r\n]/)) {
            const decl = line.match(/--([\w-]+)\s*:\s*(.+)/);
            if (decl) vars[decl[1]] = decl[2].trim();
        }
        blocks[match[1]] = vars;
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

const REQUIRED = [
    'bg-deep',
    'bg-base',
    'bg-surface',
    'bg-panel',
    'bg-card',
    'bg-elevated',
    'bg-hover',
    'bg-active',
    'text-main',
    'text-muted',
    'text-tertiary',
    'text-dim',
    'text-faint',
    'accent',
    'accent-fg',
    'accent-2',
    'border',
    'border-strong',
];

describe('built-in theme palette contract', () => {
    it('keeps every persisted built-in id', () => {
        expect(THEMES.map((theme) => theme.id).sort()).toEqual(
            [
                'catppuccin',
                'catppuccin-latte',
                'crew',
                'dark',
                'dracula',
                'github-dark',
                'github-light',
                'gruvbox-light',
                'light',
                'midnight',
                'nord',
                'nord-light',
                'obsidian',
                'opencode-dark',
                'opencode-light',
                'rose-pine',
                'rose-pine-dawn',
                'sand',
                'solarized-light',
                'tokyo-day',
                'tokyo-night',
            ].sort(),
        );
    });

    it('declares the whole surface ladder and accent pair for every preset', () => {
        for (const theme of THEMES) {
            const vars = blocks[`.theme-${theme.id}`];
            expect(vars, `${theme.id} has no token block`).toBeTruthy();
            const missing = REQUIRED.filter((key) => !vars[key]);
            expect(missing, `${theme.id} is missing ${missing.join(', ')}`).toEqual([]);
        }
    });

    it('keeps picker metadata equal to the real palette', () => {
        for (const theme of THEMES) {
            const vars = blocks[`.theme-${theme.id}`];
            const actual = [
                vars['bg-deep'],
                vars['bg-surface'],
                vars['bg-panel'],
                vars['accent'],
                vars['text-main'],
            ].map((value) => value.toUpperCase());
            const declared = theme.c.map((value) => value.toUpperCase());
            expect(declared, `${theme.id} swatches drifted from tokens.css`).toEqual(actual);
        }
    });

    it('keeps text, accents and statuses legible on every palette', () => {
        for (const theme of THEMES) {
            const vars = blocks[`.theme-${theme.id}`];
            const get = (key: string) => vars[key] ?? root[key];
            const base = vars['bg-base'];

            // Body and secondary text; faint is decorative/disabled and only
            // has to stay visible, not WCAG AA.
            const textTargets: Array<[string, number]> = [
                ['text-main', 7],
                ['text-muted', 4.5],
                ['text-tertiary', 3.8],
                ['text-dim', 3.0],
                ['text-faint', 2.4],
            ];
            for (const [key, target] of textTargets) {
                const ratio = contrast(get(key), base);
                expect(ratio, `${theme.id}: --${key} is ${ratio?.toFixed(2)}:1 on --bg-base`).not.toBeNull();
                expect(ratio!, `${theme.id}: --${key} is ${ratio!.toFixed(2)}:1 on --bg-base`).toBeGreaterThanOrEqual(target);
            }

            // Accent is used as text, and as a filled button with --accent-fg.
            const accent = contrast(get('accent'), base);
            expect(accent!, `${theme.id}: accent is ${accent?.toFixed(2)}:1 on --bg-base`).toBeGreaterThanOrEqual(4.5);
            const onAccent = contrast(get('accent'), get('accent-fg'));
            expect(onAccent!, `${theme.id}: accent-fg is ${onAccent?.toFixed(2)}:1 on accent`).toBeGreaterThanOrEqual(4.5);

            // Errors, warnings, success and info are foregrounds, not fills.
            for (const key of ['error', 'warning', 'success', 'info']) {
                const ratio = contrast(get(key), base);
                expect(ratio!, `${theme.id}: --${key} is ${ratio?.toFixed(2)}:1 on --bg-base`).toBeGreaterThanOrEqual(4.5);
            }
        }
    });

    it('gives light presets their own lighter elevation ramp', () => {
        const elevationStart = tokensCss.indexOf('Light surfaces sit on paper');
        const glyphStart = tokensCss.indexOf('Light themes: invert the glyph pole');
        expect(elevationStart, 'light elevation group is missing').toBeGreaterThanOrEqual(0);
        expect(glyphStart, 'light glyph group is missing').toBeGreaterThanOrEqual(0);
        const lightRules = tokensCss.slice(elevationStart, tokensCss.indexOf('CUSTOM THEMES', glyphStart));
        for (const theme of THEMES.filter((entry) => entry.mode === 'light')) {
            expect(lightRules, `.theme-${theme.id} is absent from the light elevation/glyph rules`).toContain(`.theme-${theme.id}`);
        }
    });
});

describe('editor highlight ladder contrast', () => {
    // The ladder shares live in foundation.css as color-mix() rungs over
    // --bg-base; monacoSetup.ts bakes the same shares into Monaco's theme.
    // These bounds are the contract that makes the ladder safe on every
    // palette: selected text keeps --text-main and must stay legible on the
    // wash (>= 4.5:1), while the wash itself must stay *visible* against the
    // canvas without becoming a slab (floors well under the measured minima
    // 1.29:1 selection / 1.38:1 find / 1.12:1 occurrence, with the solid
    // accent edge carrying the rest of the definition).
    function rungShare(token: string): number {
        const value = root[token];
        expect(value, `--${token} is missing from the :root token source`).toBeTruthy();
        const match = /var\(--([\w-]+)\)\s*([\d.]+)%/.exec(value!);
        expect(match, `--${token} is not a color-mix rung: ${value}`).toBeTruthy();
        return Number(match![2]) / 100;
    }

    function mixHex(fgHex: string, bgHex: string, share: number): string {
        const fg = hex(fgHex);
        const bg = hex(bgHex);
        expect(fg && bg, `cannot blend ${fgHex} over ${bgHex}`).toBeTruthy();
        const mixed = fg!.map((channel, i) => Math.round(channel * share + bg![i] * (1 - share)));
        return `#${mixed.map((channel) => channel.toString(16).padStart(2, '0')).join('')}`;
    }

    it('keeps selected/occurrence/find text legible and washes visible on every palette', () => {
        const selectionShare = rungShare('editor-selection');
        const idleShare = rungShare('editor-selection-idle');
        const occurrenceShare = rungShare('editor-occurrence');
        const findShare = rungShare('editor-find-match');
        const findActiveShare = rungShare('editor-find-active');

        for (const theme of THEMES) {
            const vars = blocks[`.theme-${theme.id}`];
            const get = (key: string) => vars[key] ?? root[key];
            const bg = vars['bg-base'];
            const text = get('text-main');

            const selection = mixHex(get('accent'), bg, selectionShare);
            const onSelection = contrast(text, selection);
            expect(onSelection!, `${theme.id}: text on selection wash is ${onSelection?.toFixed(2)}:1`).toBeGreaterThanOrEqual(4.5);
            const selectionVisible = contrast(selection, bg);
            expect(selectionVisible!, `${theme.id}: selection wash visibility is ${selectionVisible?.toFixed(2)}:1`).toBeGreaterThanOrEqual(1.2);

            const idle = mixHex(text, bg, idleShare);
            const onIdle = contrast(text, idle);
            expect(onIdle!, `${theme.id}: text on idle selection is ${onIdle?.toFixed(2)}:1`).toBeGreaterThanOrEqual(4.5);

            const findActive = mixHex(get('warning'), bg, findActiveShare);
            const onFindActive = contrast(text, findActive);
            expect(onFindActive!, `${theme.id}: text on active find is ${onFindActive?.toFixed(2)}:1`).toBeGreaterThanOrEqual(3.5);

            const findMatch = mixHex(get('warning'), bg, findShare);
            const findVisible = contrast(findMatch, bg);
            expect(findVisible!, `${theme.id}: find wash visibility is ${findVisible?.toFixed(2)}:1`).toBeGreaterThanOrEqual(1.3);

            const occurrence = mixHex(get('accent'), bg, occurrenceShare);
            const occurrenceVisible = contrast(occurrence, bg);
            expect(occurrenceVisible!, `${theme.id}: occurrence wash visibility is ${occurrenceVisible?.toFixed(2)}:1`).toBeGreaterThanOrEqual(1.08);
        }
    });
});
