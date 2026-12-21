/**
 * Card-diagram layout: a compact document of nodes (tables, services, modules)
 * and edges laid out as cards and routed arrows, emitted as an Excalidraw
 * scene so it renders with the same viewer as any `.excalidraw` file.
 *
 * The same document shape covers a database (nodes = tables, items =
 * columns) and a generic system diagram (nodes = boxes, items = bullet rows),
 * so one layout engine serves both the `diagram` agent tool and hand-written
 * chat blocks.
 */

import {
  measureText,
  parseDiagramJson,
  textLineHeight,
  type ExcalidrawElement,
} from './scene';

export interface DiagramItem {
  label: string;
  meta?: string;
  badges?: string[];
}

export interface DiagramNode {
  id: string;
  label: string;
  items?: DiagramItem[];
}

export interface DiagramEdge {
  from: string;
  to: string;
  label?: string;
}

export interface DiagramDocument {
  kind?: string;
  title?: string;
  caption?: string;
  source?: string;
  nodes: DiagramNode[];
  edges: DiagramEdge[];
  notes: string[];
}

export interface CardScene {
  elements: ExcalidrawElement[];
  width: number;
  height: number;
}

const CARD_MIN_W = 180;
const CARD_MAX_W = 320;
const CARD_PAD = 12;
const HEADER_H = 34;
const ROW_H = 22;
const BODY_PAD = 8;
const GUTTER_X = 28;
const GUTTER_Y = 46;
const CANVAS_PAD = 18;
const DEFAULT_MAX_W = 1080;

const HEAD_SIZE = 12.5;
const ROW_SIZE = 11.5;
const META_SIZE = 10;

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function str(value: unknown): string | undefined {
  return typeof value === 'string' && value.trim() ? value.trim() : undefined;
}

function itemFrom(raw: unknown): DiagramItem | null {
  if (typeof raw === 'string') return { label: raw };
  const rec = asRecord(raw);
  if (!rec) return null;
  const label = str(rec.label) ?? str(rec.name) ?? str(rec.column) ?? str(rec.title);
  if (!label) return null;
  const badges = Array.isArray(rec.badges)
    ? rec.badges.map(String).filter(Boolean)
    : typeof rec.badge === 'string'
      ? [rec.badge]
      : undefined;
  return {
    label,
    meta: str(rec.meta) ?? str(rec.type) ?? str(rec.detail),
    badges: badges && badges.length > 0 ? badges : undefined,
  };
}

function nodeFrom(raw: unknown, index: number): DiagramNode | null {
  const rec = asRecord(raw);
  if (!rec) return null;
  const label = str(rec.label) ?? str(rec.name) ?? str(rec.title) ?? str(rec.id);
  if (!label) return null;
  const id = str(rec.id) ?? str(rec.name) ?? `node-${index + 1}`;
  const rawItems = Array.isArray(rec.items)
    ? rec.items
    : Array.isArray(rec.columns)
      ? rec.columns
      : Array.isArray(rec.fields)
        ? rec.fields
        : [];
  return {
    id,
    label,
    items: rawItems.map(itemFrom).filter((item): item is DiagramItem => Boolean(item)),
  };
}

function edgeFrom(raw: unknown): DiagramEdge | null {
  const rec = asRecord(raw);
  if (!rec) return null;
  const from = str(rec.from) ?? str(rec.from_table) ?? str(rec.source) ?? str(rec.parent);
  const to = str(rec.to) ?? str(rec.to_table) ?? str(rec.target) ?? str(rec.child);
  if (!from || !to) return null;
  const label = str(rec.label) ?? str(rec.relation) ?? str(rec.cardinality);
  return label ? { from, to, label } : { from, to };
}

/**
 * Accept the document shapes models actually write: `{nodes, edges}`,
 * `{tables, relations}` (database aliases), or a JSON string of either.
 */
export function normalizeDiagramDocument(raw: unknown): DiagramDocument | null {
  const value = typeof raw === 'string' ? parseDiagramJson(raw) : raw;
  const rec = asRecord(value);
  if (!rec) return null;
  const rawNodes = Array.isArray(rec.nodes)
    ? rec.nodes
    : Array.isArray(rec.tables)
      ? rec.tables
      : Array.isArray(rec.entities)
        ? rec.entities
        : null;
  if (!rawNodes) return null;
  const nodes = rawNodes.map(nodeFrom).filter((node): node is DiagramNode => Boolean(node));
  if (nodes.length === 0) return null;
  const rawEdges = Array.isArray(rec.edges)
    ? rec.edges
    : Array.isArray(rec.relations)
      ? rec.relations
      : Array.isArray(rec.links)
        ? rec.links
        : [];
  const edges = rawEdges.map(edgeFrom).filter((edge): edge is DiagramEdge => Boolean(edge));
  const notes = Array.isArray(rec.notes) ? rec.notes.map(String).filter(Boolean) : [];
  return {
    kind: str(rec.kind),
    title: str(rec.title) ?? str(rec.name),
    caption: str(rec.caption) ?? str(rec.explanation) ?? str(rec.summary),
    source: str(rec.source),
    nodes,
    edges,
    notes,
  };
}

function slug(value: string): string {
  return value
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 40) || 'x';
}

/** Match an edge reference to a node id, tolerating `table:` prefixes and labels. */
function resolveNode(nodes: DiagramNode[], ref: string): DiagramNode | undefined {
  const needle = ref.trim().toLowerCase();
  return (
    nodes.find((node) => node.id.toLowerCase() === needle) ??
    nodes.find((node) => node.id.toLowerCase() === `table:${needle}`) ??
    nodes.find((node) => node.id.toLowerCase().replace(/^table:/, '') === needle.replace(/^table:/, '')) ??
    nodes.find((node) => node.label.toLowerCase() === needle)
  );
}

function cardWidth(node: DiagramNode): number {
  let width = measureText(node.label, HEAD_SIZE) + CARD_PAD * 2;
  for (const item of node.items ?? []) {
    const meta = metaLine(item);
    width = Math.max(
      width,
      measureText(item.label, ROW_SIZE) + (meta ? measureText(meta, META_SIZE) + 24 : 0) + CARD_PAD * 2,
    );
  }
  return Math.max(CARD_MIN_W, Math.min(CARD_MAX_W, Math.round(width)));
}

function metaLine(item: DiagramItem): string {
  const parts = [item.meta, ...(item.badges ?? [])].filter(Boolean);
  return parts.join(' · ');
}

function cardHeight(node: DiagramNode): number {
  return HEADER_H + (node.items?.length ?? 0) * ROW_H + BODY_PAD;
}

interface PlacedCard {
  node: DiagramNode;
  x: number;
  y: number;
  width: number;
  height: number;
}

function packCards(nodes: DiagramNode[], maxWidth: number): { placed: PlacedCard[]; width: number; height: number } {
  const placed: PlacedCard[] = [];
  let x = 0;
  let y = 0;
  let rowHeight = 0;
  let widest = 0;
  for (const node of nodes) {
    const width = cardWidth(node);
    const height = cardHeight(node);
    if (x > 0 && x + width > maxWidth) {
      x = 0;
      y += rowHeight + GUTTER_Y;
      rowHeight = 0;
    }
    placed.push({ node, x, y, width, height });
    widest = Math.max(widest, x + width);
    x += width + GUTTER_X;
    rowHeight = Math.max(rowHeight, height);
  }
  return { placed, width: widest, height: y + rowHeight };
}

function text(
  id: string,
  value: string,
  x: number,
  y: number,
  fontSize: number,
  role: string,
  extra: Partial<ExcalidrawElement> = {},
): ExcalidrawElement {
  return {
    id,
    type: 'text',
    x,
    y,
    width: measureText(value, fontSize),
    height: textLineHeight(fontSize),
    text: value,
    fontSize,
    customData: { role },
    ...extra,
  };
}

function arrow(
  id: string,
  x: number,
  y: number,
  points: Array<[number, number]>,
  role: string,
): ExcalidrawElement {
  const xs = points.map((point) => point[0]);
  const ys = points.map((point) => point[1]);
  return {
    id,
    type: 'arrow',
    x,
    y,
    width: Math.max(...xs) - Math.min(0, ...xs),
    height: Math.max(...ys) - Math.min(0, ...ys),
    points,
    strokeWidth: 1.4,
    endArrowhead: 'arrow',
    customData: { role },
  };
}

function blocks(card: PlacedCard, from: PlacedCard, to: PlacedCard, horizontal: boolean, line: number): boolean {
  if (card === from || card === to) return false;
  if (horizontal) {
    const x1 = Math.min(from.x + from.width, to.x);
    const x2 = Math.max(from.x, to.x + to.width);
    return line > card.y && line < card.y + card.height && Math.max(x1, card.x) < Math.min(x2, card.x + card.width);
  }
  const y1 = Math.min(from.y + from.height, to.y);
  const y2 = Math.max(from.y, to.y + to.height);
  return line > card.x && line < card.x + card.width && Math.max(y1, card.y) < Math.min(y2, card.y + card.height);
}

function anchorFor(from: PlacedCard, to: PlacedCard) {
  const fcx = from.x + from.width / 2;
  const fcy = from.y + from.height / 2;
  const tcx = to.x + to.width / 2;
  const tcy = to.y + to.height / 2;
  const dx = tcx - fcx;
  const dy = tcy - fcy;
  if (Math.abs(dx) >= Math.abs(dy)) {
    return {
      start: { x: dx >= 0 ? from.x + from.width : from.x, y: fcy },
      end: { x: dx >= 0 ? to.x : to.x + to.width, y: tcy },
      axis: 'h' as const,
    };
  }
  return {
    start: { x: fcx, y: dy >= 0 ? from.y + from.height : from.y },
    end: { x: tcx, y: dy >= 0 ? to.y : to.y + to.height },
    axis: 'v' as const,
  };
}

/** Lay out a card document into an Excalidraw scene. Deterministic. */
export function buildCardScene(raw: unknown, options: { maxWidth?: number } = {}): CardScene {
  const doc = normalizeDiagramDocument(raw);
  if (!doc) return { elements: [], width: 0, height: 0 };
  const maxWidth = Math.max(420, options.maxWidth ?? DEFAULT_MAX_W);

  const elements: ExcalidrawElement[] = [];
  // The title lives in the viewer header, not inside the drawing, so it is
  // never duplicated and stays readable at narrow widths.
  const top = CANVAS_PAD;

  const { placed, width } = packCards(doc.nodes, maxWidth - CANVAS_PAD * 2);

  const byNode = new Map<string, PlacedCard>();
  for (const card of placed) {
    const { node } = card;
    byNode.set(node.id, card);
    const key = slug(node.id);
    const x = card.x + CANVAS_PAD;
    const y = card.y + top;

    elements.push({
      id: `card-${key}`,
      type: 'rectangle',
      x,
      y,
      width: card.width,
      height: card.height,
      roundness: { type: 3 },
      customData: { role: 'card' },
    });
    elements.push({
      id: `card-head-${key}`,
      type: 'rectangle',
      x,
      y,
      width: card.width,
      height: HEADER_H,
      roundness: { type: 3 },
      customData: { role: 'card-head' },
    });
    elements.push(text(`card-title-${key}`, node.label, x + CARD_PAD, y + 10, HEAD_SIZE, 'card-title', { width: card.width - CARD_PAD * 2 }));

    (node.items ?? []).forEach((item, index) => {
      const rowY = y + HEADER_H + index * ROW_H + 4;
      elements.push(text(`item-${key}-${index}`, item.label, x + CARD_PAD, rowY, ROW_SIZE, 'item-label'));
      const meta = metaLine(item);
      if (meta) {
        const metaWidth = measureText(meta, META_SIZE);
        elements.push(
          text(`item-meta-${key}-${index}`, meta, x + card.width - CARD_PAD - metaWidth, rowY + 1, META_SIZE, 'item-meta'),
        );
      }
    });
  }

  doc.edges.forEach((edge, index) => {
    const from = resolveNode(doc.nodes, edge.from);
    const to = resolveNode(doc.nodes, edge.to);
    if (!from || !to) return;
    const fromCard = byNode.get(from.id);
    const toCard = byNode.get(to.id);
    if (!fromCard || !toCard) return;
    const key = `edge-${index}-${slug(from.id)}-${slug(to.id)}`;
    if (edge.from === edge.to || fromCard === toCard) {
      const x = fromCard.x + CANVAS_PAD + fromCard.width;
      const y = fromCard.y + top + fromCard.height / 2;
      const loop = 42;
      elements.push(
        arrow(key, x, y, [[0, 0], [loop, 0], [loop, -loop], [-fromCard.width / 2, -loop], [-fromCard.width / 2, -fromCard.height / 2]], 'edge'),
      );
      return;
    }
    const { start, end, axis } = anchorFor(fromCard, toCard);
    let sx = start.x + CANVAS_PAD;
    let sy = start.y + top;
    let ex = end.x + CANVAS_PAD;
    let ey = end.y + top;
    let points: Array<[number, number]>;
    const horizontalLine = (sy + ey) / 2;
    const verticalLine = (sx + ex) / 2;
    const blocked =
      axis === 'h'
        ? placed.some((card) => blocks(card, fromCard, toCard, true, horizontalLine))
        : placed.some((card) => blocks(card, fromCard, toCard, false, verticalLine));
    if (blocked) {
      // Detour through the gutter below (horizontal edge) or right (vertical
      // edge) instead of drawing straight through an unrelated card.
      if (axis === 'h') {
        sx = fromCard.x + CANVAS_PAD + fromCard.width / 2;
        sy = fromCard.y + top + fromCard.height;
        ex = toCard.x + CANVAS_PAD + toCard.width / 2;
        ey = toCard.y + top + toCard.height;
        points = [[0, 0], [0, 22], [ex - sx, 22], [ex - sx, ey - sy]];
      } else {
        sx = fromCard.x + CANVAS_PAD + fromCard.width;
        sy = fromCard.y + top + fromCard.height / 2;
        ex = toCard.x + CANVAS_PAD + toCard.width;
        ey = toCard.y + top + toCard.height / 2;
        points = [[0, 0], [22, 0], [22, ey - sy], [ex - sx, ey - sy]];
      }
    } else {
      points =
        axis === 'h'
          ? [[0, 0], [(ex - sx) / 2, 0], [(ex - sx) / 2, ey - sy], [ex - sx, ey - sy]]
          : [[0, 0], [0, (ey - sy) / 2], [ex - sx, (ey - sy) / 2], [ex - sx, ey - sy]];
    }
    elements.push(arrow(key, sx, sy, points, 'edge'));
    if (edge.label) {
      const midX = (sx + ex) / 2;
      const midY = blocked ? (axis === 'h' ? sy + 22 : sy + (ey - sy) / 2) : (sy + ey) / 2;
      elements.push(
        text(
          `${key}-label`,
          edge.label,
          midX - measureText(edge.label, META_SIZE) / 2,
          midY - 14,
          META_SIZE,
          'edge-label',
        ),
      );
    }
  });

  const height = top + placed.reduce((max, card) => Math.max(max, card.y + card.height), 0) + CANVAS_PAD;
  return { elements, width: width + CANVAS_PAD * 2, height };
}
