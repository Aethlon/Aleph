/**
 * Why this test exists
 * --------------------
 * The packaged app rendered a broken editor: every line stacked onto line 1 as a
 * smear, the gutter collapsed to zero width, and the minimap - a <canvas>, the
 * one thing that needs no CSS - was the only thing still correct. `tauri dev` was
 * fine. Five rounds of "fixes" (self-hosted fonts, remeasureFonts, reveal
 * recovery, a one-editor refactor) treated symptoms and changed nothing, because
 * the cause was upstream of all of them.
 *
 * The cause: dist/index.html ships an inline <style>, and when Tauri serves
 * assets over the tauri:// protocol it rewrites the CSP - see
 * tauri-2.11.5/src/manager/mod.rs:96-104 calling replace_csp_nonce, which at
 * :126-152 generates a random nonce, stamps it into every <style> tag, and
 * appends `'nonce-<random>'` to style-src. Per the CSP spec, a nonce source in a
 * directive makes 'unsafe-inline' inert for that directive. Monaco positions each
 * line with an inline style attribute and injects its theme as a runtime <style>,
 * so both are refused: the lines lose their `top` and the gutter its width.
 * tauri dev serves from Vite's devUrl, where none of this rewriting happens.
 *
 * This test models that rewriting and asserts the app is configured so it cannot
 * happen. It fails loudly if anyone re-adds an inline <style> without also
 * disabling the modification.
 */
import { describe, it, expect } from 'vitest';
// @ts-expect-error - @types/node is not installed; vitest runs in node so fs/path are available at runtime
import { readFileSync, existsSync } from 'node:fs';
// @ts-expect-error - as above
import { resolve, dirname } from 'node:path';

declare const process: { cwd(): string };

/** Walk up from the runner's cwd until the backend config is found. */
function findTauriConfig(): string {
  let dir = process.cwd();
  for (let i = 0; i < 8; i++) {
    const candidate = resolve(dir, 'apps', 'desktop', 'src-tauri', 'tauri.conf.json');
    if (existsSync(candidate)) return candidate;
    const parent = dirname(dir);
    if (parent === dir) break;
    dir = parent;
  }
  throw new Error('apps/desktop/src-tauri/tauri.conf.json not found from ' + process.cwd());
}

const config = JSON.parse(readFileSync(findTauriConfig(), 'utf8'));
const csp: string = config?.app?.security?.csp ?? '';
const disabled: string[] = config?.app?.security?.dangerousDisableAssetCspModification ?? [];

/** The CSP spec rule that matters: a nonce source voids 'unsafe-inline'. */
export function unsafeInlineEffective(directive: string): boolean {
  return /'unsafe-inline'/.test(directive) && !/'nonce-[^']+'/.test(directive);
}

function directiveValue(name: string): string {
  const m = new RegExp(`(?:^|;\\s*)${name}\\s+([^;]*)`).exec(csp);
  return m ? m[1] : '';
}

/**
 * Faithful model of tauri-2.11.5 replace_csp_nonce + inject_nonce_token:
 * a nonce is emitted only when the asset actually contains a <style> element
 * (mod.rs:140 guards on `!(nonces.is_empty() && hashes.is_empty())`).
 */
function tauriWouldNonceStyleSrc(html: string, canModifyStyleSrc: boolean): string[] {
  if (!canModifyStyleSrc) return [];
  if (!/<style[\s>]/i.test(html)) return [];
  return [`'nonce-${Math.floor(Math.random() * 1e9)}'`];
}

describe('packaged CSP must not void inline styles', () => {
  it('reads the real tauri.conf.json', () => {
    expect(typeof csp).toBe('string');
    expect(csp.length).toBeGreaterThan(0);
  });

  it('disables Tauri\'s style-src rewriting', () => {
    // This single key is the fix. Without it the nonce is added and every inline
    // style in the document - including Monaco's per-line positioning - dies.
    expect(disabled).toContain('style-src');
  });

  it('leaves script-src under Tauri\'s control', () => {
    // The escape hatch must stay narrow: script-src keeps its nonce, so remote
    // scripts are still refused.
    expect(disabled).not.toContain('script-src');
    expect(unsafeInlineEffective(directiveValue('script-src'))).toBe(false);
  });

  it('keeps unsafe-inline effective for style-src in the packaged build', () => {
    expect(unsafeInlineEffective(directiveValue('style-src'))).toBe(true);
  });

  it('pins the mechanism: a nonce would void unsafe-inline', () => {
    const withNonce = `style-src 'self' 'unsafe-inline' ${tauriWouldNonceStyleSrc('<style></style>', true).join(' ')}`;
    const withoutNonce = `style-src 'self' 'unsafe-inline' ${tauriWouldNonceStyleSrc('<style></style>', false).join(' ')}`;
    // Sanity: this is why the config key matters at all.
    expect(unsafeInlineEffective(withNonce)).toBe(false);
    expect(unsafeInlineEffective(withoutNonce)).toBe(true);
  });

  it('drops remote font origins, which are self-hosted now', () => {
    // A remote font is both a CSP hole and a second production-only failure mode:
    // it cannot be relied on offline, and a font that loads late is exactly what
    // breaks the editor's metrics.
    expect(csp).not.toMatch(/fonts\.googleapis\.com/);
    expect(csp).not.toMatch(/fonts\.gstatic\.com/);
  });

  it('keeps the editor worker permitted', () => {
    // Regression guard: workers are spawned from /assets, so they need 'self'
    // plus blob for the fallback path.
    const worker = directiveValue('worker-src');
    expect(worker).toContain("'self'");
    expect(worker).toContain('blob:');
  });
});
