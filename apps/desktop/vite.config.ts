/// <reference types="vitest/config" />
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";

const r = (p: string) => fileURLToPath(new URL(p, import.meta.url));

/**
 * monaco-vim 0.4.4 was built against monaco < 0.56 and imports the deep path
 * `monaco-editor/esm/vs/editor/editor.api`. monaco 0.56's exports map prepends
 * `./esm/vs/` to every subpath, so that request becomes the doubled
 * `esm/vs/esm/vs/...` and neither Vite's dependency optimizer nor Rollup can
 * resolve it.
 *
 * Serving the package's own ESM entry and rewriting the public-API import to
 * `monaco-editor` keeps the Vim adapter on the same Monaco module instance as
 * the app. The one internal command it needs (`ShiftCommand`) is resolved to
 * its real file. This runs at module load time, so the optimizer never parses
 * the broken specifier (the dep is excluded in `optimizeDeps`).
 */
function monacoVimCompat(): Plugin {
  const VIM = '\0haru:monaco-vim';
  const SHIFT = 'monaco-editor/esm/vs/editor/common/commands/shiftCommand';
  return {
    name: 'haru-monaco-vim-compat',
    enforce: 'pre',
    resolveId(id) {
      if (id === 'monaco-vim') return VIM;
      if (id === SHIFT) return r('./node_modules/monaco-editor/esm/vs/editor/common/commands/shiftCommand.js');
      return null;
    },
    async load(id) {
      if (id !== VIM) return null;
      const code = await readFile(r('./node_modules/monaco-vim/dist/index.mjs'), 'utf8');
      return code.replace(
        'from "monaco-editor/esm/vs/editor/editor.api"',
        'from "monaco-editor"',
      );
    },
  };
}

// @ts-expect-error process is a nodejs global
const host = process.env.TAURI_DEV_HOST;

// https://vite.dev/config/
export default defineConfig(async ({ mode }) => {
  // ADE-only release build (`vite build --mode ade`): ships the Agent Desktop
  // Experience (agent.html) and the Crew window (crew.html) without the IDE
  // entry, Monaco editor or VANTA viewer, into `dist-ade/`.
  const adeOnly = mode === 'ade';
  return {
  plugins: [monacoVimCompat(), react(), tailwindcss()],

  // `@tauri-apps/api/core` is aliased to the transport seam, so all 68
  // importing files dispatch through `HaruTransport` without a single call-site
  // edit - and the 30 test files that `vi.mock('@tauri-apps/api/core', ...)`
  // keep intercepting every call, because Vitest resolves the mock path
  // through this alias too. Exact-match RegExp, not a string prefix, so the
  // sibling specifiers (`/event`, `/window`, `/webview`) are untouched.
  resolve: {
    dedupe: ['react', 'react-dom', 'react-markdown', 'remark-gfm', 'rehype-raw', 'rehype-sanitize'],
    alias: [
      { find: /^@aleph\/ui\/PrMarkdown$/, replacement: r("../../packages/aleph-ui/PrMarkdown.tsx") },
      { find: /^@tauri-apps\/api\/core$/, replacement: r("./src/lib/transport/shim-core.ts") },
      { find: /^@aleph\/ui$/, replacement: r("../../packages/aleph-ui/index.ts") },
    ],
  },

  test: {
    globals: true,
    environment: 'jsdom',
    setupFiles: ['./src/test/setup.ts'],
    css: true,
    exclude: ['e2e/**', 'node_modules/**'],
    // Vitest 4 removed `test.poolOptions`; these are the supported top-level
    // equivalents (previously singleFork:false / maxForks:4). Forks + a capped
    // worker count stop the "Timeout waiting for worker to respond" cascade
    // that the default pool hits under CPU contention, which Vitest reports as
    // a bogus whole-suite failure.
    pool: 'forks',
    fileParallelism: true,
    maxWorkers: 4,
    testTimeout: 20000,
  },

  // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
  // Vite's dependency scanner runs esbuild WITHOUT its own plugins, so the
  // `?worker&url` suffix on the five Monaco worker shims is never applied and
  // the scan fails with "No matching export ... for import default" for each -
  // which aborts the dev server on the first page request, long after it printed
  // "ready". The release build is unaffected because Rollup applies the
  // transform. `exclude` does not help: the scan reaches the shims by following
  // `monacoSetup.ts`, not by the bare package specifier.
  optimizeDeps: {
    // `monaco-vim` is served by the compatibility plugin above. Excluding it
    // here stops the scanner from selecting the package's browser UMD entry
    // (whose CommonJS `require` is the broken deep path we rewrite at load).
    exclude: ['monaco-vim'],
    esbuildOptions: {
      // Tell the scanner that a `?worker` / `?worker&url` import resolves to a
      // string URL rather than a module namespace, so it stops demanding the
      // `default` export that only Vite's own (absent) worker plugin would
      // synthesise. The real transform still applies to the served module -
      // this only affects the pre-bundling scan.
      plugins: [
        {
          name: 'haru-worker-url',
          setup(build: {
            onResolve: (
              options: { filter: RegExp },
              callback: (args: { path: string; importer: string }) => unknown,
            ) => void;
            onLoad: (
              options: { filter: RegExp; namespace: string },
              callback: (args: { path: string }) => void,
            ) => void;
          }) {
            const NS = 'haru-worker-url';
            // Route the query into a namespace of our own...
            build.onResolve({ filter: /\?worker(&url)?$/ }, (args) => ({
              path: args.path.split('?')[0],
              namespace: NS,
            }));
            // ...and give that namespace a string default, which is what
            // `?worker&url` means: a URL, not a module namespace.
            build.onLoad({ filter: /.*/, namespace: NS }, (args) => ({
              contents: `export default ${JSON.stringify(args.path)};`,
              loader: 'js',
            }));
          },
        },
        {
          // Same monaco-vim deep-path problem as `resolve.alias`, but the
          // dependency scanner runs esbuild directly and only sees the alias
          // after resolution. Rewrite the specifier to the real file here too.
          name: 'haru-monaco-deep-imports',
          setup(build: {
            onResolve: (
              options: { filter: RegExp },
              callback: (args: { path: string }) => unknown,
            ) => void;
          }) {
            build.onResolve({ filter: /^monaco-editor\/esm\/vs\// }, (args) => {
              const rel = args.path.replace(/^monaco-editor\//, '');
              return { path: r(`./node_modules/${rel.endsWith('.js') ? rel : `${rel}.js`}`) };
            });
          },
        },
      ],
    },
  },
  //
  // 1. prevent Vite from obscuring rust errors
  clearScreen: false,
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    fs: {
      // Shared aleph-ui package lives at the repository root packages/.
      allow: [r("../../")],
    },
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // 3. tell Vite to ignore watching `src-tauri`
      ignored: ["**/src-tauri/**"],
    },
  },

  // Code splitting to keep chunks under 500 kB
  build: {
    outDir: adeOnly ? 'dist-ade' : 'dist',
    emptyOutDir: true,
    rollupOptions: {
      // Multi-page app: main IDE window + standalone agentic window + the
      // standalone VANTA inspector. Each entry is a separate window in
      // `tauri.conf.json` / `windowAgent.ts`-style creation, and each mounts its
      // own root into its own HTML document.
      // ADE-only builds drop the IDE (index.html), Monaco and the VANTA viewer.
      input: adeOnly
        ? {
            agent: r("./agent.html"),
            crew: r("./crew.html"),
          }
        : {
            main: r("./index.html"),
            agent: r("./agent.html"),
            crew: r("./crew.html"),
            vantaViewer: r("./vanta-viewer.html"),
          },
      output: {
        // Function form of the original object-form manualChunks (same chunk
        // names, same packages). Required for the MPA setup: with the object
        // form Vite's dynamic-import preload helper gets stranded inside the
        // first-listed heavy chunk (vendor-monaco), making the agent entry
        // download all of Monaco for a ~500-byte helper.
        manualChunks(id: string) {
          // Vite's dynamic-import preload helper must NOT be merged into a
          // heavy vendor chunk — otherwise every entry statically imports
          // that chunk just for this ~1 KB helper.
          if (id.includes('vite/preload-helper')) return 'preload-helper';

          // Application modules that the IDE graph and a lazy Settings tab both
          // import must not be placed in an HTML entry chunk. `main-*.js` calls
          // `createRoot(#root)` at module scope; agent.html only has
          // `#agent-root`, so loading that entry from the ADE throws React #299.
          //
          // Rollup puts such modules in the entry chunk because an entry is
          // always loaded, which looks like a free home for shared code. Only
          // these few modules are shared today (checked by
          // `scripts/check-haru-chunk-graph.mjs`, which fails the build if the
          // set ever grows). Keep this list narrow — grouping whole directories
          // merges unrelated modules and drags Monaco/CodeMirror into the ADE
          // boot through a single `lib/editor` import.
          if (id.includes('/src/')) {
            const sourcePath = id.slice(id.indexOf('/src/') + '/src/'.length);

            // ADE-only builds have one always-loaded entry (agent.html), so
            // Rollup hoists every module shared between the agent entry and a
            // lazy chunk (Settings tabs, mermaid diagrams, SCM views, ...) into
            // the entry chunk itself. Those lazy chunks then import
            // `agent-*.js`, whose module scope calls createRoot(#agent-root) -
            // the React #299 crash `scripts/check-haru-chunk-graph.mjs` exists
            // to prevent. In the full build these same modules are shared
            // between the IDE and agent entries, so Rollup already keeps them
            // in ordinary chunks (harness-bridge, scmStore, memory, ...); only
            // the ADE flavor needs this explicit home.
            if (
              adeOnly
              && (
                sourcePath === 'lib/agent/stream/harness-bridge.ts'
                || sourcePath === 'store/runtimeEventStore.ts'
                || sourcePath === 'components/agents/shared/AgentRunViews.tsx'
                || sourcePath === 'auth/AlephAuthGate.tsx'
                || sourcePath === 'components/ArtifactMarkdown.tsx'
                || sourcePath === 'packages/markdown/MarkdownRenderer.tsx'
                || sourcePath === 'lib/editor/agentDecorations.ts'
                || sourcePath === 'lib/editor/syntaxPalette.ts'
                || sourcePath === 'lib/lsp/autoInstallPolicy.ts'
                || sourcePath === 'lib/api/bugHunter.ts'
                || sourcePath === 'lib/completionAlerts.ts'
                || sourcePath === 'agent-window/canvas/homeBackground.ts'
                || sourcePath === 'lib/git/lanes.ts'
                || sourcePath === 'lib/api/memory.ts'
                || sourcePath === 'lib/api/mcp.ts'
                || sourcePath === 'components/settings/ProviderAccountCard.tsx'
                || sourcePath === 'agent-window/scm/scmStore.ts'
                || sourcePath === 'lib/api/tasks.ts'
                || sourcePath === 'lib/api/vanta.ts'
                || sourcePath === 'agent-window/inbox/inboxModel.ts'
                || sourcePath === 'lib/api/remoteServers.ts'
                || sourcePath === 'lib/crashRecovery.ts'
                || sourcePath === 'packages/agent-ui/approval/ToolApproval.tsx'
                || sourcePath === 'agent-window/cloud/cloudUnread.ts'
                || sourcePath === 'agent-window/SurfaceHost.tsx'
              )
            ) {
              return 'haru-ade-shared';
            }

            if (
              sourcePath === 'lib/api/indexer.ts'
              || sourcePath === 'lib/builtinTools.ts'
              || sourcePath === 'lib/extensions/api.ts'
              || sourcePath === 'lib/lsp/agentSetup.ts'
            ) {
              return 'haru-settings-shared';
            }

            // Settings tabs are lazy chunks in BOTH windows. Modules they
            // share with the IDE entry are hoisted into `main-*.js` (always
            // loaded), so the tab would import the IDE entry - forbidden by
            // `scripts/check-haru-chunk-graph.mjs`. Keep exactly these shared
            // modules in their own small chunk instead of grouping packages.
            if (
              sourcePath === 'lib/fonts/index.ts'
              || sourcePath === 'lib/theme/library.ts'
              || sourcePath === 'lib/theme/schema.ts'
              || sourcePath === 'packages/ui/patterns/ThemeSwatches.tsx'
              || sourcePath === 'packages/commands/keyboard.tsx'
              || sourcePath === 'packages/commands/shortcuts.ts'
            ) {
              return 'haru-settings-tab-shared';
            }

            // The ADE entry and the lazily loaded IDE conversation view share
            // these runtime modules. Rollup otherwise hoists them into the
            // agent entry (always loaded), and the IDE chunk then imports
            // `agent-*.js`, whose module scope calls createRoot(#agent-root).
            // Keep them in a normal chunk so both surfaces can import them
            // without pulling an HTML entry.
            if (
              sourcePath === 'agent-window/evo/api.ts'
              || sourcePath === 'agent-window/evo/evoStore.ts'
              || sourcePath === 'agent-window/evo/scope.ts'
            ) {
              return 'haru-evo-shared';
            }

            // Crew rooms are imported statically by the agent Canvas (entry
            // graph) and by the lazy BotsWorkspace chunk. Keep the room module
            // family out of the HTML entry so the lazy Crew chunk never has to
            // import `agent-*.js`.
            if (sourcePath.startsWith('packages/aleph-crew-room/')) {
              return 'haru-crew-room-shared';
            }

            if (
              sourcePath === 'agent-window/agentStore.ts'
              || sourcePath === 'agent-window/prefs.ts'
              || sourcePath === 'agent-window/threadSelectionBridge.ts'
              || sourcePath === 'agent-window/conversations/useConversations.ts'
              || sourcePath === 'agent-window/canvas/threadCache.ts'
              || sourcePath === 'lib/agent/thread/threadSelection.ts'
              || sourcePath === 'agent-window/composer/ComposerShell.tsx'
              || sourcePath === 'agent-window/composer/contextBriefing.ts'
              || sourcePath === 'agent-window/composer/markdownList.ts'
              || sourcePath === 'agent-window/composer/quotes.ts'
              || sourcePath === 'agent-window/composer/slashShortcut.ts'
              || sourcePath === 'agent-window/canvas/attachmentDisplay.ts'
              || sourcePath === 'components/ai-elements/attachments.tsx'
              || sourcePath === 'packages/agent-ui/composer/ThinkingPicker.tsx'
              || sourcePath === 'components/ui/ContextMenu.tsx'
              || sourcePath === 'components/ui/toast.tsx'
              || sourcePath === 'lib/api/goals.ts'
              || sourcePath === 'lib/api/markers.ts'
              || sourcePath === 'lib/api/worktree.ts'
              || sourcePath === 'lib/windowBounds.ts'
              || sourcePath === 'agent-window/cloud/cloudUnread.ts'
              || sourcePath === 'agent-window/inbox/inboxModel.ts'
            ) {
              return 'haru-surface-shared';
            }
          }

          if (!id.includes('/node_modules/')) return undefined;
          const vendorPkgs: Record<string, string[]> = {
            // Split xterm (terminal emulator) into its own chunk
            'vendor-xterm': ['xterm', 'xterm-addon-fit', 'xterm-addon-webgl', 'xterm-addon-search', 'xterm-addon-serialize', 'xterm-addon-web-links'],
            // Split React core
            'vendor-react': ['react', 'react-dom'],
            // Split icons library
            'vendor-icons': ['@phosphor-icons/react', '@hugeicons/react', '@hugeicons/core-free-icons'],
            // Split animation. `framer-motion` is imported by both entries and
            // by lazy Settings tabs; without an explicit home its shared
            // modules (MotionConfig) land in `main`, which the tabs then import.
            'vendor-motion': ['framer-motion', 'motion-dom', 'motion-utils'],
            // Split Tauri APIs
            'vendor-tauri': ['@tauri-apps/api', '@tauri-apps/plugin-opener'],
            // Split state management
            'vendor-zustand': ['zustand'],
            // Split Monaco editor
            'vendor-monaco': ['monaco-editor'],
            // Chat code highlighting. Without an explicit home for these, Rollup
            // treats them as shared modules, keeps them in a common chunk, and
            // hoistTransitiveImports then makes every lazily-loaded language
            // chunk statically import `main` — dragging Monaco and its 162 kB
            // stylesheet into each of the 9 `@codemirror/lang-*` entries. It also
            // puts a real stylesheet in each entry's __vite__mapDeps, so a CSS
            // preload failure makes __vitePreload throw before the language's
            // own import() ever runs.
            'vendor-codemirror': [
              '@codemirror/language',
              '@codemirror/state',
              '@codemirror/view',
              '@lezer/highlight',
              '@lezer/common',
              '@lezer/lr',
              'w3c-keyname',
              'crelt',
            ],
          };
          for (const [chunk, pkgs] of Object.entries(vendorPkgs)) {
            for (const pkg of pkgs) {
              const marker = `/node_modules/${pkg}`;
              const at = id.indexOf(marker);
              if (at !== -1) {
                const rest = id.slice(at + marker.length);
                if (rest === '' || rest.startsWith('/') || rest.startsWith('?')) return chunk;
              }
            }
          }
          return undefined;
        },
      },
    },
    // Raise the warning limit slightly for the app chunk itself
    chunkSizeWarningLimit: 600,
  },
  };
});
