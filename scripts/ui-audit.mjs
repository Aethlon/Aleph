#!/usr/bin/env node
/**
 * UI token audit.
 *
 * The style guide forbids hardcoded colours outside the theme files. The tree
 * already has a large historical backlog, so this is a ratchet rather than a
 * clean-slate gate: `--update` records the current count per file, and every
 * later run fails if a file grows or a new file introduces literals.
 *
 * Allowed by design:
 *  - packages/ui/tokens, styles/syntax.css: the theme contract itself
 *  - lib/theme/themes.ts + schema.ts: theme definitions
 *  - components/panels/MaterialIcons.tsx: brand file-icon fills
 *  - components/MermaidDiagram.tsx: Mermaid's own palette bridge
 *  - any __tests__ / *.test.* file
 */
import { readFileSync, writeFileSync, readdirSync, statSync, existsSync } from 'node:fs';
import { join, relative, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = join(fileURLToPath(new URL('.', import.meta.url)), '..', 'apps', 'desktop', 'src');
const BASELINE = join(fileURLToPath(new URL('.', import.meta.url)), 'ui-audit.baseline.json');

const ALLOW = [
  /packages[\\/]ui[\\/]tokens[\\/]/,
  /styles[\\/]syntax\.css$/,
  /lib[\\/]theme[\\/]themes\.ts$/,
  /lib[\\/]theme[\\/]schema\.ts$/,
  /components[\\/]panels[\\/]MaterialIcons\.tsx$/,
  /components[\\/]MermaidDiagram\.tsx$/,
  /__tests__[\\/]/,
  /\.test\./,
];

const LITERAL = /#(?:[0-9a-fA-F]{3,8})\b|rgba?\(/g;

function walk(dir, out = []) {
  for (const name of readdirSync(dir)) {
    const full = join(dir, name);
    const st = statSync(full);
    if (st.isDirectory()) walk(full, out);
    else if (/\.(ts|tsx|css)$/.test(name)) out.push(full);
  }
  return out;
}

function count(file) {
  const text = readFileSync(file, 'utf8');
  return (text.match(LITERAL) ?? []).length;
}

const files = walk(ROOT)
  .filter((f) => !ALLOW.some((re) => re.test(f)))
  .map((f) => ({ file: relative(ROOT, f).split(sep).join('/'), count: count(f) }))
  .filter((r) => r.count > 0)
  .sort((a, b) => b.count - a.count);

const total = files.reduce((n, r) => n + r.count, 0);
const update = process.argv.includes('--update');

// ── Focused check: the shared design system must be token-only ─────────────
// The ratchet above tolerates the historical backlog elsewhere; these two
// directories are held to zero literals because they are the layer everything
// else copies from. `packages/ui/tokens` stays the one allowed theme source.
const STRICT_DIRS = [
  join(ROOT, 'components', 'ui'),
  join(ROOT, 'packages', 'ui'),
  join(ROOT, 'design-system'),
];
const STRICT_ALLOW = [/packages[\\/]ui[\\/]tokens[\\/]/];

const strictViolations = [];
for (const dir of STRICT_DIRS) {
  if (!existsSync(dir)) continue;
  for (const file of walk(dir)) {
    if (STRICT_ALLOW.some((re) => re.test(file))) continue;
    const n = count(file);
    if (n > 0) {
      strictViolations.push({ file: relative(ROOT, file).split(sep).join('/'), count: n });
    }
  }
}

if (strictViolations.length > 0) {
  console.error('\nui-audit: hardcoded colours in components/ui or design-system:');
  for (const r of strictViolations) console.error(`  ${r.file}: ${r.count}`);
  console.error('  use var(--…) tokens or color-mix(); see docs/UI_STYLE_GUIDE.md §2');
  process.exit(1);
}

// ── Registry + barrel consistency for packages/ui ─────────────────────────
// The registry is the inventory contract: an `exists` row must point at a
// real file, an alias must resolve, and a `missing` row must be documented in
// MISSING.md instead of being an empty stub. The barrels must also export
// every primitive/pattern file so the package has one entry point per layer.
const PACKAGE_UI = join(ROOT, 'packages', 'ui');
const registryChecks = [];
try {
  const registryText = readFileSync(join(PACKAGE_UI, 'registry.ts'), 'utf8');
  const missingDoc = readFileSync(join(PACKAGE_UI, 'MISSING.md'), 'utf8');
  const entries = [];
  for (const line of registryText.split(/\r?\n/)) {
    const match = /^\s*\{\s*name:\s*'([^']+)'.*?file:\s*(null|'([^']+)').*?status:\s*'(exists|alias|missing)'/.exec(line);
    if (!match) continue;
    entries.push({
      name: match[1],
      file: match[3] ?? null,
      status: match[4],
      aliasOf: /aliasOf:\s*'([^']+)'/.exec(line)?.[1] ?? null,
    });
  }
  const names = new Set(entries.map((entry) => entry.name));
  for (const entry of entries) {
    if (entry.status === 'exists') {
      if (!entry.file || !existsSync(join(PACKAGE_UI, entry.file))) {
        registryChecks.push(`${entry.name}: exists but file is missing (${entry.file ?? 'null'})`);
      }
    } else if (entry.status === 'missing') {
      if (entry.file) registryChecks.push(`${entry.name}: missing must not have a file`);
      if (!missingDoc.includes(entry.name)) registryChecks.push(`${entry.name}: missing but not listed in MISSING.md`);
    } else if (entry.status === 'alias') {
      if (!entry.aliasOf || !names.has(entry.aliasOf)) {
        registryChecks.push(`${entry.name}: alias does not resolve (${entry.aliasOf ?? 'none'})`);
      }
    }
  }
  for (const layer of ['primitives', 'patterns']) {
    const barrel = readFileSync(join(PACKAGE_UI, layer, 'index.ts'), 'utf8');
    for (const file of readdirSync(join(PACKAGE_UI, layer))) {
      if (!file.endsWith('.tsx') || file === 'index.tsx') continue;
      const name = file.slice(0, -4);
      if (!barrel.includes(`'./${name}'`)) {
        registryChecks.push(`${layer}/${file}: not exported from ${layer}/index.ts`);
      }
    }
  }
} catch (error) {
  registryChecks.push(`registry check could not run: ${error.message}`);
}

if (registryChecks.length > 0) {
  console.error('\nui-audit: packages/ui registry/barrel violations:');
  for (const row of registryChecks) console.error(`  ${row}`);
  console.error('  see apps/desktop/src/packages/ui/README.md and MISSING.md');
  process.exit(1);
}

if (update) {
  const baseline = Object.fromEntries(files.map((r) => [r.file, r.count]));
  writeFileSync(BASELINE, `${JSON.stringify(baseline, null, 2)}\n`);
  console.log(`ui-audit: baseline written for ${files.length} files (${total} literals)`);
  process.exit(0);
}

const baseline = existsSync(BASELINE)
  ? JSON.parse(readFileSync(BASELINE, 'utf8'))
  : {};

const regressions = [];
for (const row of files) {
  const before = baseline[row.file] ?? 0;
  if (row.count > before) regressions.push({ ...row, before });
}
for (const [file, before] of Object.entries(baseline)) {
  if (!files.some((r) => r.file === file) && before > 0) {
    // File deleted or cleaned up: good. The ratchet only cares about growth.
  }
}

console.log(`ui-audit: ${total} colour literals in ${files.length} files (allowed theme files excluded)`);
for (const row of files.slice(0, 15)) {
  console.log(`  ${String(row.count).padStart(4)}  ${row.file}`);
}
if (regressions.length > 0) {
  console.error('\nui-audit: hardcoded colour regressions:');
  for (const r of regressions) console.error(`  ${r.file}: ${r.before} -> ${r.count}`);
  process.exit(1);
}
console.log('ui-audit: no regressions');
