/**
 * Sandbox-safe element selection & targeted feedback helpers for interactive
 * component previews (`ComponentDiagram` in chat and `ComponentCanvas` right pane).
 *
 * Previews run inside `<iframe sandbox="allow-scripts">` (no `allow-same-origin`),
 * so DOM inspection communicates strictly over `window.postMessage` verified by
 * `event.source === iframeRef.current?.contentWindow` (plus the frame origin when
 * the browser reports a concrete one - a sandboxed frame's origin is opaque and
 * arrives as `"null"`, in which case the contentWindow identity is authoritative).
 *
 * The iframe collects DOM-derived data only. The parent enriches it with
 * component metadata, source mapping from the existing component files, the
 * active theme tokens and a source revision, then sanitizes everything before
 * it can reach React state or the composer.
 */

export const HARU_INSPECT_MSG = 'haru:component-inspect';
export const HARU_SELECTED_MSG = 'haru:component-element-selected';
export const HARU_COMPOSER_QUOTE_EVENT = 'haru:composer-quote';
export const HARU_PROTOTYPE_SELECTION_EVENT = 'haru:prototype-selection';

/** Hard cap on the serialized selection accepted from a preview frame. */
export const MAX_SELECTION_BYTES = 32 * 1024;
const MAX_TEXT = 240;
const MAX_PREVIEW = 200;
const MAX_SELECTOR = 400;
const MAX_DOM_PATH = 400;
const MAX_PROP_ENTRIES = 40;
const MAX_CHILD_COMPONENTS = 16;
const MAX_SOURCE_FILES = 8;
const MAX_THEME_TOKENS = 32;
const MAX_STYLE_VALUE = 160;
const MAX_STRING = 512;
const MAX_JSON_DEPTH = 4;

export interface ComposerElementQuoteDetail {
  text: string;
  selector: string;
  componentTitle: string;
  location?: string;
}

/** Format a clicked component element as a concise composer quote string. */
export function formatElementQuoteText(
  componentTitle: string,
  location: string | undefined,
  selection: ComponentElementSelection,
): string {
  const scope = location ? `${componentTitle} (${location})` : componentTitle;
  const snippet = selection.text ? ` — "${selection.text}"` : '';
  return `Component \`${scope}\` · \`${selection.selector}\`${snippet}`;
}

/** Dispatch a component element selection into whichever composer is active. */
export function emitElementQuote(
  componentTitle: string,
  location: string | undefined,
  selection: ComponentElementSelection,
): void {
  const detail: ComposerElementQuoteDetail = {
    text: formatElementQuoteText(componentTitle, location, selection),
    selector: selection.selector,
    componentTitle,
    location,
  };
  window.dispatchEvent(new CustomEvent<ComposerElementQuoteDetail>(HARU_COMPOSER_QUOTE_EVENT, { detail }));
}

export interface ComponentElementStyles {
  fontSize?: string;
  color?: string;
  background?: string;
  padding?: string;
  borderRadius?: string;
}

export type JsonPrimitive = string | number | boolean | null;
export type JsonValue = JsonPrimitive | JsonValue[] | { [key: string]: JsonValue };

/** A 1-based source location inside one of the component's files. */
export interface ComponentSourceSpan {
  line: number;
  column: number;
  endLine?: number;
  endColumn?: number;
}

export interface ComponentSourceFile {
  path: string;
  span?: ComponentSourceSpan;
  match?: 'element' | 'style' | 'script' | 'entry';
}

export interface ComponentRect {
  x: number;
  y: number;
  width: number;
  height: number;
  top: number;
  left: number;
  right: number;
  bottom: number;
}

/**
 * The style subset a preview is allowed to report: layout, spacing,
 * typography and colour only. Every value is a bounded CSS string.
 */
export const COMPUTED_STYLE_KEYS = [
  // layout
  'display',
  'position',
  'width',
  'height',
  'minWidth',
  'minHeight',
  'maxWidth',
  'maxHeight',
  'flexDirection',
  'flexWrap',
  'alignItems',
  'justifyContent',
  'gap',
  'gridTemplateColumns',
  'overflow',
  'zIndex',
  // spacing
  'margin',
  'padding',
  // typography
  'fontFamily',
  'fontSize',
  'fontWeight',
  'lineHeight',
  'letterSpacing',
  'textAlign',
  'textTransform',
  'whiteSpace',
  // colour
  'color',
  'backgroundColor',
  'borderColor',
  'borderWidth',
  'borderStyle',
  'borderRadius',
  'boxShadow',
  'opacity',
] as const;

export type ComputedStyleKey = (typeof COMPUTED_STYLE_KEYS)[number];
export type ComponentComputedStyles = Partial<Record<ComputedStyleKey, string>>;

export interface ThemeTokenRef {
  name: string;
  value: string;
}

export interface ComponentElementSelection {
  /* ---- legacy contract (kept byte-for-byte for existing quote widgets) ---- */
  selector: string;
  tag: string;
  label: string;
  text: string;
  styles?: ComponentElementStyles;

  /* ---- structured, source-mapped selection context ---- */
  componentId?: string;
  componentName?: string;
  sourceFiles?: ComponentSourceFile[];
  props?: Record<string, JsonValue>;
  computedStyles?: ComponentComputedStyles;
  rect?: ComponentRect;
  parentComponent?: string | null;
  childComponents?: string[];
  textPreview?: string;
  domPath?: string;
  themeTokens?: ThemeTokenRef[];
  sourceRevision?: string;
}

export interface ComponentElementComment {
  id: string;
  selection: ComponentElementSelection;
  comment: string;
}

/** Context the parent document knows and the sandboxed frame cannot. */
export interface ComponentSelectionContext {
  componentId?: string;
  componentName?: string;
  location?: string;
  files?: readonly { path: string; content: string }[];
  themeTokens?: ThemeTokenRef[];
  sourceRevision?: string;
}

const INSPECTOR_SNIPPET = `
<style id="haru-inspector-style">
  html {
    scrollbar-width: thin;
    scrollbar-color: color-mix(in srgb, currentColor 22%, transparent) transparent;
  }
  html[data-haru-inspect="on"], html[data-haru-inspect="on"] * {
    cursor: crosshair !important;
  }
  .haru-inspector-box {
    position: fixed;
    pointer-events: none;
    z-index: 2147483646;
    border: 1.5px solid oklch(0.62 0.21 285);
    background: color-mix(in srgb, oklch(0.62 0.21 285) 12%, transparent);
    border-radius: 4px;
    transition: all 45ms ease-out;
    display: none;
  }
  .haru-inspector-box[data-locked="true"] {
    border-style: dashed;
    border-color: oklch(0.68 0.19 160);
    background: color-mix(in srgb, oklch(0.68 0.19 160) 10%, transparent);
    z-index: 2147483645;
  }
  .haru-inspector-tag {
    position: fixed;
    pointer-events: none;
    z-index: 2147483647;
    padding: 2px 6px;
    border-radius: 4px;
    background: oklch(0.2 0.02 270);
    color: oklch(0.97 0 0);
    font: 500 10px/1.3 ui-monospace, SFMono-Regular, Menlo, monospace;
    white-space: nowrap;
    max-width: 280px;
    overflow: hidden;
    text-overflow: ellipsis;
    box-shadow: 0 2px 8px color-mix(in srgb, oklch(0 0 0) 28%, transparent);
    display: none;
  }
</style>
<script id="haru-inspector-script">
(function () {
  if (window.__haruInspectorInstalled) return;
  window.__haruInspectorInstalled = true;
  var enabled = false;
  var hoverBox = document.createElement('div');
  hoverBox.className = 'haru-inspector-box';
  var selectedBox = document.createElement('div');
  selectedBox.className = 'haru-inspector-box';
  selectedBox.setAttribute('data-locked', 'true');
  var tagEl = document.createElement('div');
  tagEl.className = 'haru-inspector-tag';
  var STYLE_KEYS = ${JSON.stringify(COMPUTED_STYLE_KEYS)};
  var COMPONENT_MARKER = '[data-component], [data-component-export]';

  function ensureOverlay() {
    if (!document.body) return;
    if (!hoverBox.parentNode) document.body.appendChild(hoverBox);
    if (!selectedBox.parentNode) document.body.appendChild(selectedBox);
    if (!tagEl.parentNode) document.body.appendChild(tagEl);
  }

  function isOverlayNode(el) {
    return el === hoverBox || el === selectedBox || el === tagEl || !el || el === document.documentElement || el === document.body;
  }

  function clampText(value, max) {
    if (value === null || value === undefined) return '';
    var text = String(value);
    if (text.length > max) text = text.slice(0, Math.max(0, max - 1)) + '…';
    return text;
  }

  function isSensitive(name) {
    return /password|passwd|token|secret|key|bearer|authorization|credential|cookie/i.test(String(name));
  }

  function finite(value) {
    var num = Number(value);
    return isFinite(num) ? Math.round(num * 100) / 100 : 0;
  }

  function classesOf(el) {
    return (typeof el.className === 'string' ? el.className : '')
      .trim()
      .split(/\\s+/)
      .filter(function (c) { return c && c.indexOf('haru-inspector') !== 0; });
  }

  function buildSelector(el) {
    if (!el || !el.tagName) return 'element';
    var parts = [];
    var cur = el;
    for (var depth = 0; cur && cur.nodeType === 1 && cur !== document.body && depth < 3; depth++) {
      var tag = cur.tagName.toLowerCase();
      if (cur.id) {
        parts.unshift(tag + '#' + cur.id);
        break;
      }
      var cls = classesOf(cur).slice(0, 2);
      var seg = cls.length ? tag + '.' + cls.join('.') : tag;
      var parent = cur.parentElement;
      if (parent && !cls.length) {
        var sameTag = [];
        for (var i = 0; i < parent.children.length; i++) {
          if (parent.children[i].tagName === cur.tagName) sameTag.push(parent.children[i]);
        }
        if (sameTag.length > 1) {
          seg += ':nth-of-type(' + (sameTag.indexOf(cur) + 1) + ')';
        }
      }
      parts.unshift(seg);
      cur = parent;
    }
    return parts.join(' > ') || 'element';
  }

  function buildDomPath(el) {
    var parts = [];
    var cur = el;
    for (var depth = 0; cur && cur.nodeType === 1 && depth < 12; depth++) {
      var tag = cur.tagName.toLowerCase();
      if (cur.id) {
        parts.unshift(tag + '#' + cur.id);
      } else {
        var cls = classesOf(cur).slice(0, 2);
        parts.unshift(cls.length ? tag + '.' + cls.join('.') : tag);
      }
      cur = cur.parentElement;
    }
    return clampText(parts.join(' > '), ${MAX_DOM_PATH});
  }

  function collectProps(el) {
    var out = {};
    var attrs = el.attributes || [];
    var inputType = el.tagName === 'INPUT' ? String(el.getAttribute('type') || '').toLowerCase() : '';
    for (var i = 0; i < attrs.length && i < ${MAX_PROP_ENTRIES}; i++) {
      var name = attrs[i].name;
      if (/^on/i.test(name) || name === 'srcdoc') continue;
      if (isSensitive(name) || (inputType === 'password' && name === 'value')) {
        out[name] = '[redacted]';
      } else {
        out[name] = clampText(attrs[i].value, ${MAX_STYLE_VALUE});
      }
    }
    return out;
  }

  function collectStyles(el) {
    var cs = window.getComputedStyle ? window.getComputedStyle(el) : null;
    if (!cs) return undefined;
    var out = {};
    for (var i = 0; i < STYLE_KEYS.length; i++) {
      var key = STYLE_KEYS[i];
      var prop = key.replace(/[A-Z]/g, function (m) { return '-' + m.toLowerCase(); });
      var value = cs.getPropertyValue(prop);
      if (value) out[key] = clampText(value, ${MAX_STYLE_VALUE});
    }
    return out;
  }

  function collectRect(el) {
    var r = el.getBoundingClientRect();
    return {
      x: finite(r.x),
      y: finite(r.y),
      width: finite(r.width),
      height: finite(r.height),
      top: finite(r.top),
      left: finite(r.left),
      right: finite(r.right),
      bottom: finite(r.bottom)
    };
  }

  function markerName(el) {
    return el.getAttribute('data-component') || el.getAttribute('data-component-export') || el.tagName.toLowerCase();
  }

  function collectParentComponent(el) {
    var hit = el.closest ? el.closest(COMPONENT_MARKER) : null;
    return hit ? clampText(markerName(hit), 80) : null;
  }

  function collectChildComponents(el) {
    if (!el.querySelectorAll) return [];
    var nodes = el.querySelectorAll(COMPONENT_MARKER);
    var seen = [];
    for (var i = 0; i < nodes.length && seen.length < ${MAX_CHILD_COMPONENTS}; i++) {
      var name = clampText(markerName(nodes[i]), 80);
      if (name && seen.indexOf(name) === -1) seen.push(name);
    }
    return seen;
  }

  function placeBox(box, el) {
    var rect = el.getBoundingClientRect();
    box.style.display = 'block';
    box.style.left = Math.max(0, rect.left) + 'px';
    box.style.top = Math.max(0, rect.top) + 'px';
    box.style.width = Math.max(2, rect.width) + 'px';
    box.style.height = Math.max(2, rect.height) + 'px';
    return rect;
  }

  function hideOverlays() {
    hoverBox.style.display = 'none';
    tagEl.style.display = 'none';
  }

  function buildSelection(el) {
    var tag = el.tagName.toLowerCase();
    var rawText = (el.innerText || el.getAttribute('aria-label') || el.getAttribute('placeholder') || '').replace(/\\s+/g, ' ').trim();
    var text = clampText(rawText, 90);
    var selector = buildSelector(el);
    var label = '<' + tag + '>' + (text ? ' "' + text.slice(0, 36) + (text.length > 36 ? '…' : '') + '"' : '');
    var cs = window.getComputedStyle ? window.getComputedStyle(el) : null;
    return {
      selector: selector,
      tag: tag,
      label: label,
      text: text,
      styles: cs ? {
        fontSize: cs.fontSize,
        color: cs.color,
        background: cs.backgroundColor,
        padding: cs.padding,
        borderRadius: cs.borderRadius
      } : undefined,
      props: collectProps(el),
      computedStyles: collectStyles(el),
      rect: collectRect(el),
      parentComponent: collectParentComponent(el),
      childComponents: collectChildComponents(el),
      textPreview: clampText(rawText, ${MAX_PREVIEW}),
      domPath: buildDomPath(el)
    };
  }

  window.addEventListener('message', function (event) {
    var data = event && event.data;
    if (!data || typeof data !== 'object') return;
    if (data.type === '${HARU_INSPECT_MSG}') {
      enabled = !!data.enabled;
      document.documentElement.setAttribute('data-haru-inspect', enabled ? 'on' : 'off');
      if (!enabled) {
        hideOverlays();
        selectedBox.style.display = 'none';
      }
    }
  });

  document.addEventListener('mousemove', function (e) {
    if (!enabled) return;
    ensureOverlay();
    var el = document.elementFromPoint(e.clientX, e.clientY);
    if (isOverlayNode(el)) {
      hideOverlays();
      return;
    }
    var rect = placeBox(hoverBox, el);
    tagEl.textContent = '<' + el.tagName.toLowerCase() + '> ' + buildSelector(el);
    tagEl.style.display = 'block';
    var topPos = rect.top > 24 ? rect.top - 22 : Math.min(window.innerHeight - 22, rect.bottom + 4);
    tagEl.style.left = Math.max(4, Math.min(window.innerWidth - 180, rect.left)) + 'px';
    tagEl.style.top = topPos + 'px';
  }, true);

  document.addEventListener('mouseleave', function () {
    if (enabled) hideOverlays();
  }, true);

  document.addEventListener('click', function (e) {
    if (!enabled) return;
    var el = document.elementFromPoint(e.clientX, e.clientY);
    if (isOverlayNode(el)) return;
    e.preventDefault();
    e.stopPropagation();
    ensureOverlay();
    placeBox(selectedBox, el);
    window.parent.postMessage({
      type: '${HARU_SELECTED_MSG}',
      selection: buildSelection(el)
    }, '*');
  }, true);
})();
</script>`;

/**
 * Append the lightweight element-selection overlay to a preview HTML document.
 * Inactive until the parent frame enables inspect mode via `postMessage`.
 */
export function injectComponentInspector(html: string): string {
  if (!html) return html;
  if (html.includes('id="haru-inspector-script"')) return html;
  if (/<\/body>/i.test(html)) {
    return html.replace(/<\/body>/i, `${INSPECTOR_SNIPPET}</body>`);
  }
  if (/<\/html>/i.test(html)) {
    return html.replace(/<\/html>/i, `${INSPECTOR_SNIPPET}</html>`);
  }
  return `${html}\n${INSPECTOR_SNIPPET}`;
}

/* -------------------------------------------------------------------------- */
/* Parent-side validation, sanitization and enrichment                        */
/* -------------------------------------------------------------------------- */

function boundString(value: string, max: number): string {
  const clean = value.split('\u0000').join('');
  return clean.length > max ? `${clean.slice(0, Math.max(0, max - 1))}…` : clean;
}

function isDomNode(value: unknown): boolean {
  if (!value || typeof value !== 'object') return false;
  if (typeof Node !== 'undefined' && value instanceof Node) return true;
  const candidate = value as { nodeType?: unknown; nodeName?: unknown };
  return typeof candidate.nodeType === 'number' && typeof candidate.nodeName === 'string';
}

function isPlainObject(value: unknown): value is Record<string, unknown> {
  if (!value || typeof value !== 'object' || Array.isArray(value) || isDomNode(value)) return false;
  const proto = Object.getPrototypeOf(value);
  return proto === Object.prototype || proto === null;
}

function isSensitiveKey(key: string): boolean {
  return /password|passwd|token|secret|key|bearer|authorization|credential|cookie/i.test(key);
}

function serializedSize(value: unknown): number | null {
  try {
    return JSON.stringify(value)?.length ?? 0;
  } catch {
    return null;
  }
}

function positiveInt(value: unknown): number | undefined {
  if (typeof value !== 'number' || !Number.isFinite(value)) return undefined;
  const n = Math.floor(value);
  return n > 0 ? n : undefined;
}

function sanitizeJsonValue(value: unknown, depth: number, seen: WeakSet<object>): JsonValue | undefined {
  if (value === null) return null;
  switch (typeof value) {
    case 'string':
      return boundString(value, MAX_STRING);
    case 'number':
      return Number.isFinite(value) ? value : undefined;
    case 'boolean':
      return value;
    case 'bigint':
    case 'function':
    case 'symbol':
    case 'undefined':
      return undefined;
    default:
      break;
  }
  if (isDomNode(value)) return undefined;
  if (depth >= MAX_JSON_DEPTH) return undefined;

  if (Array.isArray(value)) {
    if (seen.has(value)) return undefined;
    seen.add(value);
    const out: JsonValue[] = [];
    for (const item of value.slice(0, 32)) {
      const next = sanitizeJsonValue(item, depth + 1, seen);
      if (next !== undefined) out.push(next);
    }
    seen.delete(value);
    return out;
  }

  if (!isPlainObject(value)) return undefined;
  if (seen.has(value)) return undefined;
  seen.add(value);
  const out: { [key: string]: JsonValue } = {};
  for (const [key, item] of Object.entries(value).slice(0, 32)) {
    const safeKey = boundString(key, 64);
    if (!safeKey) continue;
    const next = sanitizeJsonValue(item, depth + 1, seen);
    if (next !== undefined) out[safeKey] = next;
  }
  seen.delete(value);
  return out;
}

function sanitizeProps(value: unknown): Record<string, JsonValue> | undefined {
  if (!isPlainObject(value)) return undefined;
  const out: Record<string, JsonValue> = {};
  const seen = new WeakSet<object>();
  let count = 0;
  for (const [key, item] of Object.entries(value)) {
    if (count >= MAX_PROP_ENTRIES) break;
    const safeKey = boundString(key, 64);
    if (!safeKey) continue;
    if (isSensitiveKey(safeKey)) {
      out[safeKey] = '[redacted]';
      count += 1;
      continue;
    }
    if (
      item === undefined ||
      typeof item === 'function' ||
      typeof item === 'symbol' ||
      typeof item === 'bigint' ||
      isDomNode(item)
    ) {
      out[safeKey] = '[unserializable]';
      count += 1;
      continue;
    }
    const next = sanitizeJsonValue(item, 0, seen);
    if (next !== undefined) {
      out[safeKey] = next;
      count += 1;
    }
  }
  return out;
}

function sanitizeRect(raw: Record<string, unknown>): ComponentRect | undefined {
  const keys = ['x', 'y', 'width', 'height', 'top', 'left', 'right', 'bottom'] as const;
  const out = {} as ComponentRect;
  let any = false;
  for (const key of keys) {
    const value = raw[key];
    if (typeof value !== 'number' || !Number.isFinite(value)) {
      out[key] = 0;
      continue;
    }
    const rounded = Math.round(value * 100) / 100;
    out[key] = key === 'width' || key === 'height' ? Math.max(0, rounded) : rounded;
    any = true;
  }
  return any ? out : undefined;
}

/**
 * Validate and bound one raw selection coming from a sandboxed preview.
 * Returns `null` for malformed, unsafe or oversized payloads. Functions, DOM
 * nodes, symbols, bigints and cyclic references never survive; credential-like
 * prop keys are redacted.
 */
export function sanitizeComponentSelection(raw: unknown): ComponentElementSelection | null {
  if (!isPlainObject(raw)) return null;
  const rawSize = serializedSize(raw);
  if (rawSize !== null && rawSize > MAX_SELECTION_BYTES) return null;

  if (typeof raw.selector !== 'string' || typeof raw.tag !== 'string') return null;
  const selector = boundString(raw.selector, MAX_SELECTOR).trim();
  const tag = boundString(raw.tag, 64).trim().toLowerCase();
  if (!selector || !tag) return null;

  const text = typeof raw.text === 'string' ? boundString(raw.text, MAX_TEXT) : '';
  const label = typeof raw.label === 'string' ? boundString(raw.label, MAX_TEXT) : `<${tag}>`;
  const selection: ComponentElementSelection = { selector, tag, label, text };

  if (isPlainObject(raw.styles)) {
    const styles: ComponentElementStyles = {};
    for (const key of ['fontSize', 'color', 'background', 'padding', 'borderRadius'] as const) {
      const value = raw.styles[key];
      if (typeof value === 'string') styles[key] = boundString(value, MAX_STYLE_VALUE);
    }
    if (Object.keys(styles).length) selection.styles = styles;
  }

  if (typeof raw.componentId === 'string') {
    const value = boundString(raw.componentId, 128);
    if (value) selection.componentId = value;
  }
  if (typeof raw.componentName === 'string') {
    const value = boundString(raw.componentName, 128);
    if (value) selection.componentName = value;
  }

  if (Array.isArray(raw.sourceFiles)) {
    const files: ComponentSourceFile[] = [];
    for (const entry of raw.sourceFiles.slice(0, MAX_SOURCE_FILES)) {
      if (!isPlainObject(entry) || typeof entry.path !== 'string') continue;
      const path = boundString(entry.path, 240);
      if (!path) continue;
      const file: ComponentSourceFile = { path };
      if (entry.match === 'element' || entry.match === 'style' || entry.match === 'script' || entry.match === 'entry') {
        file.match = entry.match;
      }
      if (isPlainObject(entry.span)) {
        const line = positiveInt(entry.span.line);
        const column = positiveInt(entry.span.column);
        if (line && column) {
          file.span = { line, column };
          const endLine = positiveInt(entry.span.endLine);
          const endColumn = positiveInt(entry.span.endColumn);
          if (endLine) file.span.endLine = endLine;
          if (endColumn) file.span.endColumn = endColumn;
        }
      }
      files.push(file);
    }
    if (files.length) selection.sourceFiles = files;
  }

  const props = sanitizeProps(raw.props);
  if (props && Object.keys(props).length) selection.props = props;

  if (isPlainObject(raw.computedStyles)) {
    const styles: ComponentComputedStyles = {};
    for (const key of COMPUTED_STYLE_KEYS) {
      const value = raw.computedStyles[key];
      if (typeof value === 'string' && value.trim()) styles[key] = boundString(value, MAX_STYLE_VALUE);
    }
    if (Object.keys(styles).length) selection.computedStyles = styles;
  }

  if (isPlainObject(raw.rect)) {
    const rect = sanitizeRect(raw.rect);
    if (rect) selection.rect = rect;
  }

  if (typeof raw.parentComponent === 'string') selection.parentComponent = boundString(raw.parentComponent, 128);
  else if (raw.parentComponent === null) selection.parentComponent = null;

  if (Array.isArray(raw.childComponents)) {
    const children: string[] = [];
    for (const entry of raw.childComponents.slice(0, MAX_CHILD_COMPONENTS)) {
      if (typeof entry !== 'string') continue;
      const name = boundString(entry, 80);
      if (name && !children.includes(name)) children.push(name);
    }
    if (children.length) selection.childComponents = children;
  }

  if (typeof raw.textPreview === 'string') selection.textPreview = boundString(raw.textPreview, MAX_PREVIEW);
  if (typeof raw.domPath === 'string') selection.domPath = boundString(raw.domPath, MAX_DOM_PATH);

  if (Array.isArray(raw.themeTokens)) {
    const tokens: ThemeTokenRef[] = [];
    for (const entry of raw.themeTokens.slice(0, MAX_THEME_TOKENS)) {
      if (!isPlainObject(entry) || typeof entry.name !== 'string' || typeof entry.value !== 'string') continue;
      const name = boundString(entry.name, 80);
      const value = boundString(entry.value, MAX_STYLE_VALUE);
      if (name && value) tokens.push({ name, value });
    }
    if (tokens.length) selection.themeTokens = tokens;
  }

  if (typeof raw.sourceRevision === 'string') {
    const revision = boundString(raw.sourceRevision, 80);
    if (revision) selection.sourceRevision = revision;
  }

  const size = serializedSize(selection);
  if (size === null || size > MAX_SELECTION_BYTES) return null;
  return selection;
}

/* -------------------------------------------------------------------------- */
/* Source mapping (existing component files only)                             */
/* -------------------------------------------------------------------------- */

function escapeRegExp(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function indexToSpan(content: string, index: number, length: number): ComponentSourceSpan | undefined {
  if (index < 0) return undefined;
  const before = content.slice(0, index);
  const line = before.split('\n').length;
  const lastBreak = before.lastIndexOf('\n');
  const column = index - lastBreak;
  const matched = content.slice(index, index + Math.max(1, length));
  const matchedLines = matched.split('\n');
  const endLine = line + matchedLines.length - 1;
  const endColumn =
    matchedLines.length > 1 ? matchedLines[matchedLines.length - 1].length + 1 : column + Math.max(0, length);
  return { line, column, endLine, endColumn };
}

function findInContent(content: string, pattern: string | RegExp): { index: number; length: number } | null {
  if (typeof pattern === 'string') {
    const index = content.indexOf(pattern);
    return index === -1 ? null : { index, length: pattern.length };
  }
  const match = pattern.exec(content);
  return match ? { index: match.index, length: match[0].length } : null;
}

interface SelectionTokens {
  id?: string;
  classes: string[];
  tag: string;
}

function selectionTokens(selection: ComponentElementSelection): SelectionTokens {
  const id = /#([A-Za-z_][\w-]*)/.exec(selection.selector)?.[1];
  const classes = Array.from(selection.selector.matchAll(/\.([A-Za-z_][\w-]*)/g))
    .map((match) => match[1])
    .filter((name) => name && !name.startsWith('haru-inspector'))
    .slice(0, 3);
  return { id, classes, tag: selection.tag.toLowerCase() };
}

function findSourceMatch(
  path: string,
  content: string,
  tokens: SelectionTokens,
): { span?: ComponentSourceSpan; match: ComponentSourceFile['match'] } | null {
  const ext = path.slice(path.lastIndexOf('.')).toLowerCase();
  const tries: { pattern: string | RegExp; match: ComponentSourceFile['match'] }[] = [];

  if (ext === '.css') {
    if (tokens.id) tries.push({ pattern: `#${tokens.id}`, match: 'style' });
    for (const cls of tokens.classes) tries.push({ pattern: `.${cls}`, match: 'style' });
  } else {
    if (tokens.id) {
      tries.push({ pattern: new RegExp(`id\\s*=\\s*["']${escapeRegExp(tokens.id)}["']`), match: 'element' });
    }
    for (const cls of tokens.classes) {
      tries.push({
        pattern: new RegExp(`(?:class|className)\\s*=\\s*["'][^"']*\\b${escapeRegExp(cls)}\\b`),
        match: 'element',
      });
    }
    if (tokens.tag && (ext === '.html' || ext === '.htm' || ext === '.tsx' || ext === '.jsx')) {
      tries.push({ pattern: new RegExp(`<${escapeRegExp(tokens.tag)}\\b`, 'i'), match: 'element' });
    }
  }

  for (const attempt of tries) {
    const hit = findInContent(content, attempt.pattern);
    if (hit) return { span: indexToSpan(content, hit.index, hit.length), match: attempt.match };
  }
  return null;
}

/**
 * Best-effort source map for a selection using the files the preview was built
 * from. Spans are only reported when an id/class/tag match is found; otherwise
 * the entry file is returned without a span.
 */
export function mapSelectionToSourceFiles(
  selection: ComponentElementSelection,
  files: readonly { path: string; content: string }[],
): ComponentSourceFile[] {
  if (!files.length) return [];
  const tokens = selectionTokens(selection);
  const out: ComponentSourceFile[] = [];
  const seen = new Set<string>();

  for (const file of files.slice(0, MAX_SOURCE_FILES)) {
    if (!file || typeof file.path !== 'string' || typeof file.content !== 'string') continue;
    const path = file.path.replace(/\\/g, '/');
    if (seen.has(path)) continue;
    const found = findSourceMatch(path, file.content, tokens);
    if (!found) continue;
    seen.add(path);
    out.push({ path, span: found.span, match: found.match });
    if (out.length >= MAX_SOURCE_FILES) break;
  }

  if (!out.length) {
    const entry = files.find((file) => /\.(?:html?|tsx|jsx)$/i.test(file.path)) ?? files[0];
    if (entry) out.push({ path: entry.path.replace(/\\/g, '/'), match: 'entry' });
  }
  return out;
}

/** Deterministic FNV-1a revision over path + content, stable across runs. */
export function computeSourceRevision(files: readonly { path: string; content?: string }[]): string {
  let hash = 0x811c9dc5;
  const feed = (text: string) => {
    for (let i = 0; i < text.length; i += 1) {
      hash ^= text.charCodeAt(i);
      hash = Math.imul(hash, 0x01000193) >>> 0;
    }
  };
  for (const file of [...files].sort((a, b) => a.path.localeCompare(b.path))) {
    feed(file.path.replace(/\\/g, '/'));
    feed('\u0000');
    feed(file.content ?? '');
    feed('\u0000');
  }
  return `fnv1a-${(hash >>> 0).toString(16).padStart(8, '0')}`;
}

/* -------------------------------------------------------------------------- */
/* Active theme tokens                                                        */
/* -------------------------------------------------------------------------- */

export const THEME_TOKEN_NAMES = [
  '--bg-deep',
  '--bg-surface',
  '--bg-base',
  '--bg-panel',
  '--text-main',
  '--text-dim',
  '--text-muted',
  '--text-faint',
  '--accent',
  '--accent-soft',
  '--accent-ink',
  '--border-subtle',
  '--border',
  '--border-accent',
  '--overlay-hover',
  '--overlay-active',
  '--overlay-pressed',
  '--error',
  '--warning',
  '--success',
  '--font-sans',
  '--font-mono',
  '--radius-sm',
  '--radius-md',
  '--radius-lg',
] as const;

/**
 * Resolve a small, bounded set of design tokens from the active theme.
 * `read` is injectable so this stays testable without a live stylesheet.
 */
export function resolveThemeTokens(read?: (name: string) => string): ThemeTokenRef[] {
  const reader =
    read ??
    (typeof window !== 'undefined' && typeof getComputedStyle === 'function'
      ? (name: string) => getComputedStyle(document.documentElement).getPropertyValue(name)
      : () => '');
  const tokens: ThemeTokenRef[] = [];
  for (const name of THEME_TOKEN_NAMES) {
    let value = '';
    try {
      value = String(reader(name) ?? '').trim();
    } catch {
      value = '';
    }
    if (!value) continue;
    tokens.push({ name, value: boundString(value, MAX_STYLE_VALUE) });
    if (tokens.length >= MAX_THEME_TOKENS) break;
  }
  return tokens;
}

/* -------------------------------------------------------------------------- */
/* Enrichment & attach                                                        */
/* -------------------------------------------------------------------------- */

/**
 * Merge parent-known context into a sanitized selection: component identity,
 * source mapping/revision and the active theme tokens.
 */
export function enrichComponentSelection(
  selection: ComponentElementSelection,
  context: ComponentSelectionContext = {},
): ComponentElementSelection {
  const next: ComponentElementSelection = { ...selection };
  if (context.componentId) next.componentId = boundString(context.componentId, 128);
  if (context.componentName) next.componentName = boundString(context.componentName, 128);

  if (context.files?.length) {
    next.sourceFiles = mapSelectionToSourceFiles(selection, context.files);
    next.sourceRevision = context.sourceRevision ?? computeSourceRevision(context.files);
  } else if (context.sourceRevision) {
    next.sourceRevision = context.sourceRevision;
  }

  const tokens = context.themeTokens ?? resolveThemeTokens();
  if (tokens.length) next.themeTokens = tokens;
  else delete next.themeTokens;

  if (!next.parentComponent && context.componentName) {
    next.parentComponent = boundString(context.componentName, 128);
  }
  if (!next.textPreview) next.textPreview = boundString(selection.text, MAX_PREVIEW);
  if (!next.domPath) next.domPath = boundString(selection.selector, MAX_DOM_PATH);

  return next;
}

/** Compact multi-line summary attached to the composer / agent context. */
export function summarizePrototypeSelection(selection: ComponentElementSelection): string {
  const lines: string[] = [];
  const scope = [selection.componentName, selection.componentId ? `(${selection.componentId})` : '']
    .filter(Boolean)
    .join(' ');
  lines.push(`Prototype selection · ${scope || 'component'} · ${selection.selector}`);

  const source = selection.sourceFiles
    ?.map((file) => (file.span ? `${file.path}:${file.span.line}:${file.span.column}` : file.path))
    .join(', ');
  if (source) lines.push(`source: ${source}`);
  if (selection.sourceRevision) lines.push(`revision: ${selection.sourceRevision}`);

  const preview = selection.textPreview || selection.text;
  if (preview) lines.push(`text: "${preview}"`);
  if (selection.domPath && selection.domPath !== selection.selector) lines.push(`dom: ${selection.domPath}`);
  if (selection.rect) {
    lines.push(`rect: ${selection.rect.width}×${selection.rect.height} @ ${selection.rect.x},${selection.rect.y}`);
  }

  const styles = selection.computedStyles
    ? Object.entries(selection.computedStyles)
        .slice(0, 8)
        .map(([key, value]) => `${key}=${value}`)
        .join('; ')
    : '';
  if (styles) lines.push(`styles: ${styles}`);

  if (selection.parentComponent) lines.push(`parent: ${selection.parentComponent}`);
  if (selection.childComponents?.length) lines.push(`children: ${selection.childComponents.join(', ')}`);

  const props = selection.props
    ? Object.entries(selection.props)
        .slice(0, 8)
        .map(([key, value]) => `${key}=${JSON.stringify(value)}`)
        .join('; ')
    : '';
  if (props) lines.push(`props: ${props}`);

  if (selection.themeTokens?.length) {
    lines.push(
      `theme: ${selection.themeTokens
        .slice(0, 6)
        .map((token) => `${token.name}=${token.value}`)
        .join('; ')}`,
    );
  }

  return boundString(lines.join('\n'), 1400);
}

export interface PrototypeSelectionDetail {
  /** The same text sent through the legacy composer quote path. */
  text: string;
  /** Structured, human-readable selection summary. */
  summary: string;
  componentTitle: string;
  componentId?: string;
  componentName?: string;
  location?: string;
  nonce: number;
  selection: ComponentElementSelection;
}

/**
 * Explicit "Attach to agent" action. Emits ONE structured context event on
 * `haru:prototype-selection` and the same summary through the existing
 * `haru:composer-quote` path. It never sends the message.
 */
export function emitPrototypeSelection(
  componentTitle: string,
  location: string | undefined,
  selection: ComponentElementSelection,
): PrototypeSelectionDetail {
  const summary = summarizePrototypeSelection(selection);
  const detail: PrototypeSelectionDetail = {
    text: summary,
    summary,
    componentTitle,
    componentId: selection.componentId,
    componentName: selection.componentName,
    location,
    nonce: Date.now(),
    selection,
  };
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new CustomEvent<PrototypeSelectionDetail>(HARU_PROTOTYPE_SELECTION_EVENT, { detail }));
    window.dispatchEvent(
      new CustomEvent<ComposerElementQuoteDetail>(HARU_COMPOSER_QUOTE_EVENT, {
        detail: {
          text: summary,
          selector: selection.selector,
          componentTitle,
          location,
        },
      }),
    );
  }
  return detail;
}

/* -------------------------------------------------------------------------- */
/* postMessage trust                                                          */
/* -------------------------------------------------------------------------- */

/** The concrete origin of the preview document, when the src has one. */
export function expectedIframeOrigin(iframe: HTMLIFrameElement | null): string | null {
  const src = iframe?.getAttribute('src') ?? '';
  if (!src) return null;
  try {
    const url = new URL(src, 'http://localhost');
    if (url.protocol === 'http:' || url.protocol === 'https:') return url.origin;
  } catch {
    /* malformed src - fall through */
  }
  return null;
}

/**
 * A message is trusted only when it comes from THIS frame's window. A
 * sandboxed frame without `allow-same-origin` has an opaque origin reported as
 * `"null"`; in that case the contentWindow identity is the authoritative check.
 * When the browser reports a concrete origin it must match the frame's src.
 */
export function isTrustedPreviewMessage(
  event: Pick<MessageEvent, 'source' | 'origin'>,
  iframe: HTMLIFrameElement | null,
): boolean {
  if (!iframe || !iframe.contentWindow || event.source !== iframe.contentWindow) return false;
  const expected = expectedIframeOrigin(iframe);
  const origin = event.origin;
  if (origin && origin !== 'null' && expected && origin !== expected) return false;
  return true;
}

/* -------------------------------------------------------------------------- */
/* Prompt formatting (kept for existing callers)                              */
/* -------------------------------------------------------------------------- */

/**
 * Format queued element comments into an actionable change request for HARU chat.
 */
export function formatComponentCommentsPrompt(
  componentTitle: string,
  location: string | undefined,
  comments: ComponentElementComment[],
): string {
  const header = location
    ? `Please update the "${componentTitle}" component at ${location} with these targeted element changes:`
    : `Please update the "${componentTitle}" component with these targeted element changes:`;
  const lines = comments.map((item, idx) => {
    const snippet = item.selection.text ? ` (text: "${item.selection.text}")` : '';
    return `${idx + 1}. \`${item.selection.selector}\`${snippet}: ${item.comment.trim()}`;
  });
  return `${header}\n\n${lines.join('\n')}`;
}
