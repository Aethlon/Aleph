import { describe, expect, it } from 'vitest';
import { THEMES, resolveEffectiveTheme } from '../themes';
import { planThemeApplication } from '../service';
import { isBuiltinThemeId, parseCustomThemeDocument } from '../schema';
import { tokensCss } from '../../../packages/ui/tokens/__tests__/tokenSource';

/**
 * The Crew theme is the ADE default, so it is held to the same contract as any
 * other built-in: registered with matching swatches, resolvable, and valid as a
 * base for a custom theme document.
 */
describe('Crew theme registration', () => {
    const crew = THEMES.find((theme) => theme.id === 'crew');

    it('is a dark built-in with five swatches', () => {
        expect(crew).toBeTruthy();
        expect(crew?.mode).toBe('dark');
        expect(crew?.label).toBe('Crew');
        expect(crew?.c).toHaveLength(5);
        for (const value of crew?.c ?? []) expect(value).toMatch(/^#[0-9a-f]{6}$/i);
    });

    it('uses cobalt as its accent, matching the remote console palette', () => {
        const start = tokensCss.indexOf('.theme-crew');
        const block = tokensCss.slice(start, tokensCss.indexOf('}', start));
        const decl = (name: string) =>
            new RegExp(`--${name}:\\s*(#[0-9a-f]{6})`, 'i').exec(block)?.[1]?.toUpperCase();
        // Soft cobalt carries text/focus on the warm surfaces; the stronger
        // fill carries white text. --accent-fg is dark ink on the soft accent
        // (white on #7C93FF would be 2.81:1, under the 4.5:1 palette contract).
        expect(decl('accent')).toBe('#7C93FF');
        expect(decl('accent-fg')).toBe('#081124');
        expect(decl('accent-fill')).toBe('#3D5AF1');
        expect(decl('accent-fill-fg')).toBe('#FFFFFF');
        expect(crew?.c[3]).toBe('#7C93FF');
        expect(block).not.toContain('#F0A868');
    });

    it('has a token block in the theme source', () => {
        expect(tokensCss).toMatch(/\.theme-crew\s*\{/);
        for (const token of ['--bg-deep', '--bg-surface', '--bg-panel', '--accent', '--text-main']) {
            const block = tokensCss.slice(tokensCss.indexOf('.theme-crew'));
            expect(block.slice(0, block.indexOf('}')), token).toContain(token);
        }
    });

    it('resolves as a built-in id and as a custom-theme base', () => {
        expect(isBuiltinThemeId('crew')).toBe(true);
        expect(resolveEffectiveTheme({ themeMode: 'dark', darkThemeId: 'crew' }, true)).toEqual({
            id: 'crew',
            mode: 'dark',
            custom: null,
        });
        const parsed = parseCustomThemeDocument({ name: 'Crew fork', mode: 'dark', base: 'crew', tokens: {} });
        expect(parsed.ok).toBe(true);
    });

    it('plans its own first paint from the swatch metadata', () => {
        const plan = planThemeApplication({ themeMode: 'dark', darkThemeId: 'crew' }, true);
        expect(plan.themeClass).toBe('theme-crew');
        expect(plan.backgroundColor).toBe(crew?.c[0]);
        expect(plan.textColor).toBe(crew?.c[4]);
        expect(plan.customProperties).toEqual({});
    });
});
