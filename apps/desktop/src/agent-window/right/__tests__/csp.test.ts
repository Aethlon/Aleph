import { describe, expect, it } from 'vitest';
import tauriConfig from '../../../../src-tauri/tauri.conf.json';

/**
 * The Browser tab is a real browser: it may frame any http(s) page, but the
 * app's own document stays locked down. Keep both halves under test.
 */
describe('agent window CSP', () => {
  const csp = (tauriConfig as { app: { security: { csp: string } } }).app.security.csp;

  it('permits http and https frames', () => {
    expect(csp).toContain('frame-src http: https:');
    expect(csp).not.toMatch(/frame-src\s+\*/);
  });

  it('keeps the hard object and embedding rules', () => {
    expect(csp).toContain("object-src 'none'");
    expect(csp).toContain("frame-ancestors 'none'");
    expect(csp).toContain("base-uri 'self'");
  });
});
