/**
 * Pure helpers and starter content for the Artifact workspace.
 *
 * Everything here is deterministic and free of React so renderer behaviour can
 * be unit tested directly and previews stay safe when state or source is
 * malformed.
 */

import type {
  ArtifactDetail,
  ArtifactMode,
  ArtifactSummary,
  ArtifactType,
} from '../../lib/api/artifacts';

export const ARTIFACT_TYPE_LABELS: Record<ArtifactType, string> = {
  canvas: 'Canvas',
  prototype: 'Prototype',
  visualization: 'Visualization',
  notebook: 'Notebook',
  workflow: 'Workflow',
  tool: 'Tool',
  document: 'Document',
  excalidraw: 'Diagram',
  custom: 'Custom',
};

export const ARTIFACT_TYPE_ORDER: readonly ArtifactType[] = [
  'canvas',
  'prototype',
  'visualization',
  'notebook',
  'workflow',
  'tool',
  'document',
  'excalidraw',
  'custom',
];

export interface GraphNode {
  id: string;
  label: string;
  x: number;
  y: number;
}

export interface GraphEdge {
  id: string;
  from: string;
  to: string;
  label?: string;
}

export interface ArtifactGraph {
  nodes: GraphNode[];
  edges: GraphEdge[];
}

export interface NotebookCell {
  id: string;
  kind: 'markdown' | 'code';
  source: string;
  output?: string;
}

export interface VizSeriesPoint {
  label: string;
  value: number;
}

export interface VizData {
  columns: string[];
  rows: Record<string, unknown>[];
  series: VizSeriesPoint[];
}

export function isReadOnlyArtifact(
  artifact: Pick<ArtifactSummary, 'id' | 'read_only'> | null | undefined,
): boolean {
  if (!artifact) return false;
  return artifact.read_only === true || artifact.id.startsWith('legacy-');
}

export function artifactMode(
  detail: Pick<ArtifactDetail, 'mode' | 'state' | 'renderer'> | null | undefined,
): ArtifactMode {
  if (!detail) return 'instant';
  const stateMode =
    detail.state && typeof detail.state.mode === 'string' ? detail.state.mode : '';
  const explicit = (detail.mode ?? stateMode ?? '').toLowerCase();
  if (explicit.includes('program')) return 'programmable';
  if (explicit.includes('instant')) return 'instant';
  if (detail.renderer.toLowerCase().includes('programmable')) return 'programmable';
  return 'instant';
}

export function defaultRendererFor(type: ArtifactType): string {
  switch (type) {
    case 'document':
      return 'markdown';
    case 'canvas':
      return 'svg-canvas';
    case 'visualization':
      return 'chart';
    case 'prototype':
      return 'html';
    case 'notebook':
      return 'notebook';
    case 'workflow':
      return 'workflow';
    case 'tool':
      return 'html-sandbox';
    case 'excalidraw':
      return 'excalidraw';
    case 'custom':
    default:
      return 'custom';
  }
}

export function rendererOptionsFor(type: ArtifactType): string[] {
  switch (type) {
    case 'document':
      return ['markdown', 'plain'];
    case 'canvas':
      return ['svg-canvas', 'diagram'];
    case 'visualization':
      return ['chart', 'table'];
    case 'prototype':
      return ['html', 'programmable-html'];
    case 'notebook':
      return ['notebook', 'cells'];
    case 'workflow':
      return ['workflow', 'flow'];
    case 'tool':
      return ['html-sandbox', 'tool'];
    case 'excalidraw':
      return ['excalidraw'];
    case 'custom':
    default:
      return ['custom', 'html-sandbox'];
  }
}

const DOCUMENT_STARTER = `# Untitled document

Start writing here. Markdown is rendered on the left and edited on the right.
`;

const PROTOTYPE_STARTER = `<!doctype html>
<html>
  <head>
    <meta charset="utf-8" />
    <style>
      body {
        margin: 0;
        padding: 24px;
        font-family: system-ui, sans-serif;
        background: Canvas;
        color: CanvasText;
      }
      .card {
        max-width: 420px;
        padding: 20px;
        border-radius: 12px;
        border: 1px solid color-mix(in srgb, CanvasText 18%, transparent);
        background: color-mix(in srgb, CanvasText 4%, Canvas);
      }
      button {
        margin-top: 12px;
        padding: 8px 14px;
        border-radius: 8px;
        border: none;
        background: AccentColor;
        color: AccentColorText;
        cursor: pointer;
      }
    </style>
  </head>
  <body>
    <div class="card">
      <h1>Hello from the sandbox</h1>
      <p>This preview runs without host privileges.</p>
      <button id="count">Clicked 0 times</button>
    </div>
    <script>
      var count = 0;
      document.getElementById('count').addEventListener('click', function () {
        count += 1;
        this.textContent = 'Clicked ' + count + ' times';
      });
    </script>
  </body>
</html>
`;

const EXCALIDRAW_STARTER = JSON.stringify(
  {
    kind: 'diagram',
    title: 'Untitled diagram',
    nodes: [
      { id: 'api', label: 'API', items: [{ label: 'routes', meta: 'HTTP' }] },
      { id: 'db', label: 'Database', items: [{ label: 'users', meta: 'table' }, { label: 'sessions', meta: 'table' }] },
    ],
    edges: [{ from: 'api', to: 'db', label: 'reads' }],
  },
  null,
  2,
);

const TOOL_STARTER = `<!doctype html>
<html>
  <head>
    <meta charset="utf-8" />
    <style>
      body { margin: 0; padding: 20px; font-family: system-ui, sans-serif; background: Canvas; color: CanvasText; }
      output { display: block; margin-top: 12px; font-size: 20px; }
    </style>
  </head>
  <body>
    <label>Value <input id="value" type="number" value="2" /></label>
    <output id="result">2</output>
    <script>
      var input = document.getElementById('value');
      var result = document.getElementById('result');
      input.addEventListener('input', function () {
        var value = Number(input.value || 0);
        result.textContent = String(value * value);
      });
    </script>
  </body>
</html>
`;

export function starterSourceFor(type: ArtifactType): string {
  switch (type) {
    case 'document':
      return DOCUMENT_STARTER;
    case 'excalidraw':
      return EXCALIDRAW_STARTER;
    case 'prototype':
    case 'tool':
    case 'custom':
      return type === 'prototype' ? PROTOTYPE_STARTER : TOOL_STARTER;
    default:
      return '';
  }
}

export function starterStateFor(type: ArtifactType): Record<string, unknown> {
  switch (type) {
    case 'canvas':
      return {
        nodes: [
          { id: 'n1', label: 'Start', x: 80, y: 90 },
          { id: 'n2', label: 'Process', x: 300, y: 170 },
          { id: 'n3', label: 'Done', x: 520, y: 90 },
        ],
        edges: [
          { id: 'e1', from: 'n1', to: 'n2' },
          { id: 'e2', from: 'n2', to: 'n3' },
        ],
      };
    case 'visualization':
      return {
        columns: ['month', 'value'],
        rows: [
          { month: 'Jan', value: 12 },
          { month: 'Feb', value: 24 },
          { month: 'Mar', value: 18 },
          { month: 'Apr', value: 32 },
        ],
      };
    case 'notebook':
      return {
        cells: [
          {
            id: 'c1',
            kind: 'markdown',
            source: '# Notebook\n\nAdd notes and code cells. Code runs in a sandboxed frame.',
          },
          { id: 'c2', kind: 'code', source: '1 + 1', output: '' },
        ],
      };
    case 'workflow':
      return {
        nodes: [
          { id: 'n1', title: 'Trigger', x: 60, y: 80 },
          { id: 'n2', title: 'Process', x: 270, y: 80 },
          { id: 'n3', title: 'Finish', x: 480, y: 80 },
        ],
        edges: [
          { id: 'e1', from: 'n1', to: 'n2' },
          { id: 'e2', from: 'n2', to: 'n3' },
        ],
      };
    default:
      return {};
  }
}

export function parseJsonValue(input: string): { ok: true; value: unknown } | { ok: false; error: string } {
  const trimmed = input.trim();
  if (!trimmed) return { ok: false, error: 'Enter JSON first.' };
  try {
    return { ok: true, value: JSON.parse(trimmed) as unknown };
  } catch (cause) {
    return { ok: false, error: cause instanceof Error ? cause.message : 'Invalid JSON.' };
  }
}

export function parseJsonObject(
  input: string,
): { ok: true; value: Record<string, unknown> } | { ok: false; error: string } {
  const parsed = parseJsonValue(input);
  if (!parsed.ok) return parsed;
  if (!parsed.value || typeof parsed.value !== 'object' || Array.isArray(parsed.value)) {
    return { ok: false, error: 'Expected a JSON object.' };
  }
  return { ok: true, value: parsed.value as Record<string, unknown> };
}

export function formatJson(value: unknown): string {
  try {
    return JSON.stringify(value ?? null, null, 2);
  } catch {
    return 'null';
  }
}

export function formatBytes(count: number): string {
  if (!Number.isFinite(count) || count <= 0) return '0 B';
  if (count < 1024) return `${Math.round(count)} B`;
  if (count < 1024 * 1024) return `${(count / 1024).toFixed(1)} KB`;
  return `${(count / (1024 * 1024)).toFixed(1)} MB`;
}

export function formatRelativeTime(timestampMs: number, nowMs = Date.now()): string {
  if (!Number.isFinite(timestampMs) || timestampMs <= 0) return 'unknown time';
  const delta = Math.max(0, nowMs - timestampMs);
  const minutes = Math.floor(delta / 60000);
  if (minutes < 1) return 'just now';
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h ago`;
  const days = Math.floor(hours / 24);
  if (days < 30) return `${days}d ago`;
  try {
    return new Date(timestampMs).toLocaleDateString();
  } catch {
    return `${days}d ago`;
  }
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === 'object' && !Array.isArray(value);
}

function stringValue(value: unknown): string | null {
  return typeof value === 'string' ? value : null;
}

function numberValue(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

function parseSourceObject(source: string): Record<string, unknown> | null {
  const parsed = parseJsonObject(source);
  return parsed.ok ? parsed.value : null;
}

function normalizeNodes(raw: unknown, fallbackLabels: string[]): GraphNode[] {
  if (!Array.isArray(raw)) return [];
  const nodes: GraphNode[] = [];
  raw.forEach((entry, index) => {
    if (!isRecord(entry)) return;
    const id = stringValue(entry.id) ?? `n${index + 1}`;
    const label =
      stringValue(entry.label) ??
      stringValue(entry.title) ??
      stringValue(entry.name) ??
      fallbackLabels[index] ??
      `Node ${index + 1}`;
    const x = numberValue(entry.x) ?? 60 + (index % 4) * 170;
    const y = numberValue(entry.y) ?? 70 + Math.floor(index / 4) * 120;
    nodes.push({ id, label, x, y });
  });
  return nodes;
}

function normalizeEdges(raw: unknown, nodeIds: Set<string>): GraphEdge[] {
  if (!Array.isArray(raw)) return [];
  const edges: GraphEdge[] = [];
  raw.forEach((entry, index) => {
    if (!isRecord(entry)) return;
    const from = stringValue(entry.from) ?? stringValue(entry.source) ?? '';
    const to = stringValue(entry.to) ?? stringValue(entry.target) ?? '';
    if (!from || !to) return;
    if (nodeIds.size > 0 && (!nodeIds.has(from) || !nodeIds.has(to))) return;
    edges.push({
      id: stringValue(entry.id) ?? `e${index + 1}`,
      from,
      to,
      label: stringValue(entry.label) ?? undefined,
    });
  });
  return edges;
}

export function starterGraphFor(type: 'canvas' | 'workflow'): ArtifactGraph {
  const state = starterStateFor(type);
  return normalizeArtifactGraph(state, '', type);
}

export function normalizeArtifactGraph(
  state: Record<string, unknown>,
  source: string,
  type: 'canvas' | 'workflow' = 'canvas',
): ArtifactGraph {
  const fromStateNodes = normalizeNodes(state.nodes, []);
  if (fromStateNodes.length > 0) {
    const ids = new Set(fromStateNodes.map((node) => node.id));
    return { nodes: fromStateNodes, edges: normalizeEdges(state.edges, ids) };
  }
  const sourceObject = parseSourceObject(source);
  if (sourceObject) {
    const fromSource = normalizeNodes(sourceObject.nodes, []);
    if (fromSource.length > 0) {
      const ids = new Set(fromSource.map((node) => node.id));
      return { nodes: fromSource, edges: normalizeEdges(sourceObject.edges, ids) };
    }
  }
  const fallback = starterStateFor(type);
  const nodes = normalizeNodes(fallback.nodes, []);
  const ids = new Set(nodes.map((node) => node.id));
  return { nodes, edges: normalizeEdges(fallback.edges, ids) };
}

export function normalizeNotebookCells(state: Record<string, unknown>): NotebookCell[] {
  const raw = state.cells;
  if (!Array.isArray(raw)) return normalizeNotebookCells(starterStateFor('notebook'));
  const cells: NotebookCell[] = [];
  raw.forEach((entry, index) => {
    if (!isRecord(entry)) return;
    const kind = entry.kind === 'code' ? 'code' : 'markdown';
    const source = stringValue(entry.source) ?? stringValue(entry.text) ?? '';
    const output = stringValue(entry.output) ?? undefined;
    cells.push({
      id: stringValue(entry.id) ?? `c${index + 1}`,
      kind,
      source,
      output,
    });
  });
  return cells;
}

function rowsFromArray(raw: unknown[]): Record<string, unknown>[] {
  return raw.map((entry, index) => {
    if (isRecord(entry)) return entry;
    return { index: index + 1, value: entry };
  });
}

function columnsForRows(rows: Record<string, unknown>[]): string[] {
  const columns: string[] = [];
  for (const row of rows) {
    for (const key of Object.keys(row)) {
      if (!columns.includes(key)) columns.push(key);
    }
    if (columns.length >= 12) break;
  }
  return columns;
}

function seriesFromRows(
  rows: Record<string, unknown>[],
  columns: string[],
): VizSeriesPoint[] {
  const numericColumn = columns.find((column) =>
    rows.some((row) => numberValue(row[column]) !== null),
  );
  if (!numericColumn) return [];
  const labelColumn = columns.find((column) => column !== numericColumn);
  const series: VizSeriesPoint[] = [];
  rows.forEach((row, index) => {
    const value = numberValue(row[numericColumn]);
    if (value === null) return;
    const label =
      (labelColumn ? stringValue(row[labelColumn]) : null) ??
      stringValue(row.label) ??
      stringValue(row.name) ??
      String(index + 1);
    series.push({ label, value });
  });
  return series;
}

export function extractVisualizationData(
  state: Record<string, unknown>,
  source: string,
): VizData {
  const sourceObject = parseSourceObject(source);
  const candidates: Record<string, unknown>[] = [state];
  if (sourceObject) candidates.push(sourceObject);
  // A JSON array root is also a valid source payload.
  const parsedSource = parseJsonValue(source);
  if (parsedSource.ok && Array.isArray(parsedSource.value)) {
    const rows = rowsFromArray(parsedSource.value);
    const columns = columnsForRows(rows);
    return { columns, rows, series: seriesFromRows(rows, columns) };
  }

  for (const candidate of candidates) {
    const rawRows = Array.isArray(candidate.rows)
      ? candidate.rows
      : Array.isArray(candidate.data)
        ? candidate.data
        : null;
    if (rawRows) {
      const rows = rowsFromArray(rawRows);
      const declared = Array.isArray(candidate.columns)
        ? candidate.columns.filter((column): column is string => typeof column === 'string')
        : [];
      const columns = declared.length > 0 ? declared : columnsForRows(rows);
      const series = seriesFromRows(rows, columns);
      if (columns.length > 0 || rows.length > 0) return { columns, rows, series };
    }

    if (Array.isArray(candidate.series)) {
      const series: VizSeriesPoint[] = [];
      candidate.series.forEach((entry, index) => {
        if (isRecord(entry)) {
          const value =
            numberValue(entry.value) ?? numberValue(entry.y) ?? numberValue(entry.count);
          if (value === null) return;
          const label =
            stringValue(entry.label) ??
            stringValue(entry.name) ??
            stringValue(entry.x) ??
            String(index + 1);
          series.push({ label, value });
        } else {
          const value = numberValue(entry);
          if (value !== null) series.push({ label: String(index + 1), value });
        }
      });
      if (series.length > 0) {
        const rows = series.map((point) => ({ label: point.label, value: point.value }));
        return { columns: ['label', 'value'], rows, series };
      }
    }

    if (Array.isArray(candidate.labels) && Array.isArray(candidate.values)) {
      const labels: unknown[] = candidate.labels;
      const values: unknown[] = candidate.values;
      const series: VizSeriesPoint[] = [];
      values.forEach((value, index) => {
        const numeric = numberValue(value);
        if (numeric === null) return;
        const label = stringValue(labels[index]) ?? String(index + 1);
        series.push({ label, value: numeric });
      });
      if (series.length > 0) {
        const rows = series.map((point) => ({ label: point.label, value: point.value }));
        return { columns: ['label', 'value'], rows, series };
      }
    }
  }

  return { columns: [], rows: [], series: [] };
}

export function formatCellValue(value: unknown): string {
  if (value === null || value === undefined) return '';
  if (typeof value === 'object') return formatJson(value);
  return String(value);
}
