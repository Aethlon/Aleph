// Run before releasing either app while the dashboard has its own checkout.
import { readFile, readdir } from 'node:fs/promises';
import { resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = fileURLToPath(new URL('../', import.meta.url));
const desktop = resolve(root, 'packages/aleph-ui');
const dashboard = resolve(process.argv[2] ?? resolve(root, '../Aleph/dashboard'), 'packages/aleph-ui');
const files = new Set((await Promise.all([desktop, dashboard].map(
  dir => readdir(dir, { recursive: true }),
))).flat());
const text = async path => (await readFile(path, 'utf8')).replaceAll('\r\n', '\n');
for (const name of files) {
  if (!/\.(tsx?|css)$/.test(name)) continue;
  const [left, right] = await Promise.all([desktop, dashboard].map(dir => text(resolve(dir, name))));
  if (left !== right) throw Error(`Shared UI differs: ${name}`);
}
const source = await text(resolve(root, 'apps/desktop/src/lib/theme/themes.ts'));
const options = await text(resolve(desktop, 'theme.ts'));
const tokens = await text(resolve(desktop, 'themes.css'));
const rows = [...source.matchAll(/id: '([^']+)', label: '([^']+)', mode: '(light|dark)'/g)];
if (!rows.length || rows.length !== options.match(/label: "/g)?.length) throw Error('Theme count differs');
for (const [, id, label, mode] of rows) {
  if (!options.includes(`id: "${id}", label: "${label}", dark: ${mode === 'dark'}`) ||
      !tokens.includes(`html[data-aleph-theme="${id}"]`)) throw Error(`Theme mismatch: ${id}`);
}
console.log(`Shared UI matches across both checkouts (${rows.length} themes).`);
