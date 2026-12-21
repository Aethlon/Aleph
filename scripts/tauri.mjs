#!/usr/bin/env node
// Single entry point for the Tauri CLI.
//
// `tauri.conf.json` lives in apps/desktop/src-tauri, so the CLI must run with
// that directory as its working directory. This launcher does that from the
// repository root, which is why `npm run dev` and `npm run build` work without
// `cd` first.
import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const isWindows = process.platform === 'win32';
const cli = path.join(root, 'apps', 'desktop', 'node_modules', '.bin', isWindows ? 'tauri.cmd' : 'tauri');

if (!existsSync(cli)) {
  console.error(`tauri CLI not found at ${cli}\nRun: npm --prefix apps/desktop install`);
  process.exit(1);
}

const args = process.argv.slice(2);
const cwd = path.join(root, 'apps', 'desktop', 'src-tauri');

const quote = (value) => (/[\s"]/.test(value) ? `"${value.replace(/"/g, '\\"')}"` : value);
const child = isWindows
  // A .cmd shim needs a shell on Windows; build one quoted command line so
  // paths with spaces (e.g. the checkout location) survive intact.
  ? spawn([cli, ...args].map(quote).join(' '), { cwd, stdio: 'inherit', shell: true })
  : spawn(cli, args, { cwd, stdio: 'inherit' });

child.on('error', (error) => {
  console.error(`tauri: ${error.message}`);
  process.exit(1);
});
child.on('exit', (code, signal) => {
  if (signal) process.kill(process.pid, signal);
  else process.exit(code ?? 0);
});
