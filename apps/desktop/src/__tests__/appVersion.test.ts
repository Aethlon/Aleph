/**
 * Why this test exists
 * --------------------
 * The application version is declared three times: `apps/desktop/package.json`,
 * `apps/desktop/src-tauri/tauri.conf.json` (what Tauri stamps into the bundle and the updater
 * manifest) and the `haru` package in `apps/desktop/src-tauri/Cargo.toml`. They have to agree,
 * or an installer can be named one version while the updater and the binary
 * report another. This pins all three to a single value so a bump cannot leave
 * one of them behind.
 */
import { describe, it, expect } from 'vitest';
// @ts-expect-error - @types/node is not installed; vitest runs in node so fs/path are available at runtime
import { readFileSync, existsSync } from 'node:fs';
// @ts-expect-error - as above
import { resolve, dirname } from 'node:path';

declare const process: { cwd(): string };

/** Walk up from the runner's cwd until the repo-relative file is found. */
function findRepoFile(relative: string): string {
  let dir = process.cwd();
  for (let i = 0; i < 8; i++) {
    const candidate = resolve(dir, relative);
    if (existsSync(candidate)) return candidate;
    const parent = dirname(dir);
    if (parent === dir) break;
    dir = parent;
  }
  throw new Error(relative + ' not found from ' + process.cwd());
}

/** First `version = "..."` inside the `[package]` table of a Cargo.toml. */
function cargoPackageVersion(toml: string): string {
  const packageSection = /^\[package\]\s*$([\s\S]*?)(?=^\[)/m.exec(toml);
  if (!packageSection) throw new Error('no [package] section');
  const version = /^\s*version\s*=\s*"([^"]+)"/m.exec(packageSection[1]);
  if (!version) throw new Error('no version in [package]');
  return version[1];
}

describe('app version', () => {
  it('matches across package.json, tauri.conf.json and the haru crate', () => {
    const packageJson = JSON.parse(readFileSync(findRepoFile('apps/desktop/package.json'), 'utf8'));
    const tauriConf = JSON.parse(readFileSync(findRepoFile('apps/desktop/src-tauri/tauri.conf.json'), 'utf8'));
    const cargoToml = readFileSync(findRepoFile('apps/desktop/src-tauri/Cargo.toml'), 'utf8');

    const version = packageJson.version as string;
    expect(version).toMatch(/^\d+\.\d+\.\d+/);
    expect(tauriConf.version).toBe(version);
    expect(cargoPackageVersion(cargoToml)).toBe(version);
  });
});
