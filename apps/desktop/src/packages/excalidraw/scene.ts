/**
 * Excalidraw scene parsing and measuring.
 *
 * A scene is the JSON Excalidraw itself writes
 * (`{ type: 'excalidraw', elements, appState, files }`), a bare `elements`
 * array, or our own card document (see `cardDiagram.ts`). Everything here is
 * pure and tolerant: a scene is model-authored content, so one malformed
 * element is dropped instead of blanking the diagram.
 */

export interface ExcalidrawCustomData {
  /** Semantic role for our own generated elements (table-card, edge, ...). */
  role?: string;
  [key: string]: unknown;
}

export interface ExcalidrawElement {
  id: string;
  type: string;
  x: number;
  y: number;
  width: number;
  height: number;
  angle?: number;
  strokeColor?: string;
  backgroundColor?: string;
  fillStyle?: string;
  strokeWidth?: number;
  strokeStyle?: string;
  roughness?: number;
  opacity?: number;
  seed?: number;
  text?: string;
  fontSize?: number;
  fontFamily?: number;
  textAlign?: string;
  verticalAlign?: string;
  roundness?: { type?: number } | null;
  boundElements?: Array<{ id?: string; type?: string }> | null;
  containerId?: string | null;
  startBinding?: { elementId?: string } | null;
  endBinding?: { elementId?: string } | null;
  startArrowhead?: string | null;
  endArrowhead?: string | null;
  points?: Array<[number, number]>;
  isDeleted?: boolean;
  groupIds?: string[];
  customData?: ExcalidrawCustomData;
}

export interface ExcalidrawScene {
  elements: ExcalidrawElement[];
  appState?: Record<string, unknown>;
}

export interface DiagramBounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

const SHAPE_TYPES = new Set(['rectangle', 'ellipse', 'diamond']);
const LINEAR_TYPES = new Set(['arrow', 'line']);

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function num(value: unknown, fallback = 0): number {
  return typeof value === 'number' && Number.isFinite(value) ? value : fallback;
}

function str(value: unknown): string | undefined {
  return typeof value === 'string' && value.length > 0 ? value : undefined;
}

function unbracket(json: string): string {
  const start = json.indexOf('{');
  const arrayStart = json.indexOf('[');
  const first = arrayStart !== -1 && (start === -1 || arrayStart < start) ? arrayStart : start;
  const end = json.lastIndexOf('}');
  const arrayEnd = json.lastIndexOf(']');
  const last = arrayEnd !== -1 && arrayEnd > end ? arrayEnd : end;
  if (first === -1 || last <= first) return json;
  return json.slice(first, last + 1);
}

/** Parse JSON text, tolerating a trailing comma or surrounding prose. */
export function parseDiagramJson(text: string): unknown {
  const trimmed = text.trim();
  if (!trimmed) return null;
  try {
    return JSON.parse(trimmed);
  } catch {
    try {
      return JSON.parse(unbracket(trimmed));
    } catch {
      const relaxed = unbracket(trimmed).replace(/,\s*([}\]])/g, '$1');
      try {
        return JSON.parse(relaxed);
      } catch {
        return null;
      }
    }
  }
}

function normalizeElement(raw: unknown): ExcalidrawElement | null {
  const rec = asRecord(raw);
  if (!rec) return null;
  const id = str(rec.id);
  const type = str(rec.type);
  if (!id || !type || rec.isDeleted === true) return null;
  const points = Array.isArray(rec.points)
    ? rec.points
        .filter((point): point is [number, number] => Array.isArray(point) && point.length >= 2)
        .map((point) => [num(point[0]), num(point[1])] as [number, number])
    : undefined;
  return {
    id,
    type,
    x: num(rec.x),
    y: num(rec.y),
    width: num(rec.width),
    height: num(rec.height),
    angle: typeof rec.angle === 'number' ? rec.angle : undefined,
    strokeColor: str(rec.strokeColor),
    backgroundColor: str(rec.backgroundColor),
    fillStyle: str(rec.fillStyle),
    strokeWidth: typeof rec.strokeWidth === 'number' ? rec.strokeWidth : undefined,
    strokeStyle: str(rec.strokeStyle),
    roughness: typeof rec.roughness === 'number' ? rec.roughness : undefined,
    opacity: typeof rec.opacity === 'number' ? rec.opacity : undefined,
    seed: typeof rec.seed === 'number' ? rec.seed : undefined,
    text: typeof rec.text === 'string' ? rec.text : undefined,
    fontSize: typeof rec.fontSize === 'number' ? rec.fontSize : undefined,
    fontFamily: typeof rec.fontFamily === 'number' ? rec.fontFamily : undefined,
    textAlign: str(rec.textAlign),
    verticalAlign: str(rec.verticalAlign),
    roundness: asRecord(rec.roundness) as { type?: number } | undefined,
    boundElements: Array.isArray(rec.boundElements)
      ? (rec.boundElements
          .map((entry) => asRecord(entry))
          .filter((entry): entry is Record<string, unknown> => Boolean(entry))
          .map((entry) => ({ id: str(entry.id), type: str(entry.type) })))
      : null,
    containerId: str(rec.containerId) ?? null,
    startBinding: asRecord(rec.startBinding) as { elementId?: string } | null,
    endBinding: asRecord(rec.endBinding) as { elementId?: string } | null,
    startArrowhead: str(rec.startArrowhead) ?? null,
    endArrowhead: str(rec.endArrowhead) ?? null,
    points,
    groupIds: Array.isArray(rec.groupIds) ? rec.groupIds.filter((g): g is string => typeof g === 'string') : undefined,
    customData: asRecord(rec.customData) as ExcalidrawCustomData | undefined,
  };
}

export function elementsFrom(raw: unknown): ExcalidrawElement[] {
  if (!Array.isArray(raw)) return [];
  const seen = new Set<string>();
  const out: ExcalidrawElement[] = [];
  for (const entry of raw) {
    const element = normalizeElement(entry);
    if (!element || seen.has(element.id)) continue;
    seen.add(element.id);
    out.push(element);
  }
  return out;
}

/** Accept a scene object, a bare elements array, or a JSON string of either. */
export function parseScene(raw: unknown): ExcalidrawScene | null {
  const value = typeof raw === 'string' ? parseDiagramJson(raw) : raw;
  if (Array.isArray(value)) {
    const elements = elementsFrom(value);
    return elements.length > 0 ? { elements } : null;
  }
  const rec = asRecord(value);
  if (!rec) return null;
  if (Array.isArray(rec.elements)) {
    const elements = elementsFrom(rec.elements);
    if (elements.length === 0) return null;
    return { elements, appState: asRecord(rec.appState) ?? undefined };
  }
  if (rec.scene !== undefined) return parseScene(rec.scene);
  return null;
}

/**
 * Approximate text width. SVG has no synchronous measurement without a DOM, and
 * the layout must run in tests, so widths are estimated per glyph class and
 * kept slightly generous.
 */
export function measureText(text: string, fontSize = 14): number {
  let units = 0;
  for (const ch of text) {
    if (ch === ' ') units += 0.33;
    else if (ch === '\t') units += 1.32;
    else if ('iljtfIr.,:;!|\'`()[]{}'.includes(ch)) units += 0.34;
    else if ('mwMW@%'.includes(ch)) units += 0.95;
    else if (ch >= 'A' && ch <= 'Z') units += 0.68;
    else if (ch >= '0' && ch <= '9') units += 0.56;
    else units += 0.55;
  }
  return units * fontSize;
}

export function textLineHeight(fontSize = 14): number {
  return Math.round(fontSize * 1.25);
}

export function textHeight(text: string, fontSize = 14): number {
  return Math.max(1, text.split('\n').length) * textLineHeight(fontSize);
}

export function isShape(element: ExcalidrawElement): boolean {
  return SHAPE_TYPES.has(element.type);
}

export function isLinear(element: ExcalidrawElement): boolean {
  return LINEAR_TYPES.has(element.type);
}

/** Bounds of one element, including an arrow's point offsets. */
export function elementBounds(element: ExcalidrawElement): DiagramBounds {
  if (isLinear(element) && element.points && element.points.length > 0) {
    const xs = element.points.map((point) => point[0]);
    const ys = element.points.map((point) => point[1]);
    const minX = Math.min(0, ...xs);
    const minY = Math.min(0, ...ys);
    const maxX = Math.max(0, ...xs);
    const maxY = Math.max(0, ...ys);
    return {
      x: element.x + minX,
      y: element.y + minY,
      width: Math.max(1, maxX - minX),
      height: Math.max(1, maxY - minY),
    };
  }
  const width = element.type === 'text'
    ? Math.max(element.width, measureText(element.text ?? '', element.fontSize ?? 14))
    : element.width;
  const height = element.type === 'text'
    ? Math.max(element.height, textHeight(element.text ?? '', element.fontSize ?? 14))
    : element.height;
  return { x: element.x, y: element.y, width, height };
}

/** Union bounds of a scene, or null for an empty one. */
export function sceneBounds(elements: ExcalidrawElement[]): DiagramBounds | null {
  if (elements.length === 0) return null;
  let minX = Infinity;
  let minY = Infinity;
  let maxX = -Infinity;
  let maxY = -Infinity;
  for (const element of elements) {
    const bounds = elementBounds(element);
    minX = Math.min(minX, bounds.x);
    minY = Math.min(minY, bounds.y);
    maxX = Math.max(maxX, bounds.x + bounds.width);
    maxY = Math.max(maxY, bounds.y + bounds.height);
  }
  if (!Number.isFinite(minX)) return null;
  return { x: minX, y: minY, width: Math.max(1, maxX - minX), height: Math.max(1, maxY - minY) };
}

/** Deterministic rough seed per element id, so redraws never wobble. */
export function seedFor(id: string): number {
  let hash = 2166136261;
  for (let i = 0; i < id.length; i += 1) {
    hash ^= id.charCodeAt(i);
    hash = Math.imul(hash, 16777619);
  }
  return (hash >>> 0) % 2_147_483_647 || 1;
}
