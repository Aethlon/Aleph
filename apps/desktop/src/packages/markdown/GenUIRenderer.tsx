import { lazy, Suspense, useEffect, useId, useMemo, useRef, useState, type CSSProperties } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  ArrowRightIcon,
  CaretDownIcon as ArrowDown01Icon,
  CheckCircleIcon as CheckmarkCircle02Icon,
  CircleIcon,
  CodeIcon,
  CopyIcon as Copy01Icon,
  GitBranchIcon,
  PaintBrushIcon as PaintBoardIcon,
  CheckIcon as Tick02Icon,
  WarningIcon,
  XCircleIcon,
} from '@phosphor-icons/react';
import ComponentDiagram from '../../components/ComponentDiagram';
import { Loader } from '../motion';
import { MarkdownCode } from './MarkdownCode';
import { previewFilesFromCode } from './CodePreview';
import { TerminalOutput } from './TerminalOutput';
import { JsonViewer } from './JsonViewer';
import { copyText } from './copy';
import { RenderBoundary } from './ErrorBoundary';
import type { ComponentFile } from '../../lib/api/components';
import './genui.css';

// The diagram viewer pulls roughjs and the card layout; a prose turn never
// touches it, so it stays out of the synchronous markdown graph.
const ExcalidrawView = lazy(() => import('../excalidraw/ExcalidrawView'));

export type GenUiScalar = string | number | boolean;
export type GenUiVars = Record<string, GenUiScalar>;
export type GenUiTone = 'accent' | 'ok' | 'warn' | 'err';

export interface GenUiMetricItem {
  label: string;
  value: string;
  delta?: string;
  tone?: GenUiTone | string;
  progress?: number | string;
  max?: number;
}

export interface GenUiOption {
  label: string;
  value: GenUiScalar;
}

export interface GenUiPaletteOption {
  label: string;
  id?: string;
  accent: string;
  bg?: string;
  surface?: string;
  text?: string;
  radius?: number;
}

export interface GenUiControlItem {
  type: 'slider' | 'toggle' | 'select' | 'segmented' | 'number' | 'text' | 'palette';
  var: string;
  label: string;
  min?: number;
  max?: number;
  step?: number;
  unit?: string;
  placeholder?: string;
  options?: Array<GenUiOption | string>;
  palettes?: GenUiPaletteOption[];
}

export interface GenUiChartSeriesItem {
  label: string;
  value?: number | string;
  tone?: GenUiTone;
}

export interface GenUiTabItem {
  id: string;
  label: string;
  summary?: string;
  code?: string;
  language?: string;
  blocks?: GenUiBlock[];
}

export interface GenUiAccordionItem {
  title: string;
  summary?: string;
  body: string;
  badge?: string;
  open?: boolean;
}

export type GenUiCardTone = 'info' | 'success' | 'warning' | 'error' | 'default';

export interface GenUiCardItem {
  title: string;
  subtitle?: string;
  /** Long copy. `body` is accepted as the model-facing alias. */
  description?: string;
  body?: string;
  tone?: GenUiCardTone | string;
  badge?: string;
  tags?: string[];
  actionLabel?: string;
  actionPrompt?: string;
}

export interface GenUiNodeItem {
  id: string;
  label: string;
  role?: string;
  status?: GenUiTone | string;
  /** Optional sentence shown when the stage is expanded. */
  detail?: string;
  /** Optional identifier (file, symbol, event). Rendered in the mono face. */
  ref?: string;
}

export interface GenUiEdgeItem {
  from: string;
  to: string;
  label?: string;
}

export interface GenUiDiffLine {
  kind: 'add' | 'del' | 'ctx';
  code: string;
}

export interface GenUiChecklistItem {
  id: string;
  label: string;
  note?: string;
  done?: boolean;
}

export interface GenUiFormField {
  name: string;
  label: string;
  type: 'text' | 'textarea' | 'select' | 'chips';
  placeholder?: string;
  default?: string;
  options?: string[];
}

export interface GenUiActionButton {
  label: string;
  primary?: boolean;
  prompt?: string;
}

export type GenUiBlock =
  | { type: 'text'; body: string }
  | { type: 'metrics'; items: GenUiMetricItem[] }
  | { type: 'controls'; items: GenUiControlItem[] }
  | {
      type: 'chart';
      title?: string;
      kind?: 'bar' | 'line' | 'area' | 'donut';
      unit?: string;
      series: GenUiChartSeriesItem[];
    }
  | {
      type: 'theme-stage';
      heading?: string;
      description?: string;
      accentVar?: string;
      bgVar?: string;
      surfaceVar?: string;
      textVar?: string;
      radiusVar?: string;
      ctaLabel?: string;
      applyPrompt?: string;
    }
  | { type: 'tabs'; items: GenUiTabItem[] }
  | { type: 'accordion'; items: GenUiAccordionItem[] }
  | { type: 'cards' | 'carousel'; title?: string; items: GenUiCardItem[] }
  | { type: 'table'; columns: string[]; rows: Array<Array<string | number>> }
  | {
      type: 'flow' | 'diagram';
      title?: string;
      description?: string;
      /** `auto` keeps short chains horizontal on wide chat and always stacks
       *  them vertically on narrow chat. */
      direction?: 'auto' | 'horizontal' | 'vertical';
      nodes: GenUiNodeItem[];
      edges?: GenUiEdgeItem[];
    }
  | { type: 'diff'; file?: string; summary?: string; lines: GenUiDiffLine[] }
  | { type: 'checklist'; title?: string; items: GenUiChecklistItem[] }
  | { type: 'terminal'; command: string; output?: string; status?: 'ok' | 'err' | 'info' }
  | { type: 'code'; language?: string; code: string; title?: string }
  | { type: 'preview'; title?: string; files: ComponentFile[] }
  | { type: 'document'; heading: string; meta?: string; sections: Array<{ title: string; body: string }> }
  | { type: 'form'; fields: GenUiFormField[]; submitLabel?: string; promptTemplate?: string }
  | {
      type: 'excalidraw';
      title?: string;
      caption?: string;
      /** Excalidraw scene, elements array, or card document. */
      scene?: unknown;
      elements?: unknown[];
      /** Card document (`{nodes, edges}` / `{tables, relations}`). */
      document?: unknown;
      /** Inline card document fields, accepted in place of `document`. */
      nodes?: unknown[];
      edges?: unknown[];
      tables?: unknown[];
      relations?: unknown[];
      artifactId?: string;
    }
  | { type: 'actions'; buttons: GenUiActionButton[] };

export interface GenUiSpec {
  title: string;
  subtitle?: string;
  badge?: string;
  badgeTone?: GenUiTone | string;
  footer?: string;
  vars: GenUiVars;
  blocks: GenUiBlock[];
  /** Short lines for blocks that were skipped (unknown type, too large). */
  notes?: string[];
}

const CHART_COLORS = [
  'var(--accent)',
  'var(--success)',
  'var(--warning)',
  'var(--info, var(--accent))',
  'var(--error)',
];

/**
 * Payload caps. The spec is model output: a runaway widget must degrade to the
 * fenced source, not mount thousands of blocks. Truncated blocks stay visible
 * through the raw-source toggle.
 */
export const MAX_GENUI_SOURCE_CHARS = 200_000;
export const MAX_GENUI_BLOCKS = 60;
/**
 * A preview block mounts a live iframe, so one inline document is capped
 * tighter than the whole spec. The spec cap above still bounds every block.
 */
export const MAX_PREVIEW_CODE_CHARS = 128_000;
/** Bound the number of live preview frames one widget may mount. */
export const MAX_GENUI_PREVIEWS = 4;
/** A card block is a glance, not a document: bound the list and every label. */
export const MAX_GENUI_CARDS = 12;
export const MAX_GENUI_CARD_TEXT = 600;
export const MAX_GENUI_CARD_TAGS = 6;

const KNOWN_BLOCK_TYPES = new Set<string>([
  'text',
  'metrics',
  'controls',
  'chart',
  'theme-stage',
  'tabs',
  'accordion',
  'cards',
  'carousel',
  'table',
  'flow',
  'diagram',
  'diff',
  'checklist',
  'terminal',
  'code',
  'preview',
  'document',
  'form',
  'excalidraw',
  'actions',
]);

function stripTrailingCommas(json: string): string {
  return json.replace(/,\s*([}\]])/g, '$1');
}

function asRecord(value: unknown): Record<string, unknown> | null {
  return value && typeof value === 'object' && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function toVars(raw: unknown): GenUiVars {
  const rec = asRecord(raw);
  if (!rec) return {};
  const out: GenUiVars = {};
  for (const [k, v] of Object.entries(rec)) {
    if (typeof v === 'string' || typeof v === 'number' || typeof v === 'boolean') {
      out[k] = v;
    }
  }
  return out;
}

function normalizeShorthandBlocks(root: Record<string, unknown>): GenUiBlock[] {
  const blocks: GenUiBlock[] = [];
  if (Array.isArray(root.metrics)) {
    blocks.push({ type: 'metrics', items: root.metrics as GenUiMetricItem[] });
  }
  const controls = Array.isArray(root.controls)
    ? root.controls
    : Array.isArray(root.sliders)
      ? (root.sliders as Record<string, unknown>[]).map((s) => ({ type: 'slider', ...s }))
      : null;
  if (controls) {
    blocks.push({ type: 'controls', items: controls as GenUiControlItem[] });
  }
  if (asRecord(root.themeStage) || asRecord(root.theme)) {
    const t = (asRecord(root.themeStage) ?? asRecord(root.theme)) as Record<string, unknown>;
    blocks.push({ type: 'theme-stage', ...t } as GenUiBlock);
  }
  if (Array.isArray(root.series) || asRecord(root.chart)) {
    const ch = asRecord(root.chart) ?? { kind: root.chartKind ?? 'bar', series: root.series };
    if (Array.isArray(ch.series)) {
      blocks.push({ type: 'chart', ...ch } as GenUiBlock);
    }
  }
  if (Array.isArray(root.tabs)) {
    blocks.push({ type: 'tabs', items: root.tabs as GenUiTabItem[] });
  }
  if (Array.isArray(root.accordion)) {
    blocks.push({ type: 'accordion', items: root.accordion as GenUiAccordionItem[] });
  }
  if (Array.isArray(root.cards)) {
    blocks.push({ type: 'cards', items: root.cards as GenUiCardItem[] });
  }
  if (Array.isArray(root.carousel)) {
    blocks.push({ type: 'carousel', items: root.carousel as GenUiCardItem[] });
  }
  if (Array.isArray(root.columns) && Array.isArray(root.rows)) {
    blocks.push({
      type: 'table',
      columns: root.columns.map(String),
      rows: root.rows as Array<Array<string | number>>,
    });
  }
  if (Array.isArray(root.nodes)) {
    blocks.push({
      type: 'flow',
      nodes: root.nodes as GenUiNodeItem[],
      edges: Array.isArray(root.edges) ? (root.edges as GenUiEdgeItem[]) : undefined,
    });
  }
  if (Array.isArray(root.lines)) {
    blocks.push({
      type: 'diff',
      file: typeof root.file === 'string' ? root.file : undefined,
      lines: root.lines as GenUiDiffLine[],
    });
  }
  if (Array.isArray(root.checklist)) {
    blocks.push({ type: 'checklist', items: root.checklist as GenUiChecklistItem[] });
  }
  if (typeof root.command === 'string') {
    blocks.push({
      type: 'terminal',
      command: root.command,
      output: typeof root.output === 'string' ? root.output : undefined,
      status: root.status === 'err' || root.status === 'info' ? root.status : 'ok',
    });
  }
  if (Array.isArray(root.files)) {
    blocks.push({ type: 'preview', files: root.files as ComponentFile[] });
  }
  if (Array.isArray(root.fields)) {
    blocks.push({
      type: 'form',
      fields: root.fields as GenUiFormField[],
      submitLabel: typeof root.submitLabel === 'string' ? root.submitLabel : undefined,
      promptTemplate: typeof root.promptTemplate === 'string' ? root.promptTemplate : undefined,
    });
  }
  if (Array.isArray(root.actions)) {
    blocks.push({ type: 'actions', buttons: root.actions as GenUiActionButton[] });
  }
  const excalidraw = asRecord(root.excalidraw);
  if (excalidraw) {
    blocks.push({ type: 'excalidraw', ...excalidraw } as GenUiBlock);
  } else if (Array.isArray(root.elements) || root.scene !== undefined) {
    // A raw `.excalidraw` scene pasted into a genui fence.
    blocks.push({
      type: 'excalidraw',
      elements: Array.isArray(root.elements) ? root.elements : undefined,
      scene: root.scene,
      title: typeof root.title === 'string' ? root.title : undefined,
      caption: typeof root.caption === 'string' ? root.caption : undefined,
    });
  } else if (Array.isArray(root.tables)) {
    // Database aliases: `{tables, relations}` is a card document.
    blocks.push({
      type: 'excalidraw',
      tables: root.tables,
      relations: Array.isArray(root.relations) ? root.relations : undefined,
      title: typeof root.title === 'string' ? root.title : undefined,
    });
  }
  return blocks;
}

/**
 * A block is only renderable when the arrays its renderer maps over actually
 * exist. The parser receives model output, so a typed-looking object can be
 * missing everything; dropping it beats throwing during render.
 */
export function isRenderableBlock(value: unknown): value is GenUiBlock {
  const block = asRecord(value);
  if (!block || typeof block.type !== 'string') return false;
  const array = (key: string) => Array.isArray(block[key]);
  switch (block.type) {
    case 'text':
      return typeof block.body === 'string';
    case 'metrics':
    case 'controls':
    case 'tabs':
    case 'accordion':
    case 'checklist':
      return array('items');
    case 'cards':
    case 'carousel':
      // `cards` is the shape models actually write: {type:'cards', cards:[…]}.
      return array('items') || array('cards');
    case 'actions':
      return array('buttons') || array('items');
    case 'chart':
      return array('series');
    case 'theme-stage':
      return true;
    case 'table':
      return array('columns') && array('rows');
    case 'flow':
    case 'diagram':
      return array('nodes');
    case 'diff':
      return array('lines');
    case 'terminal':
      return typeof block.command === 'string';
    case 'code':
      return typeof block.code === 'string';
    case 'preview':
      return array('files');
    case 'document':
      return array('sections');
    case 'form':
      return array('fields');
    case 'excalidraw':
      // Any of the source shapes is enough; the viewer validates.
      return (
        block.scene !== undefined ||
        block.document !== undefined ||
        array('elements') ||
        array('nodes') ||
        array('tables')
      );
    default:
      return false;
  }
}

/** Keep only well-formed `{ path, content }` entries from a preview block. */
function previewFiles(value: unknown): ComponentFile[] | null {
  if (!Array.isArray(value)) return null;
  const files = value.filter((file): file is ComponentFile => {
    const rec = asRecord(file);
    return Boolean(rec) && typeof rec?.path === 'string' && typeof rec?.content === 'string';
  });
  return files.length > 0 ? files : null;
}

function clampCardText(value: unknown): string | undefined {
  if (typeof value !== 'string') return undefined;
  const text = value.trim();
  if (!text) return undefined;
  return text.length > MAX_GENUI_CARD_TEXT ? `${text.slice(0, MAX_GENUI_CARD_TEXT - 1)}…` : text;
}

/** Accept the tone names models use and settle on the five rendered tones. */
export function normalizeCardTone(raw: unknown): GenUiCardTone {
  if (typeof raw !== 'string') return 'default';
  const key = raw.trim().toLowerCase();
  if (key === 'info' || key === 'success' || key === 'warning' || key === 'error') return key;
  if (key === 'ok' || key === 'done' || key === 'pass' || key === 'passed') return 'success';
  if (key === 'warn' || key === 'pending' || key === 'blocked') return 'warning';
  if (key === 'err' || key === 'danger' || key === 'fail' || key === 'failed') return 'error';
  if (key === 'accent' || key === 'active' || key === 'running') return 'info';
  return 'default';
}

/** One raw card -> one bounded card, or null when it has no title. */
function normalizeCardItem(value: unknown): GenUiCardItem | null {
  const rec = asRecord(value);
  if (!rec) return null;
  const title = clampCardText(rec.title ?? rec.label ?? rec.heading);
  if (!title) return null;
  const tags = Array.isArray(rec.tags)
    ? rec.tags
        .map((tag) => clampCardText(tag))
        .filter((tag): tag is string => Boolean(tag))
        .slice(0, MAX_GENUI_CARD_TAGS)
    : undefined;
  return {
    title,
    subtitle: clampCardText(rec.subtitle),
    description: clampCardText(rec.description ?? rec.body ?? rec.text),
    tone: normalizeCardTone(rec.tone),
    badge: clampCardText(rec.badge),
    tags: tags && tags.length > 0 ? tags : undefined,
    actionLabel: clampCardText(rec.actionLabel),
    actionPrompt: clampCardText(rec.actionPrompt),
  };
}

interface NormalizedGenUiBlock {
  block?: GenUiBlock;
  note?: string;
}

/**
 * One raw block -> one renderable block, or a short note explaining why it was
 * skipped. A `preview` accepts either `files` or inline `code` + `language`;
 * the model usually writes the latter, and rejecting it used to drop the whole
 * widget back to raw JSON. `cards` similarly accepts `cards` or `items`, and
 * each card may carry `body` / `tone` instead of `description`.
 */
function normalizeGenUiBlock(value: unknown, index: number): NormalizedGenUiBlock {
  const rec = asRecord(value);
  if (!rec || typeof rec.type !== 'string') {
    return { note: `Block ${index + 1} is malformed and was skipped.` };
  }
  const type = rec.type;
  if (!KNOWN_BLOCK_TYPES.has(type)) {
    return { note: `Unknown block type "${type}" was skipped.` };
  }
  if (type === 'cards' || type === 'carousel') {
    const rawItems = Array.isArray(rec.cards)
      ? rec.cards
      : Array.isArray(rec.items)
        ? rec.items
        : null;
    if (!rawItems) {
      return { note: `A ${type} block without cards was skipped.` };
    }
    const cards = rawItems
      .map(normalizeCardItem)
      .filter((card): card is GenUiCardItem => Boolean(card));
    if (cards.length === 0) {
      return { note: `A ${type} block had no valid cards and was skipped.` };
    }
    return {
      block: {
        type,
        title: clampCardText(rec.title),
        items: cards.slice(0, MAX_GENUI_CARDS),
      },
      note:
        cards.length > MAX_GENUI_CARDS
          ? `Only the first ${MAX_GENUI_CARDS} cards are rendered.`
          : undefined,
    };
  }
  if (type === 'preview') {
    const title = typeof rec.title === 'string' ? rec.title : undefined;
    const files = previewFiles(rec.files);
    if (files) return { block: { type: 'preview', title, files } };
    const code = typeof rec.code === 'string' ? rec.code : '';
    if (!code.trim()) {
      return { note: 'A preview block without files or code was skipped.' };
    }
    if (code.length > MAX_PREVIEW_CODE_CHARS) {
      return { note: 'Preview code is too large and was skipped.' };
    }
    return {
      block: {
        type: 'preview',
        title,
        files: previewFilesFromCode(typeof rec.language === 'string' ? rec.language : undefined, code),
      },
    };
  }
  if (!isRenderableBlock(rec)) {
    return { note: `Block "${type}" is missing required fields and was skipped.` };
  }
  return { block: rec as unknown as GenUiBlock };
}

export interface GenUiParseResult {
  spec: GenUiSpec | null;
  /** One short line for the fallback when no widget can render. */
  error?: string;
  /**
   * How to degrade when `spec` is null: `source` keeps unparseable JSON
   * readable, `note` shows only the one-line reason (a parseable payload with
   * nothing renderable must not dump a wall of JSON into the transcript).
   */
  fallback?: 'source' | 'note';
}

/**
 * A pasted tool result may wrap the real widget payload in one or more
 * envelopes: the router's `{ok, output, original_chars}`, the bridge's
 * `{haru_tool_result, output}`, a JSON-encoded string, or one genui fence
 * nested inside another. Peel those layers and return the widget root.
 */
function unwrapGenUiEnvelope(raw: unknown, depth = 0): Record<string, unknown> | null {
  if (depth > 5) return null;
  if (typeof raw === 'string') {
    const text = raw.trim();
    if (!text) return null;
    const fence = text.match(/```[ \t]*(?:haru-ui|genui|widget|ui-widget)[^\r\n]*\r?\n([\s\S]*?)```/i);
    if (fence) return unwrapGenUiEnvelope(fence[1], depth + 1);
    try {
      return unwrapGenUiEnvelope(JSON.parse(text), depth + 1);
    } catch {
      return null;
    }
  }
  const rec = asRecord(raw);
  if (!rec) return null;
  const isEnvelope =
    typeof rec.output === 'string' &&
    (rec.ok === true || typeof rec.original_chars === 'number' || rec.haru_tool_result === true);
  if (isEnvelope) {
    const inner = unwrapGenUiEnvelope(rec.output, depth + 1);
    if (inner) return inner;
  }
  return rec;
}

/**
 * Parse a `haru-ui` / `genui` / `widget` JSON spec safely, tolerating minor
 * JSON trailing commas and shorthand root shapes. Returns the reason a spec
 * could not render so the chat fallback can say what went wrong in one line.
 */
export function parseGenUiSpecDetailed(raw: string): GenUiParseResult {
  if (raw.length > MAX_GENUI_SOURCE_CHARS) {
    return { spec: null, error: 'The haru-ui block is too large.', fallback: 'note' };
  }
  const trimmed = raw.trim();
  // A tool result pasted back into chat can be a JSON-encoded string. Decode
  // one layer so escaped braces and newlines do not defeat the parser.
  let text = trimmed;
  if (text.startsWith('"') && text.endsWith('"')) {
    try {
      const decoded: unknown = JSON.parse(text);
      if (typeof decoded === 'string') text = decoded.trim();
    } catch {
      /* not a quoted payload */
    }
  }
  const start = text.indexOf('{');
  const end = text.lastIndexOf('}');
  if (start === -1 || end <= start) return { spec: null, error: 'Invalid haru-ui block.' };
  const slice = text.slice(start, end + 1);
  let parsed: unknown;
  try {
    parsed = JSON.parse(slice);
  } catch {
    try {
      parsed = JSON.parse(stripTrailingCommas(slice));
    } catch {
      return { spec: null, error: 'Invalid haru-ui block.' };
    }
  }
  const rec = unwrapGenUiEnvelope(parsed);
  if (!rec) return { spec: null, error: 'Invalid haru-ui block.' };
  const rawBlocks = Array.isArray(rec.blocks) ? rec.blocks : normalizeShorthandBlocks(rec);
  const notes: string[] = [];
  const blocks: GenUiBlock[] = [];
  let previews = 0;
  for (let i = 0; i < rawBlocks.length; i += 1) {
    if (blocks.length >= MAX_GENUI_BLOCKS) {
      notes.push(`Only the first ${MAX_GENUI_BLOCKS} blocks are rendered.`);
      break;
    }
    const { block, note } = normalizeGenUiBlock(rawBlocks[i], i);
    if (note && !notes.includes(note)) notes.push(note);
    if (!block) continue;
    if (block.type === 'preview') {
      if (previews >= MAX_GENUI_PREVIEWS) {
        const note = `Only the first ${MAX_GENUI_PREVIEWS} previews are rendered.`;
        if (!notes.includes(note)) notes.push(note);
        continue;
      }
      previews += 1;
    }
    blocks.push(block);
  }
  if (blocks.length === 0) {
    return {
      spec: null,
      error: notes[0] ?? 'No renderable blocks in the haru-ui block.',
      fallback: 'note',
    };
  }

  return {
    spec: {
      title: typeof rec.title === 'string' ? rec.title.trim() : '',
      subtitle: typeof rec.subtitle === 'string' ? rec.subtitle.trim() : undefined,
      badge: typeof rec.badge === 'string' ? rec.badge.trim() : undefined,
      badgeTone: typeof rec.badgeTone === 'string' ? rec.badgeTone : undefined,
      footer: typeof rec.footer === 'string' ? rec.footer.trim() : undefined,
      vars: toVars(rec.vars),
      blocks,
      notes: notes.length > 0 ? notes : undefined,
    },
  };
}

export function parseGenUiSpec(raw: string): GenUiSpec | null {
  return parseGenUiSpecDetailed(raw).spec;
}

function splitArgsTopLevel(argText: string): string[] {
  const args: string[] = [];
  let depth = 0;
  let quote: '"' | "'" | null = null;
  let cur = '';
  for (let i = 0; i < argText.length; i++) {
    const ch = argText[i];
    if (quote) {
      cur += ch;
      if (ch === quote && argText[i - 1] !== '\\') quote = null;
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      cur += ch;
      continue;
    }
    if (ch === '(') depth += 1;
    else if (ch === ')') depth = Math.max(0, depth - 1);
    else if (ch === ',' && depth === 0) {
      args.push(cur.trim());
      cur = '';
      continue;
    }
    cur += ch;
  }
  if (cur.trim()) args.push(cur.trim());
  return args;
}

/**
 * Safe recursive arithmetic & helper expression evaluator (no `eval` / `Function`).
 */
export function evaluateExpr(rawExpr: string, vars: GenUiVars): GenUiScalar {
  const expr = rawExpr.trim();
  if (!expr) return '';
  if ((expr.startsWith('"') && expr.endsWith('"')) || (expr.startsWith("'") && expr.endsWith("'"))) {
    return expr.slice(1, -1);
  }
  if (expr === 'true') return true;
  if (expr === 'false') return false;
  if (Object.prototype.hasOwnProperty.call(vars, expr)) {
    return vars[expr];
  }
  const numLit = Number(expr);
  if (Number.isFinite(numLit) && /^[+-]?\d+(?:\.\d+)?$/.test(expr)) {
    return numLit;
  }

  const ifMatch = expr.match(/^if\((.+)\)$/);
  if (ifMatch) {
    const parts = splitArgsTopLevel(ifMatch[1]);
    if (parts.length >= 3) {
      const cond = evaluateCondition(parts[0], vars);
      return evaluateExpr(cond ? parts[1] : parts[2], vars);
    }
  }

  const fnMatch = expr.match(/^(round|floor|ceil|abs|min|max|clamp)\((.+)\)$/);
  if (fnMatch) {
    const fn = fnMatch[1];
    const args = splitArgsTopLevel(fnMatch[2]).map((a) => Number(evaluateExpr(a, vars)) || 0);
    if (fn === 'round') return Math.round(args[0] ?? 0);
    if (fn === 'floor') return Math.floor(args[0] ?? 0);
    if (fn === 'ceil') return Math.ceil(args[0] ?? 0);
    if (fn === 'abs') return Math.abs(args[0] ?? 0);
    if (fn === 'min') return Math.min(...args);
    if (fn === 'max') return Math.max(...args);
    if (fn === 'clamp') return Math.min(args[2] ?? 100, Math.max(args[1] ?? 0, args[0] ?? 0));
  }

  const arithmetic = evalArithmetic(expr, vars);
  if (arithmetic !== null && Number.isFinite(arithmetic)) {
    return Number.isInteger(arithmetic) ? arithmetic : Number(arithmetic.toFixed(2));
  }
  return '';
}

function evaluateCondition(rawCond: string, vars: GenUiVars): boolean {
  const ops = ['>=', '<=', '!=', '==', '>', '<'] as const;
  for (const op of ops) {
    const idx = rawCond.indexOf(op);
    if (idx > 0) {
      const left = evaluateExpr(rawCond.slice(0, idx), vars);
      const right = evaluateExpr(rawCond.slice(idx + op.length), vars);
      const ln = Number(left);
      const rn = Number(right);
      const bothNum = Number.isFinite(ln) && Number.isFinite(rn) && typeof left !== 'boolean';
      if (op === '>=') return bothNum ? ln >= rn : String(left) >= String(right);
      if (op === '<=') return bothNum ? ln <= rn : String(left) <= String(right);
      if (op === '>') return bothNum ? ln > rn : String(left) > String(right);
      if (op === '<') return bothNum ? ln < rn : String(left) < String(right);
      if (op === '==') return bothNum ? ln === rn : String(left) === String(right);
      if (op === '!=') return bothNum ? ln !== rn : String(left) !== String(right);
    }
  }
  const val = evaluateExpr(rawCond, vars);
  return Boolean(val);
}

function evalArithmetic(expr: string, vars: GenUiVars): number | null {
  let pos = 0;
  const skipWs = () => {
    while (pos < expr.length && /\s/.test(expr[pos])) pos += 1;
  };
  const parseExpr = (): number | null => {
    let left = parseTerm();
    if (left === null) return null;
    while (true) {
      skipWs();
      const ch = expr[pos];
      if (ch === '+' || ch === '-') {
        pos += 1;
        const right = parseTerm();
        if (right === null) return null;
        left = ch === '+' ? left + right : left - right;
      } else {
        break;
      }
    }
    return left;
  };
  const parseTerm = (): number | null => {
    let left = parseFactor();
    if (left === null) return null;
    while (true) {
      skipWs();
      const ch = expr[pos];
      if (ch === '*' || ch === '/' || ch === '%') {
        pos += 1;
        const right = parseFactor();
        if (right === null) return null;
        if (ch === '*') left = left * right;
        else if (ch === '/') left = right === 0 ? 0 : left / right;
        else left = right === 0 ? 0 : left % right;
      } else {
        break;
      }
    }
    return left;
  };
  const parseFactor = (): number | null => {
    skipWs();
    if (expr[pos] === '+' || expr[pos] === '-') {
      const sign = expr[pos] === '-' ? -1 : 1;
      pos += 1;
      const inner = parseFactor();
      return inner === null ? null : sign * inner;
    }
    if (expr[pos] === '(') {
      pos += 1;
      const inner = parseExpr();
      skipWs();
      if (expr[pos] !== ')') return null;
      pos += 1;
      return inner;
    }
    const start = pos;
    while (pos < expr.length && /[A-Za-z0-9_.]/.test(expr[pos])) pos += 1;
    if (pos === start) return null;
    const token = expr.slice(start, pos);
    if (Object.prototype.hasOwnProperty.call(vars, token)) {
      const v = Number(vars[token]);
      return Number.isFinite(v) ? v : null;
    }
    const n = Number(token);
    return Number.isFinite(n) ? n : null;
  };
  const out = parseExpr();
  skipWs();
  return pos === expr.length ? out : null;
}

export function interpolateText(template: string, vars: GenUiVars): string {
  return template.replace(/\{\{([^}]+)\}\}/g, (_match, inner: string) => {
    const val = evaluateExpr(inner, vars);
    return String(val);
  });
}

function interpolateTone(raw: string | undefined, vars: GenUiVars): GenUiTone {
  if (!raw) return 'accent';
  const resolved = raw.includes('{{') ? interpolateText(raw, vars).trim().toLowerCase() : raw.toLowerCase();
  if (resolved === 'ok' || resolved === 'warn' || resolved === 'err') return resolved;
  return 'accent';
}

function GenUiChart({
  block,
  vars,
}: {
  block: Extract<GenUiBlock, { type: 'chart' }>;
  vars: GenUiVars;
}) {
  const [hoverIdx, setHoverIdx] = useState<number | null>(null);
  const points = useMemo(
    () =>
      block.series.map((s, idx) => {
        const rawVal = s.value ?? 0;
        const num =
          typeof rawVal === 'number'
            ? rawVal
            : Number(evaluateExpr(interpolateText(String(rawVal), vars), vars)) || 0;
        return {
          label: interpolateText(s.label, vars),
          value: Math.max(0, num),
          color: s.tone
            ? CHART_COLORS[s.tone === 'ok' ? 1 : s.tone === 'warn' ? 2 : s.tone === 'err' ? 4 : 0]
            : CHART_COLORS[idx % CHART_COLORS.length],
        };
      }),
    [block.series, vars],
  );
  const maxVal = Math.max(1, ...points.map((p) => p.value));
  const total = Math.max(1, points.reduce((acc, p) => acc + p.value, 0));
  const unit = block.unit ?? '';
  const active = hoverIdx !== null ? points[hoverIdx] : null;
  const kind = block.kind ?? 'bar';

  return (
    <div className="haru-genui-chart-wrap">
      <div className="haru-genui-chart-head">
        <span>{block.title ? interpolateText(block.title, vars) : 'Live telemetry'}</span>
        <span>
          {active ? `${active.label}: ${active.value}${unit}` : `Total: ${Math.round(total)}${unit}`}
        </span>
      </div>

      {kind === 'donut' ? (
        <div style={{ display: 'flex', alignItems: 'center', gap: 14, flexWrap: 'wrap' }}>
          <svg width={96} height={96} viewBox="0 0 96 96" role="img" aria-label="Donut chart">
            {points.reduce<{ acc: number; arcs: React.ReactNode[] }>(
              (state, pt, idx) => {
                const frac = pt.value / total;
                const r = 34;
                const circ = 2 * Math.PI * r;
                const dash = frac * circ;
                const el = (
                  <circle
                    key={`${pt.label}:${idx}`}
                    cx={48}
                    cy={48}
                    r={r}
                    fill="none"
                    stroke={pt.color}
                    strokeWidth={hoverIdx === idx ? 14 : 11}
                    strokeDasharray={`${dash} ${circ - dash}`}
                    strokeDashoffset={-state.acc * circ}
                    transform="rotate(-90 48 48)"
                    style={{ cursor: 'pointer', transition: 'stroke-width 0.12s ease' }}
                    onMouseEnter={() => setHoverIdx(idx)}
                    onMouseLeave={() => setHoverIdx(null)}
                  />
                );
                state.arcs.push(el);
                state.acc += frac;
                return state;
              },
              { acc: 0, arcs: [] },
            ).arcs}
          </svg>
          <div style={{ display: 'flex', flexDirection: 'column', gap: 4, flex: 1, minWidth: 120 }}>
            {points.map((pt, idx) => (
              <div
                key={`${pt.label}:${idx}`}
                onMouseEnter={() => setHoverIdx(idx)}
                onMouseLeave={() => setHoverIdx(null)}
                style={{
                  display: 'flex',
                  alignItems: 'center',
                  justifyContent: 'space-between',
                  gap: 8,
                  fontSize: 'var(--font-xs)',
                  opacity: hoverIdx === null || hoverIdx === idx ? 1 : 0.55,
                  cursor: 'pointer',
                }}
              >
                <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                  <span style={{ width: 8, height: 8, borderRadius: 99, background: pt.color }} />
                  {pt.label}
                </span>
                <span style={{ fontFamily: 'var(--font-mono)', color: 'var(--text-dim)' }}>
                  {pt.value}{unit}
                </span>
              </div>
            ))}
          </div>
        </div>
      ) : kind === 'line' || kind === 'area' ? (
        <svg
          viewBox="0 0 320 110"
          style={{ width: '100%', height: 118, overflow: 'visible' }}
          role="img"
          aria-label="Line chart"
        >
          {points.length > 0 && (() => {
            const step = points.length > 1 ? 290 / (points.length - 1) : 0;
            const coords = points.map((pt, idx) => ({
              x: 15 + idx * step,
              y: 86 - (pt.value / maxVal) * 70,
              ...pt,
            }));
            const poly = coords.map((c) => `${c.x},${c.y}`).join(' ');
            const area = `15,86 ${poly} ${coords[coords.length - 1].x},86`;
            return (
              <>
                {kind === 'area' && (
                  <polygon points={area} fill="color-mix(in srgb, var(--accent) 16%, transparent)" />
                )}
                <polyline fill="none" stroke="var(--accent)" strokeWidth={2} points={poly} />
                {coords.map((c, idx) => (
                  <g key={`${c.label}:${idx}`} onMouseEnter={() => setHoverIdx(idx)} onMouseLeave={() => setHoverIdx(null)}>
                    <circle
                      cx={c.x}
                      cy={c.y}
                      r={hoverIdx === idx ? 4.5 : 3}
                      fill={c.color}
                      style={{ cursor: 'pointer' }}
                    />
                    <text
                      x={c.x}
                      y={102}
                      textAnchor="middle"
                      fontSize={9}
                      fill="var(--text-faint)"
                    >
                      {c.label.slice(0, 7)}
                    </text>
                  </g>
                ))}
              </>
            );
          })()}
        </svg>
      ) : (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          {points.map((pt, idx) => (
            <div
              key={`${pt.label}:${idx}`}
              onMouseEnter={() => setHoverIdx(idx)}
              onMouseLeave={() => setHoverIdx(null)}
              style={{ display: 'flex', alignItems: 'center', gap: 8, fontSize: 'var(--font-xs)' }}
            >
              <span style={{ width: 88, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', color: 'var(--text-dim)' }}>
                {pt.label}
              </span>
              <div className="haru-genui-meter" style={{ flex: 1, height: 8, marginTop: 0 }}>
                <div
                  className="haru-genui-meter-fill"
                  style={{ width: `${Math.min(100, (pt.value / maxVal) * 100)}%`, background: pt.color }}
                />
              </div>
              <span style={{ width: 52, textAlign: 'right', fontFamily: 'var(--font-mono)', color: 'var(--text-main)' }}>
                {pt.value}{unit}
              </span>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}

type FlowTone = GenUiTone | 'neutral';

interface FlowStatusInfo {
  tone: FlowTone;
  label: string;
}

function titleCaseStatus(raw: string): string {
  return raw
    .replace(/[_-]+/g, ' ')
    .replace(/\s+/g, ' ')
    .trim()
    .replace(/^\w/, (ch) => ch.toUpperCase());
}

function flowStatus(raw?: string): FlowStatusInfo | null {
  const value = raw?.trim();
  if (!value) return null;
  const key = value.toLowerCase();
  if (['ok', 'done', 'ready', 'healthy', 'pass', 'passed'].includes(key)) {
    return { tone: 'ok', label: key === 'ok' ? 'Ready' : titleCaseStatus(key) };
  }
  if (['warn', 'warning', 'pending', 'blocked', 'degraded'].includes(key)) {
    return { tone: 'warn', label: titleCaseStatus(key) };
  }
  if (['err', 'error', 'failed', 'fail'].includes(key)) {
    return { tone: 'err', label: titleCaseStatus(key) };
  }
  if (['accent', 'active', 'running', 'current', 'live'].includes(key)) {
    return { tone: 'accent', label: key === 'accent' ? 'Active' : titleCaseStatus(key) };
  }
  return { tone: 'neutral', label: titleCaseStatus(value) };
}

function flowStatusIcon(tone: FlowTone) {
  if (tone === 'ok') return CheckmarkCircle02Icon;
  if (tone === 'warn') return WarningIcon;
  if (tone === 'err') return XCircleIcon;
  return CircleIcon;
}

interface FlowStage {
  node: GenUiNodeItem;
  index: number;
  layer: number;
}

interface FlowGraph {
  stages: FlowStage[];
  edges: GenUiEdgeItem[];
  incoming: Map<string, GenUiEdgeItem[]>;
  outgoing: Map<string, GenUiEdgeItem[]>;
}

/**
 * Order stages by their dependency edges while keeping the author's order for
 * ties. Cycles (which authoritative flows should not contain) fall back to the
 * declared order instead of dropping nodes.
 */
function buildFlowGraph(nodes: GenUiNodeItem[], edges: GenUiEdgeItem[]): FlowGraph {
  const byId = new Map<string, GenUiNodeItem>();
  const declaredIndex = new Map<string, number>();
  nodes.forEach((node, index) => {
    if (byId.has(node.id)) return;
    byId.set(node.id, node);
    declaredIndex.set(node.id, index);
  });

  const seen = new Set<string>();
  const cleanEdges: GenUiEdgeItem[] = [];
  for (const edge of edges) {
    if (!byId.has(edge.from) || !byId.has(edge.to) || edge.from === edge.to) continue;
    const key = `${edge.from}\u0000${edge.to}\u0000${edge.label ?? ''}`;
    if (seen.has(key)) continue;
    seen.add(key);
    cleanEdges.push(edge);
  }

  const incoming = new Map<string, GenUiEdgeItem[]>();
  const outgoing = new Map<string, GenUiEdgeItem[]>();
  const inDegree = new Map<string, number>();
  byId.forEach((_node, id) => {
    incoming.set(id, []);
    outgoing.set(id, []);
    inDegree.set(id, 0);
  });
  for (const edge of cleanEdges) {
    outgoing.get(edge.from)?.push(edge);
    incoming.get(edge.to)?.push(edge);
    inDegree.set(edge.to, (inDegree.get(edge.to) ?? 0) + 1);
  }

  const ready = [...byId.keys()].filter((id) => (inDegree.get(id) ?? 0) === 0);
  const order: string[] = [];
  while (ready.length > 0) {
    ready.sort((a, b) => (declaredIndex.get(a) ?? 0) - (declaredIndex.get(b) ?? 0));
    const id = ready.shift() as string;
    order.push(id);
    for (const edge of outgoing.get(id) ?? []) {
      const next = (inDegree.get(edge.to) ?? 0) - 1;
      inDegree.set(edge.to, next);
      if (next === 0) ready.push(edge.to);
    }
  }
  const ordered = new Set(order);
  for (const node of byId.values()) {
    if (!ordered.has(node.id)) order.push(node.id);
  }

  const layer = new Map<string, number>();
  byId.forEach((_node, id) => layer.set(id, 0));
  for (const id of order) {
    const base = layer.get(id) ?? 0;
    for (const edge of outgoing.get(id) ?? []) {
      layer.set(edge.to, Math.max(layer.get(edge.to) ?? 0, base + 1));
    }
  }

  return {
    stages: order.map((id, index) => ({
      node: byId.get(id) as GenUiNodeItem,
      index,
      layer: layer.get(id) ?? 0,
    })),
    edges: cleanEdges,
    incoming,
    outgoing,
  };
}

function GenUiFlow({
  block,
  vars,
}: {
  block: Extract<GenUiBlock, { type: 'flow' | 'diagram' }>;
  vars: GenUiVars;
}) {
  const uid = useId();
  const [openId, setOpenId] = useState<string | null>(null);

  const nodes = useMemo(
    () =>
      block.nodes.map((node) => ({
        ...node,
        label: interpolateText(String(node.label ?? node.id), vars),
        role: node.role ? interpolateText(node.role, vars) : undefined,
        status: node.status ? interpolateText(String(node.status), vars) : undefined,
        detail: node.detail ? interpolateText(node.detail, vars) : undefined,
        ref: node.ref ? interpolateText(node.ref, vars) : undefined,
      })),
    [block.nodes, vars],
  );
  const edges = useMemo(
    () =>
      (block.edges ?? []).map((edge) => ({
        ...edge,
        label: edge.label ? interpolateText(edge.label, vars) : undefined,
      })),
    [block.edges, vars],
  );
  const graph = useMemo(() => buildFlowGraph(nodes, edges), [nodes, edges]);
  if (graph.stages.length === 0) return null;

  const labels = new Map(graph.stages.map((stage) => [stage.node.id, stage.node.label]));
  const branchCount = graph.stages.filter(
    (stage) => (graph.outgoing.get(stage.node.id)?.length ?? 0) > 1,
  ).length;
  const linear = graph.stages.every(
    (stage) =>
      (graph.incoming.get(stage.node.id)?.length ?? 0) <= 1 &&
      (graph.outgoing.get(stage.node.id)?.length ?? 0) <= 1,
  );
  const shortLabels = graph.stages.every((stage) => stage.node.label.length <= 24);
  const direction =
    block.direction === 'horizontal' || block.direction === 'vertical'
      ? block.direction
      : linear && shortLabels && graph.stages.length <= 5
        ? 'horizontal'
        : 'vertical';
  const stageCount = graph.stages.length;
  const linkCount = graph.edges.length;

  return (
    <section className="haru-genui-flow" aria-label={block.title ? interpolateText(block.title, vars) : 'Stage flow'}>
      {block.title && (
        <h4 className="haru-genui-flow-title">{interpolateText(block.title, vars)}</h4>
      )}
      {block.description && (
        <p className="haru-genui-flow-desc">{interpolateText(block.description, vars)}</p>
      )}
      <div className="haru-genui-flow-meta">
        <span>{stageCount} {stageCount === 1 ? 'stage' : 'stages'}</span>
        <span aria-hidden="true">·</span>
        <span>{linkCount} {linkCount === 1 ? 'link' : 'links'}</span>
        {branchCount > 0 && (
          <>
            <span aria-hidden="true">·</span>
            <span className="haru-genui-flow-branches">
              <PhosphorIcon icon={GitBranchIcon} size={12} strokeWidth={1.7} color="currentColor" />
              {branchCount} {branchCount === 1 ? 'branch point' : 'branch points'}
            </span>
          </>
        )}
      </div>

      <ol className="haru-genui-flow-list" data-direction={direction}>
        {graph.stages.map((stage) => {
          const node = stage.node;
          const incoming = graph.incoming.get(node.id) ?? [];
          const outgoing = graph.outgoing.get(node.id) ?? [];
          const status = flowStatus(node.status);
          const expandable = Boolean(
            node.detail?.trim() || node.ref?.trim() || incoming.length > 0 || outgoing.length > 0,
          );
          const isOpen = openId === node.id;
          const panelId = `${uid}-stage-${stage.index}`;
          const head = (
            <>
              <span className="haru-genui-stage-index" aria-hidden="true">
                {String(stage.index + 1).padStart(2, '0')}
              </span>
              <span className="haru-genui-stage-main">
                <span className="haru-genui-stage-title">{node.label}</span>
                {(node.role || status || outgoing.length > 1) && (
                  <span className="haru-genui-stage-meta">
                    {node.role && <span className="haru-genui-stage-role">{node.role}</span>}
                    {status && (
                      <span className="haru-genui-stage-status" data-tone={status.tone}>
                        <PhosphorIcon
                          icon={flowStatusIcon(status.tone)}
                          size={12}
                          strokeWidth={1.8}
                          color="currentColor"
                          filled={status.tone === 'accent'}
                        />
                        {status.label}
                      </span>
                    )}
                    {outgoing.length > 1 && (
                      <span className="haru-genui-stage-branch">
                        <PhosphorIcon icon={GitBranchIcon} size={11} strokeWidth={1.7} color="currentColor" />
                        {outgoing.length} branches
                      </span>
                    )}
                  </span>
                )}
              </span>
              {expandable && (
                <PhosphorIcon
                  icon={ArrowDown01Icon}
                  size={14}
                  strokeWidth={1.8}
                  color="currentColor"
                  className="haru-genui-stage-chevron"
                  data-open={isOpen || undefined}
                />
              )}
            </>
          );

          return (
            <li key={node.id} className="haru-genui-stage" data-open={isOpen || undefined}>
              {expandable ? (
                <button
                  type="button"
                  className="haru-genui-stage-btn"
                  aria-expanded={isOpen}
                  aria-controls={isOpen ? panelId : undefined}
                  onClick={() => setOpenId((prev) => (prev === node.id ? null : node.id))}
                >
                  {head}
                </button>
              ) : (
                <div className="haru-genui-stage-btn" data-static="true">
                  {head}
                </div>
              )}

              {expandable && isOpen && (
                <div
                  className="haru-genui-stage-detail"
                  id={panelId}
                  role="region"
                  aria-label={`${node.label} stage details`}
                  aria-live="polite"
                >
                  {node.detail?.trim() && (
                    <p className="haru-genui-stage-detail-copy">{node.detail}</p>
                  )}
                  {node.ref?.trim() && <code className="haru-genui-stage-ref">{node.ref}</code>}
                  {(incoming.length > 0 || outgoing.length > 0) && (
                    <div className="haru-genui-stage-links">
                      {incoming.map((edge, index) => (
                        <span key={`in-${index}`} className="haru-genui-stage-link">
                          <PhosphorIcon
                            icon={ArrowRightIcon}
                            size={12}
                            strokeWidth={1.7}
                            color="currentColor"
                            className="haru-genui-stage-link-arrow"
                            data-back="true"
                          />
                          <span className="haru-genui-stage-link-dir">from</span>
                          <span className="haru-genui-stage-link-name">
                            {labels.get(edge.from) ?? edge.from}
                          </span>
                          {edge.label && (
                            <span className="haru-genui-stage-link-label">{edge.label}</span>
                          )}
                        </span>
                      ))}
                      {outgoing.map((edge, index) => (
                        <span key={`out-${index}`} className="haru-genui-stage-link">
                          <PhosphorIcon
                            icon={ArrowRightIcon}
                            size={12}
                            strokeWidth={1.7}
                            color="currentColor"
                            className="haru-genui-stage-link-arrow"
                          />
                          <span className="haru-genui-stage-link-dir">to</span>
                          <span className="haru-genui-stage-link-name">
                            {labels.get(edge.to) ?? edge.to}
                          </span>
                          {edge.label && (
                            <span className="haru-genui-stage-link-label">{edge.label}</span>
                          )}
                        </span>
                      ))}
                    </div>
                  )}
                </div>
              )}
            </li>
          );
        })}
      </ol>
    </section>
  );
}

/**
 * The viewer accepts a scene, an elements array or a card document. A block
 * may carry any of them, and a card document may also be written inline as
 * node/edge arrays; pick the first non-empty shape.
 */
function excalidrawSource(block: Extract<GenUiBlock, { type: 'excalidraw' }>): unknown {
  if (block.scene !== undefined) return block.scene;
  if (block.document !== undefined) return block.document;
  if (Array.isArray(block.elements) && block.elements.length > 0) return block.elements;
  if (Array.isArray(block.nodes)) {
    return { nodes: block.nodes, edges: Array.isArray(block.edges) ? block.edges : [] };
  }
  if (Array.isArray(block.tables)) {
    return { tables: block.tables, relations: Array.isArray(block.relations) ? block.relations : [] };
  }
  return block.elements;
}

function GenUiBlockView({
  block,
  vars,
  setVar,
  setManyVars,
  onAnswer,
}: {
  block: GenUiBlock;
  vars: GenUiVars;
  setVar: (name: string, val: GenUiScalar) => void;
  setManyVars: (patch: GenUiVars) => void;
  onAnswer?: (answer: string) => void;
}) {
  const [activeTab, setActiveTab] = useState(0);
  const [openAcc, setOpenAcc] = useState<Record<number, boolean>>(() => {
    if (block.type !== 'accordion') return {};
    const initial: Record<number, boolean> = {};
    block.items.forEach((item, idx) => {
      if (item.open) initial[idx] = true;
    });
    return initial;
  });
  const [checkedIds, setCheckedIds] = useState<Record<string, boolean>>(() => {
    if (block.type !== 'checklist') return {};
    const init: Record<string, boolean> = {};
    block.items.forEach((item) => {
      if (item.done) init[item.id] = true;
    });
    return init;
  });
  const [formState, setFormState] = useState<Record<string, string>>(() => {
    if (block.type !== 'form') return {};
    const init: Record<string, string> = {};
    block.fields.forEach((field) => {
      init[field.name] = field.default ?? '';
    });
    return init;
  });
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const uid = useId();

  const flashCopy = (id: string, text: string) => {
    copyText(text);
    setCopiedId(id);
    window.setTimeout(() => setCopiedId((prev) => (prev === id ? null : prev)), 1300);
  };

  switch (block.type) {
    case 'text':
      return <p className="haru-genui-text">{interpolateText(block.body, vars)}</p>;

    case 'metrics':
      return (
        <div className="haru-genui-metrics">
          {block.items.map((item, idx) => {
            const val = interpolateText(String(item.value), vars);
            const delta = item.delta ? interpolateText(item.delta, vars) : null;
            const tone = interpolateTone(item.tone, vars);
            const rawPct =
              item.progress !== undefined
                ? Number(evaluateExpr(interpolateText(String(item.progress), vars), vars))
                : null;
            const pct = rawPct !== null && Number.isFinite(rawPct)
              ? Math.max(0, Math.min(100, (rawPct / (item.max ?? 100)) * 100))
              : null;
            return (
              <div key={`${item.label}:${idx}`} className="haru-genui-metric">
                <span className="haru-genui-metric-label">{interpolateText(item.label, vars)}</span>
                <div className="haru-genui-metric-row">
                  <span className="haru-genui-metric-val">{val}</span>
                  {delta && (
                    <span className="haru-genui-metric-delta" data-tone={tone}>
                      {delta}
                    </span>
                  )}
                </div>
                {pct !== null && (
                  // The meter restates the numeric value above it; keep it out
                  // of the accessibility tree so the value is announced once.
                  <div className="haru-genui-meter" aria-hidden="true">
                    <div className="haru-genui-meter-fill" style={{ width: `${pct}%` }} />
                  </div>
                )}
              </div>
            );
          })}
        </div>
      );

    case 'controls':
      return (
        <div className="haru-genui-controls">
          {block.items.map((ctrl, idx) => {
            const current = vars[ctrl.var];
            if (ctrl.type === 'slider' || ctrl.type === 'number') {
              const numVal = typeof current === 'number' ? current : Number(current) || (ctrl.min ?? 0);
              return (
                <label key={`${ctrl.var}:${idx}`} className="haru-genui-ctrl">
                  <div className="haru-genui-ctrl-head">
                    <span>{ctrl.label}</span>
                    <span className="haru-genui-ctrl-val">
                      {numVal}
                      {ctrl.unit ?? ''}
                    </span>
                  </div>
                  <input
                    type="range"
                    className="haru-genui-range"
                    aria-label={ctrl.label}
                    min={ctrl.min ?? 0}
                    max={ctrl.max ?? 100}
                    step={ctrl.step ?? 1}
                    value={numVal}
                    onChange={(event) => setVar(ctrl.var, Number(event.target.value))}
                  />
                </label>
              );
            }
            if (ctrl.type === 'toggle') {
              const checked = Boolean(current);
              return (
                <div key={`${ctrl.var}:${idx}`} className="haru-genui-ctrl haru-genui-ctrl-inline">
                  <span style={{ fontSize: 'var(--font-xs)' }}>{ctrl.label}</span>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={checked}
                    aria-label={ctrl.label}
                    data-checked={checked || undefined}
                    className="haru-genui-toggle"
                    onClick={() => setVar(ctrl.var, !checked)}
                  >
                    <span className="haru-genui-toggle-knob" />
                  </button>
                </div>
              );
            }
            if (ctrl.type === 'palette' && ctrl.palettes) {
              return (
                <div key={`${ctrl.var}:${idx}`} className="haru-genui-ctrl">
                  <span className="haru-genui-ctrl-head">{ctrl.label}</span>
                  <div className="haru-genui-swatches">
                    {ctrl.palettes.map((pal) => {
                      const active = String(current ?? '') === pal.label || String(vars.accent ?? '') === pal.accent;
                      return (
                        <button
                          key={pal.label}
                          type="button"
                          className="haru-genui-swatch-btn"
                          data-active={active || undefined}
                          aria-pressed={active}
                          onClick={() => {
                            const patch: GenUiVars = { [ctrl.var]: pal.label, accent: pal.accent };
                            if (pal.bg) patch.bg = pal.bg;
                            if (pal.surface) patch.surface = pal.surface;
                            if (pal.text) patch.text = pal.text;
                            if (typeof pal.radius === 'number') patch.radius = pal.radius;
                            setManyVars(patch);
                          }}
                        >
                          <span className="haru-genui-swatch-dot" style={{ background: pal.accent }} />
                          <span>{pal.label}</span>
                        </button>
                      );
                    })}
                  </div>
                </div>
              );
            }
            if (ctrl.type === 'text') {
              return (
                <label key={`${ctrl.var}:${idx}`} className="haru-genui-ctrl">
                  <span className="haru-genui-ctrl-head">{ctrl.label}</span>
                  <input
                    type="text"
                    className="haru-genui-input"
                    placeholder={ctrl.placeholder}
                    value={String(current ?? '')}
                    onChange={(event) => setVar(ctrl.var, event.target.value)}
                  />
                </label>
              );
            }
            const opts = (ctrl.options ?? []).map((opt) =>
              typeof opt === 'string' ? { label: opt, value: opt } : opt,
            );
            return (
              <div key={`${ctrl.var}:${idx}`} className="haru-genui-ctrl">
                <span className="haru-genui-ctrl-head">{ctrl.label}</span>
                <div className="haru-genui-seg">
                  {opts.map((opt) => (
                    <button
                      key={String(opt.value)}
                      type="button"
                      className="haru-genui-pill"
                      data-active={current === opt.value || undefined}
                      aria-pressed={current === opt.value}
                      onClick={() => setVar(ctrl.var, opt.value)}
                    >
                      {opt.label}
                    </button>
                  ))}
                </div>
              </div>
            );
          })}
        </div>
      );

    case 'theme-stage': {
      const bg = String(vars[block.bgVar ?? 'bg'] ?? 'var(--bg-surface)');
      const surface = String(vars[block.surfaceVar ?? 'surface'] ?? 'var(--bg-panel)');
      const text = String(vars[block.textVar ?? 'text'] ?? 'var(--text-main)');
      const accent = String(vars[block.accentVar ?? 'accent'] ?? 'var(--accent)');
      const radiusVal = vars[block.radiusVar ?? 'radius'];
      const radius = typeof radiusVal === 'number' ? `${radiusVal}px` : String(radiusVal ?? '12px');
      const cssVars = `:root {\n  --bg: ${bg};\n  --surface: ${surface};\n  --text: ${text};\n  --accent: ${accent};\n  --radius: ${radius};\n}`;
      const stageVars = {
        '--genui-bg': bg,
        '--genui-surface': surface,
        '--genui-text': text,
        '--genui-accent': accent,
        '--genui-radius': radius,
      } as CSSProperties;

      return (
        <div className="haru-genui-theme-stage" style={stageVars}>
          <div className="haru-genui-theme-surface">
            <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
              <strong style={{ fontSize: 'var(--font-sm)' }}>
                {interpolateText(block.heading ?? 'Live Theme Preview', vars)}
              </strong>
              <span className="haru-genui-badge" style={{ borderColor: accent, color: accent }}>
                <PhosphorIcon icon={PaintBoardIcon} size={11} strokeWidth={1.8} color="currentColor" />
                {radius}
              </span>
            </div>
            <p style={{ margin: 0, fontSize: 'var(--font-xs)', opacity: 0.78 }}>
              {interpolateText(
                block.description ?? 'Live tokens update cards, inputs, borders, and actions immediately.',
                vars,
              )}
            </p>
            <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap', marginTop: 4 }}>
              <button
                type="button"
                className="haru-genui-theme-btn"
                onClick={() =>
                  onAnswer?.(
                    block.applyPrompt
                      ? interpolateText(block.applyPrompt, vars)
                      : `Apply this theme token palette:\n\`\`\`css\n${cssVars}\n\`\`\``,
                  )
                }
              >
                {block.ctaLabel ?? 'Apply theme'}
              </button>
              <button
                type="button"
                className="haru-genui-icon-btn"
                onClick={() => flashCopy('theme-vars', cssVars)}
              >
                <PhosphorIcon icon={copiedId === 'theme-vars' ? Tick02Icon : Copy01Icon} size={11} strokeWidth={1.8} color="currentColor" />
                {copiedId === 'theme-vars' ? 'Copied CSS' : 'Copy tokens'}
              </button>
            </div>
          </div>
        </div>
      );
    }

    case 'chart':
      return <GenUiChart block={block} vars={vars} />;

    case 'tabs': {
      const safeIdx = Math.min(activeTab, Math.max(0, block.items.length - 1));
      const tab = block.items[safeIdx];
      return (
        <div>
          <div className="haru-genui-tabs-bar" role="tablist" aria-label="Widget tabs">
            {block.items.map((item, idx) => (
              <button
                key={item.id || item.label}
                type="button"
                role="tab"
                id={`${uid}-tab-${idx}`}
                aria-selected={safeIdx === idx}
                aria-controls={`${uid}-tabpanel`}
                className="haru-genui-pill"
                data-active={safeIdx === idx || undefined}
                onClick={() => setActiveTab(idx)}
              >
                {item.label}
              </button>
            ))}
          </div>
          {tab && (
            <div
              role="tabpanel"
              id={`${uid}-tabpanel`}
              aria-labelledby={`${uid}-tab-${safeIdx}`}
              style={{ display: 'flex', flexDirection: 'column', gap: 8, paddingTop: 10 }}
            >
              {tab.summary && (
                <p className="haru-genui-card-desc">{interpolateText(tab.summary, vars)}</p>
              )}
              {tab.code && (
                <MarkdownCode code={tab.code} inline={false} language={tab.language ?? 'ts'} />
              )}
              {tab.blocks?.filter(isRenderableBlock).map((child, idx) => (
                <RenderBoundary
                  key={idx}
                  resetKey={child}
                  fallback={<p className="haru-genui-card-desc">This block could not be rendered.</p>}
                >
                  <GenUiBlockView
                    block={child}
                    vars={vars}
                    setVar={setVar}
                    setManyVars={setManyVars}
                    onAnswer={onAnswer}
                  />
                </RenderBoundary>
              ))}
            </div>
          )}
        </div>
      );
    }

    case 'accordion':
      return (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
          {block.items.map((item, idx) => {
            const isOpen = Boolean(openAcc[idx]);
            return (
              <div key={`${item.title}:${idx}`} className="haru-genui-acc-item">
                <button
                  type="button"
                  className="haru-genui-acc-btn"
                  aria-expanded={isOpen}
                  aria-controls={isOpen ? `${uid}-acc-${idx}` : undefined}
                  onClick={() => setOpenAcc((prev) => ({ ...prev, [idx]: !isOpen }))}
                >
                  <span>{interpolateText(item.title, vars)}</span>
                  <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                    {item.badge && <span className="haru-genui-badge">{item.badge}</span>}
                    <PhosphorIcon
                      icon={ArrowDown01Icon}
                      size={12}
                      strokeWidth={1.8}
                      color="currentColor"
                      style={{ transform: isOpen ? 'rotate(180deg)' : 'rotate(0deg)', transition: 'transform 0.14s ease' }}
                    />
                  </span>
                </button>
                <AnimatePresence initial={false}>
                  {isOpen && (
                    <motion.div
                      id={`${uid}-acc-${idx}`}
                      role="region"
                      aria-label={interpolateText(item.title, vars)}
                      initial={{ opacity: 0, height: 0 }}
                      animate={{ opacity: 1, height: 'auto', transition: { duration: 0.16 } }}
                      exit={{ opacity: 0, height: 0, transition: { duration: 0.12 } }}
                    >
                      <div className="haru-genui-acc-body">{interpolateText(item.body, vars)}</div>
                    </motion.div>
                  )}
                </AnimatePresence>
              </div>
            );
          })}
        </div>
      );

    case 'cards':
    case 'carousel':
      return (
        <div className="haru-genui-cards-block">
          {block.title && (
            <p className="haru-genui-cards-title">{interpolateText(block.title, vars)}</p>
          )}
          <div className="haru-genui-cards" data-layout={block.type === 'carousel' ? 'carousel' : 'grid'}>
            {block.items.map((card, idx) => {
              const description = card.description ?? card.body;
              return (
                <div
                  key={`${card.title}:${idx}`}
                  className="haru-genui-card"
                  data-tone={normalizeCardTone(card.tone)}
                >
                  <div style={{ display: 'flex', flexDirection: 'column', gap: 4 }}>
                    <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 6 }}>
                      <h4 className="haru-genui-card-title">{interpolateText(card.title, vars)}</h4>
                      {card.badge && <span className="haru-genui-badge">{card.badge}</span>}
                    </div>
                    {card.subtitle && (
                      <span className="haru-genui-card-sub">{interpolateText(card.subtitle, vars)}</span>
                    )}
                    {description && (
                      <p className="haru-genui-card-desc">{interpolateText(description, vars)}</p>
                    )}
                    {card.tags && card.tags.length > 0 && (
                      <div style={{ display: 'flex', flexWrap: 'wrap', gap: 4, marginTop: 2 }}>
                        {card.tags.map((tag) => (
                          <span key={tag} className="haru-genui-pill" style={{ padding: '1px 6px', fontSize: 'var(--font-3xs)' }}>
                            {tag}
                          </span>
                        ))}
                      </div>
                    )}
                  </div>
                  {card.actionLabel && onAnswer && (
                    <button
                      type="button"
                      className="haru-genui-btn"
                      onClick={() => onAnswer(interpolateText(card.actionPrompt ?? card.title, vars))}
                    >
                      {card.actionLabel}
                    </button>
                  )}
                </div>
              );
            })}
          </div>
        </div>
      );

    case 'table':
      return (
        <div className="haru-genui-table-wrap">
          <table className="haru-genui-table">
            <thead>
              <tr>
                {block.columns.map((col, idx) => (
                  <th key={`${col}:${idx}`} scope="col">
                    {col}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {block.rows.map((row, rIdx) => (
                <tr key={rIdx}>
                  {row.map((cell, cIdx) => (
                    <td key={cIdx}>{interpolateText(String(cell), vars)}</td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      );

    case 'flow':
    case 'diagram':
      return <GenUiFlow block={block} vars={vars} />;

    case 'excalidraw':
      return (
        <Suspense fallback={<div className="haru-genui-diagram-loading" role="status">Loading diagram…</div>}>
          <ExcalidrawView
            source={excalidrawSource(block)}
            title={block.title ? interpolateText(block.title, vars) : undefined}
            caption={block.caption ? interpolateText(block.caption, vars) : undefined}
            artifactId={block.artifactId}
          />
        </Suspense>
      );

    case 'diff':
      return (
        <div className="haru-genui-diff">
          {(block.file || block.summary) && (
            <div className="haru-genui-diff-head">
              {block.file ?? block.summary}
            </div>
          )}
          {block.lines.map((line, idx) => (
            <div key={idx} className="haru-genui-diff-line" data-kind={line.kind}>
              <span aria-hidden="true">{line.kind === 'add' ? '+' : line.kind === 'del' ? '-' : ' '}</span>
              <span>{line.code}</span>
            </div>
          ))}
        </div>
      );

    case 'checklist': {
      const doneCount = block.items.filter((i) => checkedIds[i.id]).length;
      return (
        <div className="haru-genui-checklist">
          <div className="haru-genui-ctrl-head" style={{ marginBottom: 4 }}>
            <span>{block.title ?? 'Checklist'}</span>
            <span className="haru-genui-ctrl-val">
              {doneCount}/{block.items.length}
            </span>
          </div>
          {block.items.map((item) => {
            const done = Boolean(checkedIds[item.id]);
            return (
              <label key={item.id} className="haru-genui-check-item">
                <input
                  type="checkbox"
                  checked={done}
                  onChange={() => setCheckedIds((prev) => ({ ...prev, [item.id]: !done }))}
                />
                <span style={{ textDecoration: done ? 'line-through' : 'none', opacity: done ? 0.65 : 1 }}>
                  {interpolateText(item.label, vars)}
                </span>
              </label>
            );
          })}
        </div>
      );
    }

    case 'terminal':
      return (
        <TerminalOutput
          command={interpolateText(block.command, vars)}
          output={block.output ? interpolateText(block.output, vars) : ''}
          status={block.status ?? 'ok'}
          copyable
        />
      );

    case 'code':
      return <MarkdownCode code={block.code} inline={false} language={block.language ?? 'ts'} />;

    case 'preview':
      return (
        <ComponentDiagram
          title={block.title ?? 'Interactive Demo'}
          files={block.files}
          onRequestChange={onAnswer}
        />
      );

    case 'document':
      return (
        <div className="haru-genui-card" style={{ gap: 10 }}>
          <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
            <strong className="haru-genui-card-title">{block.heading}</strong>
            {block.meta && (
              <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-faint)' }}>{block.meta}</span>
            )}
          </div>
          {block.sections.map((sec, idx) => (
            <div key={idx} style={{ display: 'flex', flexDirection: 'column', gap: 2 }}>
              <span style={{ fontSize: 'var(--font-xs)', fontWeight: 600, color: 'var(--text-main)' }}>
                {sec.title}
              </span>
              <p className="haru-genui-card-desc">{interpolateText(sec.body, vars)}</p>
            </div>
          ))}
        </div>
      );

    case 'form':
      return (
        <form
          className="haru-genui-controls"
          onSubmit={(event) => {
            event.preventDefault();
            if (!onAnswer) return;
            const summary = block.fields
              .map((f) => `- ${f.label}: ${formState[f.name] ?? ''}`)
              .join('\n');
            const out = block.promptTemplate
              ? interpolateText(block.promptTemplate, { ...vars, ...formState })
              : `Submitted widget form:\n${summary}`;
            onAnswer(out);
          }}
        >
          {block.fields.map((field) => (
            <label key={field.name} className="haru-genui-ctrl">
              <span className="haru-genui-ctrl-head">{field.label}</span>
              {field.type === 'textarea' ? (
                <textarea
                  rows={2}
                  className="haru-genui-textarea"
                  placeholder={field.placeholder}
                  value={formState[field.name] ?? ''}
                  onChange={(e) => setFormState((prev) => ({ ...prev, [field.name]: e.target.value }))}
                />
              ) : field.type === 'chips' && field.options ? (
                <div className="haru-genui-seg">
                  {field.options.map((opt) => (
                    <button
                      key={opt}
                      type="button"
                      className="haru-genui-pill"
                      data-active={formState[field.name] === opt || undefined}
                      aria-pressed={formState[field.name] === opt}
                      onClick={() => setFormState((prev) => ({ ...prev, [field.name]: opt }))}
                    >
                      {opt}
                    </button>
                  ))}
                </div>
              ) : field.type === 'select' && field.options ? (
                <select
                  className="haru-genui-input"
                  value={formState[field.name] ?? field.options[0] ?? ''}
                  onChange={(e) => setFormState((prev) => ({ ...prev, [field.name]: e.target.value }))}
                >
                  {field.options.map((opt) => (
                    <option key={opt} value={opt}>
                      {opt}
                    </option>
                  ))}
                </select>
              ) : (
                <input
                  type="text"
                  className="haru-genui-input"
                  placeholder={field.placeholder}
                  value={formState[field.name] ?? ''}
                  onChange={(e) => setFormState((prev) => ({ ...prev, [field.name]: e.target.value }))}
                />
              )}
            </label>
          ))}
          <div className="haru-genui-actions">
            <button type="submit" className="haru-genui-btn" data-primary="true" disabled={!onAnswer}>
              {block.submitLabel ?? 'Send to Aleph'}
            </button>
          </div>
        </form>
      );

    case 'actions':
      return (
        <div className="haru-genui-actions">
          {block.buttons.map((btn, idx) => (
            <button
              key={`${btn.label}:${idx}`}
              type="button"
              className="haru-genui-btn"
              data-primary={btn.primary || undefined}
              disabled={!onAnswer}
              onClick={() => onAnswer?.(interpolateText(btn.prompt ?? btn.label, vars))}
            >
              {btn.label}
            </button>
          ))}
        </div>
      );
  }
}

export interface GenUiWidgetProps {
  source: string;
  language?: string;
  closed: boolean;
  onAnswer?: (answer: string) => void;
}

/**
 * Drop empty text blocks and exact copies of the widget subtitle/footer. The
 * model often restates the heading it already supplied, which used to read as
 * a second wall of prose above the real answer.
 */
function tidyWidgetBlocks(blocks: GenUiBlock[], subtitle?: string, footer?: string): GenUiBlock[] {
  const seenText = new Set<string>();
  const skip = new Set(
    [subtitle, footer].map((value) => value?.trim()).filter((value): value is string => Boolean(value)),
  );
  const out: GenUiBlock[] = [];
  for (const block of blocks) {
    if (block.type === 'text') {
      const body = block.body.trim();
      if (!body || skip.has(body) || seenText.has(body)) continue;
      seenText.add(body);
    }
    out.push(block);
  }
  return out;
}

/**
 * HARU Generative UI Engine: parses declarative `haru-ui` / `genui` / `widget`
 * fenced blocks into interactive live widgets inside chat messages.
 */
export default function GenUiWidget({ source, language = 'haru-ui', closed, onAnswer }: GenUiWidgetProps) {
  const parsed = useMemo(
    () => (closed ? parseGenUiSpecDetailed(source) : { spec: null as GenUiSpec | null }),
    [closed, source],
  );
  const spec = parsed.spec;
  const [vars, setVars] = useState<GenUiVars>(() => spec?.vars ?? {});
  const [sourceSpec, setSourceSpec] = useState<GenUiSpec | null>(spec);
  const [showRaw, setShowRaw] = useState(false);
  const [rawCopy, setRawCopy] = useState<'idle' | 'copied' | 'failed'>('idle');
  const rawCopyTimer = useRef<number | null>(null);
  useEffect(
    () => () => {
      if (rawCopyTimer.current !== null) window.clearTimeout(rawCopyTimer.current);
    },
    [],
  );

  if (spec && spec !== sourceSpec) {
    setSourceSpec(spec);
    setVars(spec.vars);
  }

  if (!closed) {
    return (
      <div className="haru-genui">
        <div className="haru-genui-streaming">
          <Loader variant="dots" size="sm" label="Rendering interactive UI" />
          <span aria-hidden="true">Rendering interactive UI…</span>
        </div>
      </div>
    );
  }

  if (!spec) {
    // Unparseable JSON stays readable; a parseable payload with nothing to
    // render shows only its one-line reason instead of the whole wall of JSON.
    const showSource = parsed.fallback !== 'note';
    return (
      <>
        {showSource && <MarkdownCode code={source} inline={false} language={language} showCopy />}
        {parsed.error && <p className="haru-genui-note">{parsed.error}</p>}
      </>
    );
  }

  const badgeText = spec.badge ? interpolateText(spec.badge, vars) : null;
  const badgeTone = interpolateTone(spec.badgeTone, vars);
  const blocks = tidyWidgetBlocks(spec.blocks, spec.subtitle, spec.footer);
  const hasHead = Boolean(spec.title || spec.subtitle || badgeText);
  const accessibleLabel = spec.title ? interpolateText(spec.title, vars) : 'Interactive widget';
  const sourceButton = (
    <button
      type="button"
      className="haru-genui-source-btn"
      data-floating={!hasHead || undefined}
      aria-pressed={showRaw}
      aria-label={showRaw ? 'Show interactive widget' : 'View widget source'}
      title={showRaw ? 'Show interactive widget' : 'View widget source'}
      onClick={() => setShowRaw((prev) => !prev)}
    >
      <PhosphorIcon icon={CodeIcon} size={13} strokeWidth={1.8} color="currentColor" />
    </button>
  );

  return (
    <section className="haru-genui" aria-label={accessibleLabel} data-bare={!hasHead || undefined}>
      {hasHead && (
        <header className="haru-genui-head">
          <div className="haru-genui-head-copy">
            {(spec.title || badgeText) && (
              <div className="haru-genui-title-row">
                {spec.title && <h3 className="haru-genui-title">{interpolateText(spec.title, vars)}</h3>}
                {badgeText && (
                  <span className="haru-genui-badge" data-tone={badgeTone}>
                    <span className="haru-genui-dot" aria-hidden="true" />
                    {badgeText}
                  </span>
                )}
              </div>
            )}
            {spec.subtitle && (
              <p className="haru-genui-sub">{interpolateText(spec.subtitle, vars)}</p>
            )}
          </div>
          <div className="haru-genui-head-actions">{sourceButton}</div>
        </header>
      )}
      {!hasHead && sourceButton}

      {showRaw ? (
        <div className="haru-genui-raw">
          <div className="haru-genui-raw-bar">
            <button
              type="button"
              className="haru-genui-icon-btn"
              aria-live="polite"
              onClick={() => {
                void copyText(source).then((ok) => {
                  setRawCopy(ok ? 'copied' : 'failed');
                  if (rawCopyTimer.current !== null) window.clearTimeout(rawCopyTimer.current);
                  rawCopyTimer.current = window.setTimeout(() => setRawCopy('idle'), 1300);
                });
              }}
            >
              <PhosphorIcon
                icon={rawCopy === 'copied' ? Tick02Icon : Copy01Icon}
                size={11}
                strokeWidth={1.8}
                color="currentColor"
              />
              {rawCopy === 'copied' ? 'Copied' : rawCopy === 'failed' ? 'Copy failed' : 'Copy'}
            </button>
          </div>
          <JsonViewer source={source} />
        </div>
      ) : (
        <div className="haru-genui-body">
          {blocks.map((block, idx) => (
            <RenderBoundary
              key={idx}
              resetKey={block}
              fallback={<p className="haru-genui-card-desc">This block could not be rendered.</p>}
            >
              <GenUiBlockView
                block={block}
                vars={vars}
                setVar={(name, val) => setVars((prev) => ({ ...prev, [name]: val }))}
                setManyVars={(patch) => setVars((prev) => ({ ...prev, ...patch }))}
                onAnswer={onAnswer}
              />
            </RenderBoundary>
          ))}
        </div>
      )}

      {spec.notes?.map((note) => (
        <p key={note} className="haru-genui-note">
          {note}
        </p>
      ))}

      {spec.footer && <footer className="haru-genui-foot">{interpolateText(spec.footer, vars)}</footer>}
    </section>
  );
}

/** Canonical name for the declarative GenUI renderer. */
export const GenUIRenderer = GenUiWidget;
