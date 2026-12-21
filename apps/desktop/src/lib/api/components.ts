import { invoke } from '../transport';
import { globalEventBus } from '../agent/stream/event-bus';
import { injectComponentInspector } from './componentInspector';
import { buildTsxPreviewHtml, hashComponentFiles } from './tsxPreview';

/** An agent-designed component under `<project>/.haru/components/<id>/`. */
export interface ComponentInfo {
  id: string;
  name: string;
  description: string;
  updated_at: number;
  file_count: number;
}

export interface ComponentFile {
  path: string;
  content: string;
}

export interface Component {
  info: ComponentInfo;
  files: ComponentFile[];
}

/* -------------------------------------------------------------------------- */
/* Shared catalogue/read cache                                                */
/* -------------------------------------------------------------------------- */
//
// The Prototype workspace, the Canvas dock and inline component diagrams all
// ask the same question about the same project at the same time: mounting one
// Prototype tab used to walk every component folder twice and read the selected
// component's files twice. One in-flight promise per key plus a short-lived
// result cache makes those calls share one backend read. `component.saved` /
// `component.deleted` invalidate it, so a cache hit never outlives the change
// it would otherwise hide.

const LIST_CACHE_LIMIT = 8;
const READ_CACHE_LIMIT = 12;
const LIST_CACHE_MAX_AGE_MS = 2_000;
/** A read is content, not a live view: it may be stale after this without an event. */
const READ_CACHE_MAX_AGE_MS = 30_000;

const listCache = new Map<string, { at: number; data: ComponentInfo[] }>();
const listInFlight = new Map<string, Promise<ComponentInfo[]>>();
const readCache = new Map<string, { at: number; data: Component }>();
const readInFlight = new Map<string, Promise<Component>>();
let invalidationUnsubscribes: Array<() => void> | null = null;

function touch<K, V>(cache: Map<K, V>, key: K, value: V, limit: number): V {
  cache.delete(key);
  cache.set(key, value);
  while (cache.size > limit) {
    const oldest = cache.keys().next().value;
    if (oldest === undefined) break;
    cache.delete(oldest);
  }
  return value;
}

function installInvalidation(): void {
  if (invalidationUnsubscribes) return;
  const onChanged = (payload?: { id?: string }) => {
    const id = payload && typeof payload === 'object' ? payload.id : undefined;
    listCache.clear();
    if (typeof id === 'string' && id) {
      for (const key of [...readCache.keys()]) {
        if (key.endsWith(`:${id}`)) readCache.delete(key);
      }
    } else {
      readCache.clear();
    }
  };
  invalidationUnsubscribes = [
    globalEventBus.on('component.saved', onChanged),
    globalEventBus.on('component.deleted', onChanged),
  ];
}

/** Drop one project's (or every) cached read after an explicit reload. */
export function invalidateComponentRead(dir: string, id?: string): void {
  if (id) {
    readCache.delete(`${dir}:${id}`);
    return;
  }
  for (const key of [...readCache.keys()]) {
    if (key.startsWith(`${dir}:`)) readCache.delete(key);
  }
}

/** Drop the cached catalogue (all projects when `dir` is omitted). */
export function invalidateComponentList(dir?: string): void {
  if (dir) listCache.delete(dir);
  else listCache.clear();
}

/** Reset every shared cache and its event subscription (tests/teardown). */
export function resetComponentApiCaches(): void {
  listCache.clear();
  listInFlight.clear();
  readCache.clear();
  readInFlight.clear();
  documentCache.clear();
  documentMetrics.hits = 0;
  documentMetrics.misses = 0;
  documentMetrics.syncBuilds = 0;
  documentMetrics.asyncBuilds = 0;
  documentMetrics.asyncFallbacks = 0;
  for (const off of invalidationUnsubscribes ?? []) off();
  invalidationUnsubscribes = null;
}

export function componentList(dir: string): Promise<ComponentInfo[]> {
  installInvalidation();
  const cached = listCache.get(dir);
  if (cached && Date.now() - cached.at < LIST_CACHE_MAX_AGE_MS) {
    return Promise.resolve(touch(listCache, dir, cached, LIST_CACHE_LIMIT).data);
  }
  const inFlight = listInFlight.get(dir);
  if (inFlight) return inFlight;
  const run = invoke<ComponentInfo[]>('component_list', { dir })
    .then((data) => {
      const list = Array.isArray(data) ? data : [];
      touch(listCache, dir, { at: Date.now(), data: list }, LIST_CACHE_LIMIT);
      return list;
    })
    .finally(() => {
      if (listInFlight.get(dir) === run) listInFlight.delete(dir);
    });
  listInFlight.set(dir, run);
  return run;
}

export function componentRead(dir: string, id: string): Promise<Component> {
  installInvalidation();
  const key = `${dir}:${id}`;
  const cached = readCache.get(key);
  if (cached && Date.now() - cached.at < READ_CACHE_MAX_AGE_MS) {
    return Promise.resolve(touch(readCache, key, cached, READ_CACHE_LIMIT).data);
  }
  const inFlight = readInFlight.get(key);
  if (inFlight) return inFlight;
  const run = invoke<Component>('component_read', { dir, id })
    .then((component) =>
      touch(readCache, key, { at: Date.now(), data: component }, READ_CACHE_LIMIT).data,
    )
    .finally(() => {
      if (readInFlight.get(key) === run) readInFlight.delete(key);
    });
  readInFlight.set(key, run);
  return run;
}

export function componentPreviewDocument(html: string): Promise<string> {
  return invoke<string>('component_preview_document', { html });
}

export function componentDelete(dir: string, id: string): Promise<void> {
  return invoke<void>('component_delete', { dir, id });
}

/* -------------------------------------------------------------------------- */
/* Preview document assembly                                                 */
/* -------------------------------------------------------------------------- */

/**
 * Inline local CSS/JS files into the entry HTML document, or compile standalone
 * React TSX/JSX components under `.haru/components/<id>/`, so the Canvas can
 * preview multi-file components safely inside a sandboxed frame.
 *
 * Pure and content-addressed: the same files + options return the same string
 * from a small bounded cache instead of re-running the inliner/compiler.
 */
const DOCUMENT_CACHE_LIMIT = 16;

interface CachedDocument {
  files: ComponentFile[];
  theme: 'dark' | 'light';
  inspector: boolean;
  html: string;
}

const documentCache = new Map<string, CachedDocument>();
const documentMetrics = { hits: 0, misses: 0, syncBuilds: 0, asyncBuilds: 0, asyncFallbacks: 0 };

/** Cache/build counters for perf regression tests and diagnostics. */
export function getComponentDocumentCacheStats(): typeof documentMetrics {
  return { ...documentMetrics };
}

function sameFiles(a: readonly ComponentFile[], b: readonly ComponentFile[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i].path !== b[i].path || a[i].content !== b[i].content) return false;
  }
  return true;
}

function documentKey(
  files: readonly ComponentFile[],
  theme: 'dark' | 'light',
  inspector: boolean,
): string {
  return `${hashComponentFiles(files, `${theme}:${inspector}`)}:${files.length}`;
}

function readDocumentCache(
  key: string,
  files: readonly ComponentFile[],
  theme: 'dark' | 'light',
  inspector: boolean,
): string | undefined {
  const hit = documentCache.get(key);
  if (!hit || hit.theme !== theme || hit.inspector !== inspector || !sameFiles(hit.files, files)) {
    return undefined;
  }
  // Refresh recency (Map order is the eviction order).
  documentCache.delete(key);
  documentCache.set(key, hit);
  return hit.html;
}

function writeDocumentCache(
  key: string,
  files: readonly ComponentFile[],
  theme: 'dark' | 'light',
  inspector: boolean,
  html: string,
): void {
  documentCache.set(key, {
    files: files.map((file) => ({ path: file.path, content: file.content })),
    theme,
    inspector,
    html,
  });
  while (documentCache.size > DOCUMENT_CACHE_LIMIT) {
    const oldest = documentCache.keys().next().value;
    if (oldest === undefined) break;
    documentCache.delete(oldest);
  }
}

export function buildComponentDocument(
  files: ComponentFile[],
  options: { theme?: 'dark' | 'light'; inspector?: boolean } = {},
): string {
  const theme = options.theme ?? 'dark';
  const inspector = options.inspector !== false;
  const key = documentKey(files, theme, inspector);
  const hit = readDocumentCache(key, files, theme, inspector);
  if (hit !== undefined) {
    documentMetrics.hits += 1;
    return hit;
  }
  documentMetrics.misses += 1;
  documentMetrics.syncBuilds += 1;

  const html = buildComponentDocumentUncached(files, options);
  writeDocumentCache(key, files, theme, inspector, html);
  return html;
}

/**
 * Async twin of {@link buildComponentDocument}. HTML/CSS/JS entries are cheap
 * string work and stay synchronous; a TSX/JSX entry is compiled on the shared
 * worker so a large source cannot block the frame that selected it.
 * `signal` aborts a stale request (a selection that has already moved on).
 */
export async function buildComponentDocumentAsync(
  files: ComponentFile[],
  options: { theme?: 'dark' | 'light'; inspector?: boolean; signal?: AbortSignal } = {},
): Promise<string> {
  const theme = options.theme ?? 'dark';
  const inspector = options.inspector !== false;
  const key = documentKey(files, theme, inspector);
  const hit = readDocumentCache(key, files, theme, inspector);
  if (hit !== undefined) {
    documentMetrics.hits += 1;
    return hit;
  }
  documentMetrics.misses += 1;
  documentMetrics.asyncBuilds += 1;

  const hasHtmlEntry = files.some((file) => /\.(?:html|htm)$/i.test(file.path));
  let html: string;
  if (hasHtmlEntry) {
    html = buildComponentDocumentUncached(files, options);
  } else {
    const tsxHtml = await buildTsxPreviewHtmlAsync(files, { theme, signal: options.signal });
    if (options.signal?.aborted) return '';
    html = !tsxHtml ? '' : inspector ? injectComponentInspector(tsxHtml) : tsxHtml;
  }
  if (!options.signal?.aborted) writeDocumentCache(key, files, theme, inspector, html);
  return html;
}

function buildComponentDocumentUncached(
  files: ComponentFile[],
  options: { theme?: 'dark' | 'light'; inspector?: boolean } = {},
): string {
  const byPath = new Map(files.map((file) => [file.path.replace(/\\/g, '/'), file.content]));
  const entryPath =
    (byPath.has('index.html') ? 'index.html' : null) ??
    files.find((f) => /\.(?:html|htm)$/i.test(f.path))?.path.replace(/\\/g, '/') ??
    null;

  if (!entryPath) {
    const tsxHtml = buildTsxPreviewHtml(files, options);
    return options.inspector === false ? tsxHtml : injectComponentInspector(tsxHtml);
  }

  const entry = byPath.get(entryPath);
  if (!entry) return '';
  let html = entry;
  const used = new Set<string>([entryPath]);

  const resolve = (href: string): string | null => {
    const clean = href.replace(/^\.\//, '').replace(/\\/g, '/');
    if (!clean || /^(https?:|data:|blob:|mailto:|tel:|#)/i.test(clean)) return null;
    return byPath.has(clean) ? clean : null;
  };

  html = html.replace(
    /<link\b[^>]*href=["']([^"']+)["'][^>]*>/gi,
    (match, href: string) => {
      if (!/\.css(?:[?#].*)?$/i.test(href)) return match;
      const path = resolve(href);
      if (!path) return match;
      used.add(path);
      return `<style data-component-file="${path}">\n${byPath.get(path) ?? ''}\n</style>`;
    },
  );

  html = html.replace(
    /<script\b[^>]*\bsrc=["']([^"']+)["'][^>]*>\s*<\/script>/gi,
    (match, src: string) => {
      const path = resolve(src);
      if (!path) return match;
      used.add(path);
      const script = (byPath.get(path) ?? '').replace(/<\/script>/gi, '<\\/script>');
      return `<script data-component-file="${path}">\n${script}\n</script>`;
    },
  );

  const extraStyles = files
    .filter((file) => file.path.endsWith('.css') && !used.has(file.path))
    .map((file) => `<style data-component-file="${file.path}">\n${file.content}\n</style>`)
    .join('\n');
  const extraScripts = files
    .filter((file) => file.path.endsWith('.js') && !used.has(file.path))
    .map(
      (file) =>
        `<script data-component-file="${file.path}">\n${file.content.replace(/<\/script>/gi, '<\\/script>')}\n</script>`,
    )
    .join('\n');

  if (extraStyles) {
    html = /<\/head>/i.test(html)
      ? html.replace(/<\/head>/i, `${extraStyles}\n</head>`)
      : `${extraStyles}\n${html}`;
  }
  if (extraScripts) {
    html = /<\/body>/i.test(html)
      ? html.replace(/<\/body>/i, `${extraScripts}\n</body>`)
      : `${html}\n${extraScripts}`;
  }
  return options.inspector === false ? html : injectComponentInspector(html);
}

/* -------------------------------------------------------------------------- */
/* Off-thread TSX compilation                                                */
/* -------------------------------------------------------------------------- */
//
// Compiling a large `.tsx` entry is the one synchronous stretch that can block
// a frame (the scanner walks the whole source). The canvas builds documents
// through `buildComponentDocumentAsync`, so a module worker does the scan and
// the main thread only injects the inspector around the result.
//
// Environments without `Worker` (jsdom tests, older webviews) fall back to a
// macrotask so the current render still commits first. The fallback is honest
// about what it is: it does not claim the work left the main thread.

interface PreviewWorkerRequest {
  id: number;
  files: ComponentFile[];
  theme: 'dark' | 'light';
}

interface PreviewWorkerReply {
  id: number;
  html?: string;
  error?: string;
}

let previewWorker: Worker | null | undefined;
let previewWorkerSeq = 0;
const previewWorkerPending = new Map<
  number,
  { resolve: (html: string) => void; reject: (cause: Error) => void }
>();

function rejectPendingWorkers(message: string): void {
  for (const entry of previewWorkerPending.values()) entry.reject(new Error(message));
  previewWorkerPending.clear();
}

function getPreviewWorker(): Worker | null {
  if (previewWorker !== undefined) return previewWorker;
  if (typeof Worker === 'undefined' || typeof URL === 'undefined') {
    previewWorker = null;
    return null;
  }
  try {
    const worker = new Worker(new URL('./tsxPreview.worker.ts', import.meta.url), {
      type: 'module',
      name: 'haru-tsx-preview',
    });
    worker.onmessage = (event: MessageEvent<PreviewWorkerReply>) => {
      const reply = event.data;
      if (!reply || typeof reply.id !== 'number') return;
      const entry = previewWorkerPending.get(reply.id);
      if (!entry) return;
      previewWorkerPending.delete(reply.id);
      if (reply.error) entry.reject(new Error(reply.error));
      else entry.resolve(reply.html ?? '');
    };
    worker.onerror = (event) => {
      rejectPendingWorkers(event.message || 'The preview worker failed.');
      worker.terminate();
      if (previewWorker === worker) previewWorker = null;
    };
    previewWorker = worker;
  } catch {
    previewWorker = null;
  }
  return previewWorker;
}

/** Compile a TSX/JSX preview document without blocking the current render. */
export function buildTsxPreviewHtmlAsync(
  files: ComponentFile[],
  opts: { theme?: 'dark' | 'light'; signal?: AbortSignal } = {},
): Promise<string> {
  if (opts.signal?.aborted) return Promise.resolve('');
  const theme = opts.theme ?? 'dark';
  const worker = getPreviewWorker();

  if (!worker) {
    documentMetrics.asyncFallbacks += 1;
    return new Promise((resolve) => {
      const run = () => resolve(opts.signal?.aborted ? '' : buildTsxPreviewHtml(files, { theme }));
      if (typeof requestIdleCallback === 'function') {
        requestIdleCallback(run, { timeout: 250 });
      } else {
        setTimeout(run, 0);
      }
    });
  }

  const id = ++previewWorkerSeq;
  return new Promise<string>((resolve, reject) => {
    const abort = () => {
      if (!previewWorkerPending.delete(id)) return;
      resolve('');
    };
    opts.signal?.addEventListener('abort', abort, { once: true });
    previewWorkerPending.set(id, {
      resolve: (html) => {
        opts.signal?.removeEventListener('abort', abort);
        resolve(html);
      },
      reject: (cause) => {
        opts.signal?.removeEventListener('abort', abort);
        reject(cause);
      },
    });
    const request: PreviewWorkerRequest = {
      id,
      files: files.map((file) => ({ path: file.path, content: file.content })),
      theme,
    };
    worker.postMessage(request);
  });
}

/** Terminate the shared compile worker (tests, window teardown). */
export function resetTsxPreviewWorker(): void {
  if (previewWorker) previewWorker.terminate();
  previewWorker = undefined;
  rejectPendingWorkers('The preview worker was reset.');
  previewWorkerSeq = 0;
}
