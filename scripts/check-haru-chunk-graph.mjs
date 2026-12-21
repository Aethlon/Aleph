#!/usr/bin/env node
/**
 * Keep HTML entry chunks out of every lazy chunk's import graph.
 *
 * `main-*.js` calls `createRoot(#root)` at module scope, `agent-*.js` mounts
 * `#agent-root`, and the Vanta and Crew entries mount their own roots. A lazy
 * chunk that pulls the wrong entry executes that bootstrap in another window
 * and throws React #299 ("Target container is not a DOM element").
 *
 * The cause is Rollup's chunk placement, not the lazy chunk: a module shared by
 * an entry and a lazy chunk is hoisted into the entry because the entry is
 * always loaded. `vite.config.ts` assigns shared modules to normal chunks so
 * the lazy chunk imports those instead.
 *
 * This check runs after `vite build` and fails on any regression, naming the
 * offending chunks.
 */
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { isAbsolute, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const DIST_ARG = process.argv[2] ?? 'dist';
const DESKTOP = join(fileURLToPath(new URL('.', import.meta.url)), '..', 'apps', 'desktop');
const ROOT = isAbsolute(DIST_ARG) ? DIST_ARG : join(DESKTOP, DIST_ARG);
const ASSETS = join(ROOT, 'assets');

function moduleEntry(htmlFile) {
  const html = readFileSync(join(ROOT, htmlFile), 'utf8');
  const match = html.match(/<script[^>]*type="module"[^>]*src="([^"]+\.js)"/i);
  if (!match) throw new Error(`${htmlFile} has no module entry script`);
  return match[1].replace(/^\/?assets\//, '');
}

const files = readdirSync(ASSETS).filter((name) => name.endsWith('.js'));
const htmlFiles = ['index.html', 'agent.html', 'crew.html', 'vanta-viewer.html'].filter((name) =>
  existsSync(join(ROOT, name)),
);
const entries = new Map(htmlFiles.map((name) => [name, moduleEntry(name)]));

const ideEntry = entries.get('index.html');
if (ideEntry) {
  if (!ideEntry.startsWith('main-')) {
    throw new Error('index.html does not point at the IDE entry chunk (main-*.js)');
  }
  if (entries.get('agent.html') === ideEntry) {
    throw new Error('agent.html points at the IDE entry');
  }
} else {
  // ADE-only build: no IDE entry; the agent entry must not be main-*.
  if (!entries.get('agent.html')?.startsWith('agent-')) {
    throw new Error('agent.html does not point at the ADE entry chunk (agent-*.js)');
  }
}

// Static imports are emitted as `from"./chunk.js"` or `import"./chunk.js"`.
const staticImports = (file) => {
  const text = readFileSync(join(ASSETS, file), 'utf8');
  return [...text.matchAll(/(?:from|import)\s*"\.\/([^".]+\.js)"/g)].map((match) => match[1]);
};

const isSettingsTab = (file) => /Tab-[^/]*\.js$/.test(file);
const problem = [];

for (const file of files) {
  const imports = staticImports(file);

  // No chunk, including an entry chunk, may pull another HTML entry. The
  // primary agent window mounts both surfaces; an entry import from either
  // side would execute the other bootstrap at the wrong root.
  for (const [html, entry] of entries) {
    if (imports.includes(entry)) problem.push({ file, entry, html });
  }
}

if (problem.length > 0) {
  console.error('chunk-graph: chunks import an entry they must not depend on:');
  for (const { file, entry, html } of problem.sort((a, b) => a.file.localeCompare(b.file))) {
    const marker = isSettingsTab(file) ? ' (Settings tab)' : '';
    console.error(`  ${file}${marker} -> ${entry} (${html})`);
  }
  console.error(
    'Shared application modules must be assigned to a non-entry chunk in apps/desktop/vite.config.ts.',
  );
  process.exit(1);
}

const tabCount = files.filter(isSettingsTab).length;
console.log(
  `chunk-graph: ${files.length} chunks; no chunk imports an HTML entry; ${tabCount} Settings tab chunks import no entry`,
);
