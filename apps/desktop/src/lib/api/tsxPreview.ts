import type { ComponentFile } from './components';

/**
 * Self-contained TypeScript + JSX -> JavaScript compiler and React-hooks micro
 * runtime so `.tsx`/`.jsx` components written in `.haru/components/<id>/`
 * render live inside HARU's sandboxed preview without external CDNs.
 */

const REACT_MICRO_RUNTIME = /* js */ `
const __haruReact = (() => {
  let rootComp = null;
  let rootProps = {};
  let rootContainer = null;
  let states = [];
  let refs = [];
  let effects = [];
  let pendingEffects = [];
  let stateIdx = 0;
  let refIdx = 0;
  let effectIdx = 0;
  const Fragment = Symbol.for('haru.fragment');

  function depsEqual(a, b) {
    if (!a || !b || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
      if (!Object.is(a[i], b[i])) return false;
    }
    return true;
  }

  function useState(initial) {
    const idx = stateIdx++;
    if (!(idx in states)) {
      states[idx] = typeof initial === 'function' ? initial() : initial;
    }
    const setState = (next) => {
      const value = typeof next === 'function' ? next(states[idx]) : next;
      if (!Object.is(value, states[idx])) {
        states[idx] = value;
        scheduleRender();
      }
    };
    return [states[idx], setState];
  }

  function useRef(initial) {
    const idx = refIdx++;
    if (!(idx in refs)) refs[idx] = { current: initial };
    return refs[idx];
  }

  function useEffect(fn, deps) {
    const idx = effectIdx++;
    const prev = effects[idx];
    const changed = !prev || deps === undefined || !depsEqual(prev.deps, deps);
    if (changed) {
      pendingEffects.push({ idx, fn, deps, cleanup: prev?.cleanup });
    }
  }

  function useMemo(fn, deps) {
    const idx = refIdx++;
    const prev = refs[idx];
    if (!prev || !deps || !depsEqual(prev.deps, deps)) {
      const val = fn();
      refs[idx] = { current: val, deps };
      return val;
    }
    return prev.current;
  }

  function useCallback(fn, deps) {
    return useMemo(() => fn, deps);
  }

  function createElement(type, props, ...children) {
    const flat = [];
    const pushChild = (c) => {
      if (Array.isArray(c)) c.forEach(pushChild);
      else if (c !== null && c !== undefined && c !== false && c !== true) flat.push(c);
    };
    children.forEach(pushChild);
    return { $$vnode: true, type, props: props || {}, children: flat };
  }

  const SVG_NS = 'http://www.w3.org/2000/svg';
  const SVG_TAGS = new Set(['svg', 'path', 'circle', 'rect', 'line', 'polyline', 'polygon', 'g', 'defs', 'linearGradient', 'stop']);

  function toDom(vnode, inSvg = false) {
    if (vnode === null || vnode === undefined || typeof vnode === 'boolean') return document.createTextNode('');
    if (typeof vnode === 'string' || typeof vnode === 'number') return document.createTextNode(String(vnode));
    if (Array.isArray(vnode)) {
      const frag = document.createDocumentFragment();
      vnode.forEach((child) => frag.appendChild(toDom(child, inSvg)));
      return frag;
    }
    if (!vnode.$$vnode) return document.createTextNode(String(vnode));
    if (vnode.type === Fragment) {
      const frag = document.createDocumentFragment();
      vnode.children.forEach((child) => frag.appendChild(toDom(child, inSvg)));
      return frag;
    }
    if (typeof vnode.type === 'function') {
      const mergedProps = { ...vnode.props, children: vnode.children };
      return toDom(vnode.type(mergedProps), inSvg);
    }

    const tag = String(vnode.type);
    const isSvg = inSvg || tag === 'svg' || SVG_TAGS.has(tag);
    const el = isSvg ? document.createElementNS(SVG_NS, tag) : document.createElement(tag);
    const props = vnode.props || {};
    for (const [key, val] of Object.entries(props)) {
      if (key === 'children' || key === 'key' || key === 'ref' || val === undefined || val === null || val === false) continue;
      if (key === 'href' || key === 'precedence') continue;
      if (key.startsWith('on') && typeof val === 'function') {
        const evt = key.slice(2).toLowerCase();
        el.addEventListener(evt, val);
      } else if (key === 'className') {
        el.setAttribute('class', String(val));
      } else if (key === 'htmlFor') {
        el.setAttribute('for', String(val));
      } else if (key === 'style' && typeof val === 'object') {
        for (const [sk, sv] of Object.entries(val)) {
          if (sv !== undefined && sv !== null) el.style[sk] = String(sv);
        }
      } else if (key === 'value' && ('value' in el)) {
        el.value = String(val);
      } else if (key === 'checked' && ('checked' in el)) {
        el.checked = Boolean(val);
      } else if (key === 'dangerouslySetInnerHTML' && val && typeof val.__html === 'string') {
        el.innerHTML = val.__html;
      } else if (val === true) {
        el.setAttribute(key, '');
      } else {
        el.setAttribute(key, String(val));
      }
    }
    if (tag === 'style') {
      el.textContent = vnode.children.map((c) => (typeof c === 'string' || typeof c === 'number' ? String(c) : '')).join('');
      return el;
    }
    for (const child of vnode.children) {
      el.appendChild(toDom(child, isSvg));
    }
    return el;
  }

  let scheduled = false;
  function scheduleRender() {
    if (scheduled) return;
    scheduled = true;
    queueMicrotask(() => {
      scheduled = false;
      renderNow();
    });
  }

  function renderNow() {
    if (!rootComp || !rootContainer) return;
    stateIdx = 0;
    refIdx = 0;
    effectIdx = 0;
    pendingEffects = [];
    const tree = createElement(rootComp, rootProps);
    const dom = toDom(tree);
    rootContainer.replaceChildren(dom);
    const toRun = pendingEffects.slice();
    pendingEffects = [];
    for (const item of toRun) {
      if (typeof item.cleanup === 'function') item.cleanup();
      const nextCleanup = item.fn();
      effects[item.idx] = { deps: item.deps, cleanup: typeof nextCleanup === 'function' ? nextCleanup : undefined };
    }
  }

  function mount(Comp, container, props = {}) {
    rootComp = Comp;
    rootContainer = container;
    rootProps = props;
    states = [];
    refs = [];
    effects = [];
    renderNow();
  }

  return {
    useState,
    useEffect,
    useRef,
    useMemo,
    useCallback,
    createElement,
    Fragment,
    mount,
  };
})();
const { useState, useEffect, useRef, useMemo, useCallback, createElement, Fragment } = __haruReact;
const h = createElement;
`;

/* -------------------------------------------------------------------------- */
/* Bounded memo caches                                                        */
/* -------------------------------------------------------------------------- */
//
// Compiling TSX and assembling the preview document is pure: the same files
// always produce the same HTML. The canvas rebuilds the document on every
// selection/theme change and can re-render many times per interaction, so the
// expensive work is memoized by content hash and verified exactly on a hit
// (a hash alone must never serve a different component).

const TRANSPILE_CACHE_LIMIT = 32;
const DOCUMENT_CACHE_LIMIT = 16;

/** FNV-1a over a string: a cheap, stable bucket key (verified on hit). */
export function hashText(text: string): string {
  let hash = 0x811c9dc5;
  for (let i = 0; i < text.length; i += 1) {
    hash ^= text.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return `${(hash >>> 0).toString(16).padStart(8, '0')}:${text.length}`;
}

/**
 * Content hashes of file arrays already seen, keyed by the array identity.
 * The canvas rebuilds the document from the same `component.files` array on
 * every theme/inspector change; re-hashing a 500 KB source each time is pure
 * O(n) work. A hit is verified against a snapshot of the paths/contents, so an
 * array mutated in place still re-hashes instead of serving a stale key.
 */
const fileHashMemo = new WeakMap<readonly ComponentFile[], Map<string, { snapshot: ComponentFile[]; hash: string }>>();

/** FNV-1a over every file path + content, plus an extra discriminator. */
export function hashComponentFiles(files: readonly ComponentFile[], extra = ''): string {
  const byExtra = fileHashMemo.get(files);
  const hit = byExtra?.get(extra);
  if (hit && sameFiles(hit.snapshot, files)) return hit.hash;

  let hash = 0x811c9dc5;
  const feed = (text: string) => {
    for (let i = 0; i < text.length; i += 1) {
      hash ^= text.charCodeAt(i);
      hash = Math.imul(hash, 0x01000193) >>> 0;
    }
    hash ^= 0x1f;
    hash = Math.imul(hash, 0x01000193) >>> 0;
  };
  for (const file of files) {
    feed(file.path);
    feed(file.content ?? '');
  }
  feed(extra);
  const result = (hash >>> 0).toString(16).padStart(8, '0');

  const stored = byExtra ?? new Map<string, { snapshot: ComponentFile[]; hash: string }>();
  stored.set(extra, {
    snapshot: files.map((file) => ({ path: file.path, content: file.content })),
    hash: result,
  });
  if (!byExtra) fileHashMemo.set(files, stored);
  return result;
}

function cacheGet<K, V>(cache: Map<K, V>, key: K): V | undefined {
  const value = cache.get(key);
  if (value === undefined) return undefined;
  // Refresh recency: Map iteration order is the eviction order.
  cache.delete(key);
  cache.set(key, value);
  return value;
}

function cacheSet<K, V>(cache: Map<K, V>, key: K, value: V, limit: number): void {
  cache.delete(key);
  cache.set(key, value);
  while (cache.size > limit) {
    const oldest = cache.keys().next().value;
    if (oldest === undefined) break;
    cache.delete(oldest);
  }
}

function sameFiles(a: readonly ComponentFile[], b: readonly ComponentFile[]): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    if (a[i].path !== b[i].path || a[i].content !== b[i].content) return false;
  }
  return true;
}

interface TranspileResult {
  code: string;
  exportNames: string[];
  strippedImports: number;
}

interface TranspileEntry {
  source: string;
  result: TranspileResult;
}

interface DocumentEntry {
  files: ComponentFile[];
  theme: 'dark' | 'light';
  html: string;
}

const transpileCache = new Map<string, TranspileEntry>();
const documentCache = new Map<string, DocumentEntry>();
const cacheMetrics = {
  transpileHits: 0,
  transpileMisses: 0,
  documentHits: 0,
  documentMisses: 0,
};

export interface TsxPreviewCacheStats {
  transpileEntries: number;
  documentEntries: number;
  transpileHits: number;
  transpileMisses: number;
  documentHits: number;
  documentMisses: number;
}

/** Cache counters for benchmarks/diagnostics (the caches are per process). */
export function getTsxPreviewCacheStats(): TsxPreviewCacheStats {
  return {
    ...cacheMetrics,
    transpileEntries: transpileCache.size,
    documentEntries: documentCache.size,
  };
}

/** Drop every cached compile/document (tests and hot-reload diagnostics). */
export function resetTsxPreviewCaches(): void {
  transpileCache.clear();
  documentCache.clear();
  cacheMetrics.transpileHits = 0;
  cacheMetrics.transpileMisses = 0;
  cacheMetrics.documentHits = 0;
  cacheMetrics.documentMisses = 0;
}

/** Strip `import`, `"use client"`, TS type/interface blocks, and common annotations cleanly. */
export function transpileTsxToJs(source: string): TranspileResult {
  const key = hashText(source);
  const hit = cacheGet(transpileCache, key);
  if (hit && hit.source === source) {
    cacheMetrics.transpileHits += 1;
    // Never hand out the cached arrays: a caller could mutate them.
    return { ...hit.result, exportNames: [...hit.result.exportNames] };
  }
  cacheMetrics.transpileMisses += 1;
  const result = transpileTsxToJsUncached(source);
  // Store a defensive copy: the caller owns (and may mutate) the result.
  cacheSet(
    transpileCache,
    key,
    { source, result: { ...result, exportNames: [...result.exportNames] } },
    TRANSPILE_CACHE_LIMIT,
  );
  return result;
}

function transpileTsxToJsUncached(source: string): {
  code: string;
  exportNames: string[];
  strippedImports: number;
} {
  const exportNames: string[] = [];
  let strippedImports = 0;
  let s = source.replace(/^\s*["']use client["'];?\s*/gm, '');

  // Strip imports cleanly (the preview is single-file: local modules are not resolved)
  s = s.replace(/^\s*import\s+[\s\S]*?\s+from\s+["'][^"']+["'];?\s*$/gm, () => {
    strippedImports += 1;
    return '';
  });
  s = s.replace(/^\s*import\s+["'][^"']+["'];?\s*$/gm, () => {
    strippedImports += 1;
    return '';
  });

  // Strip multiline `export type X = { ... };` / `type X = { ... };` / `interface X { ... }`
  s = stripTypeDeclarations(s);

  // Rewrite `export default function Name` or `export function Name` cleanly
  s = s.replace(/\bexport\s+default\s+function\s+([A-Za-z_$][\w$]*)/g, (_m, name) => {
    if (!exportNames.includes(name)) exportNames.push(name);
    return `function ${name}`;
  });
  s = s.replace(/\bexport\s+function\s+([A-Za-z_$][\w$]*)/g, (_m, name) => {
    if (!exportNames.includes(name)) exportNames.push(name);
    return `function ${name}`;
  });
  s = s.replace(/\bexport\s+const\s+([A-Za-z_$][\w$]*)/g, (_m, name) => {
    if (!exportNames.includes(name)) exportNames.push(name);
    return `const ${name}`;
  });
  s = s.replace(/\bexport\s+default\s+([A-Za-z_$][\w$]*);?/g, (_m, name) => {
    if (!exportNames.includes(name)) exportNames.push(name);
    return '';
  });

  // Strip TS parameter/return type annotations before transforming JSX
  s = stripInlineTs(s);

  // Transform JSX into h(...) calls
  const transformed = transformJsx(s);
  return { code: transformed, exportNames, strippedImports };
}

function stripTypeDeclarations(src: string): string {
  const lines = src.split('\n');
  const out: string[] = [];
  let depth = 0;
  let skipping = false;
  for (const line of lines) {
    if (!skipping) {
      if (/^\s*(?:export\s+)?(?:type|interface)\s+[A-Za-z_$]/.test(line)) {
        const opens = (line.match(/\{/g) ?? []).length;
        const closes = (line.match(/\}/g) ?? []).length;
        depth = opens - closes;
        if (depth > 0 || !line.includes(';')) {
          if (depth <= 0 && /;\s*$/.test(line)) {
            continue;
          }
          skipping = depth > 0 || !line.includes(';');
          continue;
        }
        continue;
      }
      out.push(line);
    } else {
      const opens = (line.match(/\{/g) ?? []).length;
      const closes = (line.match(/\}/g) ?? []).length;
      depth += opens - closes;
      if (depth <= 0) {
        skipping = false;
        depth = 0;
      }
    }
  }
  return out.join('\n');
}

function stripInlineTs(src: string): string {
  // Remove React generic hook calls like useState<Foo>(...) and useRef<HTMLElement | null>(...)
  let out = src.replace(/\b(useState|useRef|useMemo|useCallback)<[^>]+>\s*\(/g, '$1(');
  // Remove simple variable type annotations like `: string[]` or `const x: Foo =` outside string/object literals
  out = out.replace(/(\b(?:let|const|var)\s+[A-Za-z_$][\w$]*)\s*:\s*[A-Za-z_$][\w$<>[\]\s|&.?]*(?=\s*=)/g, '$1');
  // Remove destructured param `: ProgressTrackerProps` after `}: `
  out = out.replace(/(\}\s*):\s*[A-Za-z_$][\w$<>[\]|&\s]*(?=\s*\))/g, '$1');
  // Remove parameter types inside `(id: string)` / `(steps: ProgressStep[])` / `(index: number)`
  out = out.replace(/(\([A-Za-z_$][\w$]*)\s*:\s*[A-Za-z_$][\w$<>[\]|&\s?.,]*(?=[,)])/g, '$1');
  out = out.replace(/(,\s*[A-Za-z_$][\w$]*)\s*:\s*[A-Za-z_$][\w$<>[\]|&\s?.,]*(?=[,)])/g, '$1');
  // Remove simple return type `): string =>` or `): void =>`
  out = out.replace(/\)\s*:\s*[A-Za-z_$][\w$<>[\]|&\s]*(?=\s*(?:\{|=>))/g, ')');
  // Remove `as SomeType` casts safely when not inside property strings
  out = out.replace(/\s+\bas\s+(?:const|[A-Z][A-Za-z0-9_$<>[\]|&\s]*)/g, '');
  return out;
}

/**
 * Scanner-based JSX transformer handling nested JSX tags, fragments `<>...</>`,
 * template literals `` `...` ``, comments, and `{expr}` interpolations cleanly.
 */
function transformJsx(input: string): string {
  let i = 0;
  const n = input.length;

  const isJsxStart = (pos: number, prevNonWs: string): boolean => {
    if (input[pos] !== '<') return false;
    const next = input[pos + 1] ?? '';
    if (next === '>' || /[A-Za-z_]/.test(next)) {
      return (
        prevNonWs === '' ||
        '=(,[?:!&|{>;+\n'.includes(prevNonWs) ||
        /\b(return|case|throw|yield|await)\s*$/.test(input.slice(Math.max(0, pos - 16), pos))
      );
    }
    return false;
  };

  function skipString(quote: string): string {
    let out = input[i++];
    while (i < n) {
      const ch = input[i];
      out += ch;
      if (ch === '\\') {
        if (i + 1 < n) out += input[++i];
        i++;
        continue;
      }
      if (ch === quote) {
        i++;
        break;
      }
      i++;
    }
    return out;
  }

  function skipTemplate(): string {
    let out = input[i++];
    while (i < n) {
      const ch = input[i];
      if (ch === '\\') {
        out += ch;
        if (i + 1 < n) out += input[++i];
        i++;
        continue;
      }
      if (ch === '$' && input[i + 1] === '{') {
        out += '${';
        i += 2;
        out += parseExpressionUntil('}');
        out += '}';
        continue;
      }
      out += ch;
      i++;
      if (ch === '`') break;
    }
    return out;
  }

  function skipComment(): string {
    if (input[i + 1] === '/') {
      const end = input.indexOf('\n', i);
      const slice = end === -1 ? input.slice(i) : input.slice(i, end);
      i = end === -1 ? n : end;
      return slice;
    }
    const end = input.indexOf('*/', i + 2);
    const slice = end === -1 ? input.slice(i) : input.slice(i, end + 2);
    i = end === -1 ? n : end + 2;
    return slice;
  }

  function parseExpressionUntil(stopChar: '}'): string {
    let out = '';
    let braceDepth = 1;
    let prevNonWs = '';
    while (i < n) {
      const ch = input[i];
      if (ch === '"' || ch === "'") {
        out += skipString(ch);
        prevNonWs = ch;
        continue;
      }
      if (ch === '`') {
        out += skipTemplate();
        prevNonWs = '`';
        continue;
      }
      if (ch === '/' && (input[i + 1] === '/' || input[i + 1] === '*')) {
        out += skipComment();
        continue;
      }
      if (ch === '{') {
        braceDepth++;
        out += ch;
        prevNonWs = ch;
        i++;
        continue;
      }
      if (ch === stopChar) {
        braceDepth--;
        if (braceDepth === 0) {
          i++;
          return out;
        }
        out += ch;
        prevNonWs = ch;
        i++;
        continue;
      }
      if (isJsxStart(i, prevNonWs)) {
        out += parseJsxElement();
        prevNonWs = ')';
        continue;
      }
      out += ch;
      if (!/\s/.test(ch)) prevNonWs = ch;
      i++;
    }
    return out;
  }

  function skipWs(): void {
    while (i < n && /\s/.test(input[i])) i++;
  }

  function parseJsxElement(): string {
    i++; // '<'
    const isFrag = input[i] === '>';
    let tagName = '';
    if (isFrag) {
      i++;
      tagName = 'Fragment';
    } else {
      const start = i;
      while (i < n && /[A-Za-z0-9_$.]/.test(input[i])) i++;
      tagName = input.slice(start, i);
    }

    const props: string[] = [];
    if (!isFrag) {
      while (i < n) {
        skipWs();
        if (input[i] === '/' && input[i + 1] === '>') {
          i += 2;
          const tagExpr = /^[A-Z]/.test(tagName) ? tagName : JSON.stringify(tagName);
          return `h(${tagExpr}, {${props.join(', ')}})`;
        }
        if (input[i] === '>') {
          i++;
          break;
        }
        if (input[i] === '{' && input.slice(i, i + 4) === '{...') {
          i += 4;
          const spreadExpr = parseExpressionUntil('}');
          props.push(`...(${spreadExpr})`);
          continue;
        }
        const attrStart = i;
        while (i < n && /[A-Za-z0-9_:-]/.test(input[i])) i++;
        const attrName = input.slice(attrStart, i);
        if (!attrName) {
          i++;
          continue;
        }
        skipWs();
        let attrVal = 'true';
        if (input[i] === '=') {
          i++;
          skipWs();
          if (input[i] === '"' || input[i] === "'") {
            attrVal = skipString(input[i]);
          } else if (input[i] === '{') {
            i++;
            attrVal = `(${parseExpressionUntil('}')})`;
          }
        }
        props.push(`${JSON.stringify(attrName)}: ${attrVal}`);
      }
    }

    const children: string[] = [];
    while (i < n) {
      if (input[i] === '<' && input[i + 1] === '/') {
        i += 2;
        if (!isFrag) {
          while (i < n && input[i] !== '>') i++;
        }
        if (input[i] === '>') i++;
        break;
      }
      if (input[i] === '<' && (input[i + 1] === '>' || /[A-Za-z_]/.test(input[i + 1] ?? ''))) {
        children.push(parseJsxElement());
        continue;
      }
      if (input[i] === '{') {
        i++;
        const expr = parseExpressionUntil('}').trim();
        // Ignore pure JSX comments {/* ... */}
        if (expr && !(/^\/\*[\s\S]*\*\/$/.test(expr))) {
          children.push(expr);
        }
        continue;
      }
      const textStart = i;
      while (i < n && input[i] !== '<' && input[i] !== '{') i++;
      const rawText = input.slice(textStart, i).replace(/\s+/g, ' ');
      if (rawText.trim()) {
        children.push(JSON.stringify(rawText));
      }
    }

    const tagExpr = isFrag || /^[A-Z]/.test(tagName) ? tagName : JSON.stringify(tagName);
    const propsExpr = props.length ? `{${props.join(', ')}}` : 'null';
    return children.length
      ? `h(${tagExpr}, ${propsExpr}, ${children.join(', ')})`
      : `h(${tagExpr}, ${propsExpr})`;
  }

  let result = '';
  let prevNonWs = '';
  while (i < n) {
    const ch = input[i];
    if (ch === '"' || ch === "'") {
      result += skipString(ch);
      prevNonWs = ch;
      continue;
    }
    if (ch === '`') {
      result += skipTemplate();
      prevNonWs = '`';
      continue;
    }
    if (ch === '/' && (input[i + 1] === '/' || input[i + 1] === '*')) {
      result += skipComment();
      continue;
    }
    if (isJsxStart(i, prevNonWs)) {
      result += parseJsxElement();
      prevNonWs = ')';
      continue;
    }
    result += ch;
    if (!/\s/.test(ch)) prevNonWs = ch;
    i++;
  }
  return result;
}

function escapeHtml(value: string): string {
  return value
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

export function buildTsxPreviewHtml(
  files: ComponentFile[],
  opts: { theme?: 'dark' | 'light' } = {},
): string {
  const theme = opts.theme ?? 'dark';
  const key = `${hashComponentFiles(files, theme)}:${files.length}`;
  const hit = cacheGet(documentCache, key);
  if (hit && hit.theme === theme && sameFiles(hit.files, files)) {
    cacheMetrics.documentHits += 1;
    return hit.html;
  }
  cacheMetrics.documentMisses += 1;
  const html = buildTsxPreviewHtmlUncached(files, opts);
  // Copy path/content: the caller owns its array and may mutate it later.
  cacheSet(
    documentCache,
    key,
    { files: files.map((file) => ({ path: file.path, content: file.content })), theme, html },
    DOCUMENT_CACHE_LIMIT,
  );
  return html;
}

function buildTsxPreviewHtmlUncached(
  files: ComponentFile[],
  opts: { theme?: 'dark' | 'light' } = {},
): string {
  const tsxFiles = files.filter((f) => /\.(?:tsx|jsx)$/i.test(f.path));
  if (tsxFiles.length === 0) return '';
  const entry =
    tsxFiles.find((f) => /(?:^|\/)(?:index|App)\.(?:tsx|jsx)$/i.test(f.path)) ?? tsxFiles[0];
  const cssBlocks = files
    .filter((f) => /\.css$/i.test(f.path))
    .map((f) => `<style data-component-file="${f.path}">\n${f.content}\n</style>`)
    .join('\n');

  const compiled = transpileTsxToJs(entry.content);
  const exportNames = compiled.exportNames.filter((name) => /^[A-Za-z_$][\w$]*$/.test(name));
  const exportEntries = exportNames
    .map((name) => `{ name: ${JSON.stringify(name)}, Comp: typeof ${name} === 'function' ? ${name} : null }`)
    .join(', ');
  const notice = [
    'Demo preview · single file',
    compiled.strippedImports > 0 ? `imports stripped (${compiled.strippedImports})` : null,
    'sample props',
    exportNames.length > 1 ? 'all top-level exports mounted' : 'one export mounted',
  ]
    .filter(Boolean)
    .join(' · ');
  const theme = opts.theme ?? 'dark';
  const themeVars =
    theme === 'dark'
      ? `color-scheme: dark; --bg-base: oklch(0.16 0.01 255); --bg-surface: oklch(0.20 0.012 255); --bg-deep: oklch(0.12 0.008 255); --text-main: oklch(0.95 0.006 255); --text-dim: oklch(0.70 0.015 255); --text-faint: oklch(0.55 0.015 255); --border-subtle: color-mix(in srgb, white 9%, transparent); --overlay-hover: color-mix(in srgb, white 6%, transparent); --accent: oklch(0.62 0.19 258); --accent-ink: white;`
      : `color-scheme: light; --bg-base: oklch(0.97 0.004 255); --bg-surface: white; --bg-deep: oklch(0.93 0.006 255); --text-main: oklch(0.18 0.01 255); --text-dim: oklch(0.46 0.012 255); --text-faint: oklch(0.62 0.01 255); --border-subtle: color-mix(in srgb, black 9%, transparent); --overlay-hover: color-mix(in srgb, black 4%, transparent); --accent: oklch(0.50 0.21 258); --accent-ink: white;`;

  return `<!doctype html>
<html data-theme="${theme}">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<style>
  :root { ${themeVars} }
  html, body { margin: 0; padding: 0; min-height: 100%; background: var(--bg-base); color: var(--text-main); font-family: ui-sans-serif, system-ui, -apple-system, sans-serif; }
  body { display: flex; flex-direction: column; align-items: center; gap: 12px; padding: 20px; box-sizing: border-box; }
  #__haru_notice__ { align-self: stretch; padding: 6px 10px; border-radius: 7px; border: 1px dashed var(--border-subtle); background: var(--bg-surface); color: var(--text-faint); font: 11px/1.4 ui-monospace, monospace; }
  #root { width: 100%; display: flex; justify-content: center; }
  #__haru_error__ { display: none; max-width: 540px; padding: 12px 14px; border-radius: 8px; border: 1px solid color-mix(in srgb, oklch(0.63 0.22 25) 35%, transparent); background: color-mix(in srgb, oklch(0.63 0.22 25) 9%, transparent); color: oklch(0.63 0.22 25); font: 12px/1.5 ui-monospace, monospace; white-space: pre-wrap; }
</style>
${cssBlocks}
</head>
<body>
<div id="__haru_notice__" role="note">${escapeHtml(notice)}</div>
<div id="root"></div>
<pre id="__haru_error__"></pre>
<script>
${REACT_MICRO_RUNTIME}
try {
  ${compiled.code.replace(/<\/script>/gi, '<\\/script>')}
  const __exports__ = [${exportEntries}].filter((item) => item.Comp && /^[A-Z]/.test(item.name));
  const __demoProps__ = {
    title: 'Workspace setup',
    steps: [
      { id: 'repo', label: 'Connect project repository', done: true },
      { id: 'vanta', label: 'Index dependency graph in Vanta', done: true },
      { id: 'skills', label: 'Load design & architecture skills', done: false },
      { id: 'verify', label: 'Verify build & component preview', done: false },
    ],
  };
  if (__exports__.length) {
    const __HaruPreview__ = () =>
      h(
        'div',
        { style: { display: 'flex', flexDirection: 'column', gap: '24px', width: '100%' } },
        ...__exports__.map(({ name, Comp }) =>
          h(
            'section',
            { 'data-component-export': name, style: { display: 'flex', flexDirection: 'column', gap: '8px' } },
            __exports__.length > 1
              ? h(
                  'div',
                  { style: { font: '600 11px ui-monospace, monospace', color: 'var(--text-faint)', textTransform: 'uppercase', letterSpacing: '0.06em' } },
                  name,
                )
              : null,
            h(Comp, __demoProps__),
          ),
        ),
      );
    __haruReact.mount(__HaruPreview__, document.getElementById('root'), {});
  } else {
    document.getElementById('root').textContent = 'No exported React component function found in ' + ${JSON.stringify(entry.path)} + '.';
  }
} catch (err) {
  const box = document.getElementById('__haru_error__');
  box.style.display = 'block';
  box.textContent = String(err && err.stack ? err.stack : err);
}
</script>
</body>
</html>`;
}
