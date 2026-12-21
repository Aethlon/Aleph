/**
 * The primary `agent` window now hosts the IDE, so its capability must cover
 * the IDE's native surface without turning into a blanket grant.
 *
 * The IDE talks to the backend through app commands (registered in
 * `apps/desktop/src-tauri/src/lib.rs`) plus three plugin families it genuinely uses: native
 * dialogs, the OS opener, and notifications. The updater and process plugins
 * are not called from the renderer (the updater goes through `haru_*` app
 * commands), so they stay out of the agent capability. `core:app:allow-version`
 * is the one addition: UpdateChecker/Diagnostics call `getVersion()`.
 */
import { describe, expect, it } from 'vitest';
// @ts-expect-error - @types/node is not installed; Vitest runs in node.
import { existsSync, readFileSync } from 'node:fs';
// @ts-expect-error - as above
import { dirname, resolve } from 'node:path';

declare const process: { cwd(): string };

function findCapability(): string {
  let dir = process.cwd();
  for (let i = 0; i < 8; i += 1) {
    const candidate = resolve(dir, 'apps', 'desktop', 'src-tauri', 'capabilities', 'agent.json');
    if (existsSync(candidate)) return candidate;
    const parent = dirname(dir);
    if (parent === dir) break;
    dir = parent;
  }
  throw new Error('apps/desktop/src-tauri/capabilities/agent.json not found from ' + process.cwd());
}

const capability = JSON.parse(readFileSync(findCapability(), 'utf8')) as {
  windows?: string[];
  permissions?: string[];
};
const permissions = new Set(capability.permissions ?? []);

describe('agent window capability for the hosted IDE', () => {
  it('targets only the primary agent label', () => {
    expect(capability.windows).toEqual(['agent']);
  });

  it('grants the IDE dialog/opener/version surface it actually calls', () => {
    expect(permissions.has('dialog:default')).toBe(true);
    expect(permissions.has('opener:default')).toBe(true);
    expect(permissions.has('core:app:allow-version')).toBe(true);
    expect(permissions.has('core:webview:allow-set-webview-zoom')).toBe(true);
    expect(permissions.has('core:webview:allow-create-webview-window')).toBe(true);
  });

  it('does not widen the agent into updater/process plugin grants', () => {
    expect(permissions.has('updater:default')).toBe(false);
    expect(permissions.has('process:allow-restart')).toBe(false);
  });
});
