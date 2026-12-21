// Schema diagram (ERD) for the Database full view.
//
// Tables are draggable cards on a dotted canvas, with foreign keys drawn as
// curves behind them. Layout is deterministic and local: a compact masonry
// auto-layout is the starting point, then the user can move cards around.
import { useEffect, useMemo, useRef, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  TableIcon as Table01Icon,
  KeyIcon as Key01Icon,
  HashIcon as HashtagIcon,
  FingerprintIcon as FingerPrintIcon,
  DiamondIcon as Diamond01Icon,
  DiamondIcon as Diamond02Icon,
  CopyIcon as Copy01Icon,
  LayoutIcon as Layout01Icon,
  MagnifyingGlassIcon as Search01Icon,
  CheckIcon as Tick02Icon,
  GraphIcon,
} from '@phosphor-icons/react';
import type { DatabaseSchema, DatabaseTable } from '../../lib/api/database';
import { Loader } from '../../packages/motion';
import { columnFacts, type SchemaDiagramStatus } from './databaseModel';
import './schema-diagram.css';

const CARD_W = 252;
const HEADER_H = 36;
const ROW_H = 22;
const COL_GAP = 72;
const ROW_GAP = 42;

type Position = { x: number; y: number };

function tableKey(table: DatabaseTable): string {
  return `${table.schema ?? ''}:${table.name}`;
}

function tableHeight(table: DatabaseTable): number {
  return HEADER_H + table.columns.length * ROW_H + 10;
}

function autoLayout(tables: DatabaseTable[]): Record<string, Position> {
  const columns = Math.max(2, Math.min(4, Math.ceil(Math.sqrt(tables.length))));
  const heights = Array.from({ length: columns }, () => 32);
  const positions: Record<string, Position> = {};
  for (const table of [...tables].sort((a, b) => a.name.localeCompare(b.name))) {
    const column = heights.indexOf(Math.min(...heights));
    positions[tableKey(table)] = { x: 36 + column * (CARD_W + COL_GAP), y: heights[column] };
    heights[column] += tableHeight(table) + ROW_GAP;
  }
  return positions;
}

function quote(name: string): string {
  return `"${name.replace(/"/g, '""')}"`;
}

function tableRef(table: DatabaseTable): string {
  const prefix = table.schema && table.schema !== 'public' ? `${quote(table.schema)}.` : '';
  return `${prefix}${quote(table.name)}`;
}

function copySql(schema: DatabaseSchema): string {
  const parts: string[] = [];
  for (const table of schema.tables) {
    const lines: string[] = [];
    for (const column of table.columns) {
      const facts = columnFacts(table, column.name);
      lines.push(
        `  ${quote(column.name)} ${column.declType ?? 'TEXT'}${facts.primaryKey ? ' PRIMARY KEY' : ''}${facts.nullable ? '' : ' NOT NULL'}`,
      );
    }
    for (const fk of table.foreignKeys) {
      lines.push(`  FOREIGN KEY (${quote(fk.from)}) REFERENCES ${quote(fk.table)} (${quote(fk.to)})`);
    }
    parts.push(`CREATE TABLE ${tableRef(table)} (\n${lines.join(',\n')}\n);`);
  }
  return `${parts.join('\n\n')}\n`;
}

function ColumnGlyph({ kind }: { kind: 'key' | 'identity' | 'unique' | 'nullable' | 'required' }) {
  const icon = kind === 'key'
    ? Key01Icon
    : kind === 'identity'
      ? HashtagIcon
      : kind === 'unique'
        ? FingerPrintIcon
        : kind === 'nullable'
          ? Diamond01Icon
          : Diamond02Icon;
  return (
    <span className={`haru-erd-glyph ${kind}`} title={kind}>
      <PhosphorIcon icon={icon} size={9} strokeWidth={1.5} color="currentColor" />
    </span>
  );
}

export interface SchemaDiagramProps {
  schema: DatabaseSchema;
  /** Persist this schema as an Excalidraw artifact; omitted when unavailable. */
  onSaveDiagram?: () => void;
  savingDiagram?: boolean;
  diagramStatus?: SchemaDiagramStatus | null;
}

export default function SchemaDiagram({
  schema,
  onSaveDiagram,
  savingDiagram = false,
  diagramStatus = null,
}: SchemaDiagramProps) {
  const [positions, setPositions] = useState<Record<string, Position>>(() => autoLayout(schema.tables));
  const [drag, setDrag] = useState<{ key: string; startX: number; startY: number; originX: number; originY: number } | null>(null);
  const [query, setQuery] = useState('');
  const [schemaFilter, setSchemaFilter] = useState('all');
  const [copied, setCopied] = useState(false);
  const copyTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  const schemas = useMemo(
    () => Array.from(new Set(schema.tables.map((t) => t.schema ?? 'public'))).sort(),
    [schema.tables],
  );

  const visibleTables = useMemo(
    () => schema.tables.filter((t) => schemaFilter === 'all' || (t.schema ?? 'public') === schemaFilter),
    [schema.tables, schemaFilter],
  );

  const needle = query.trim().toLowerCase();

  useEffect(() => {
    setPositions(autoLayout(schema.tables));
    setQuery('');
    setSchemaFilter('all');
  }, [schema.profileId, schema.tables]);

  useEffect(() => {
    if (!drag) return;
    const move = (event: PointerEvent) => {
      setPositions((prev) => ({
        ...prev,
        [drag.key]: {
          x: Math.max(8, drag.originX + event.clientX - drag.startX),
          y: Math.max(8, drag.originY + event.clientY - drag.startY),
        },
      }));
    };
    const up = () => setDrag(null);
    window.addEventListener('pointermove', move);
    window.addEventListener('pointerup', up);
    return () => {
      window.removeEventListener('pointermove', move);
      window.removeEventListener('pointerup', up);
    };
  }, [drag]);

  useEffect(() => () => {
    if (copyTimer.current) clearTimeout(copyTimer.current);
  }, []);

  const byName = useMemo(() => {
    const map = new Map<string, DatabaseTable>();
    for (const table of schema.tables) map.set(table.name, table);
    return map;
  }, [schema.tables]);

  const width = Math.max(
    720,
    ...visibleTables.map((t) => (positions[tableKey(t)]?.x ?? 0) + CARD_W + 72),
  );
  const height = Math.max(
    520,
    ...visibleTables.map((t) => (positions[tableKey(t)]?.y ?? 0) + tableHeight(t) + 96),
  );

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(copySql(schema));
      setCopied(true);
      if (copyTimer.current) clearTimeout(copyTimer.current);
      copyTimer.current = setTimeout(() => setCopied(false), 1400);
    } catch {
      /* clipboard unavailable */
    }
  };

  const linePath = (source: DatabaseTable, fkColumn: string, target: DatabaseTable, targetColumn: string) => {
    const a = positions[tableKey(source)];
    const b = positions[tableKey(target)];
    if (!a || !b) return null;
    const sRow = Math.max(0, source.columns.findIndex((c) => c.name === fkColumn));
    const tRow = Math.max(0, target.columns.findIndex((c) => c.name === targetColumn));
    const forwards = b.x >= a.x;
    const x1 = a.x + (forwards ? CARD_W : 0);
    const y1 = a.y + HEADER_H + sRow * ROW_H + ROW_H / 2;
    const x2 = b.x + (forwards ? 0 : CARD_W);
    const y2 = b.y + HEADER_H + tRow * ROW_H + ROW_H / 2;
    const bend = Math.max(40, Math.abs(x2 - x1) * 0.45);
    const c1 = forwards ? x1 + bend : x1 - bend;
    const c2 = forwards ? x2 - bend : x2 + bend;
    return `M ${x1} ${y1} C ${c1} ${y1}, ${c2} ${y2}, ${x2} ${y2}`;
  };

  return (
    <div className="haru-erd">
      <div className="haru-erd-toolbar">
        <select
          className="haru-erd-select"
          value={schemaFilter}
          onChange={(event) => setSchemaFilter(event.target.value)}
          aria-label="Schema"
        >
          <option value="all">schema · all</option>
          {schemas.map((s) => <option key={s} value={s}>schema {s}</option>)}
        </select>

        <label className="haru-erd-search">
          <PhosphorIcon icon={Search01Icon} size={13} strokeWidth={1.5} color="var(--text-dim)" />
          <input
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder="Find table…"
            aria-label="Find table"
            spellCheck={false}
          />
        </label>

        <span style={{ flex: 1 }} />

        <button type="button" className="haru-erd-btn" onClick={() => void copy()}>
          <PhosphorIcon icon={copied ? Tick02Icon : Copy01Icon} size={13} strokeWidth={1.5} color="currentColor" />
          {copied ? 'Copied' : 'Copy as SQL'}
        </button>
        <button
          type="button"
          className="haru-erd-btn"
          onClick={onSaveDiagram}
          disabled={!onSaveDiagram || savingDiagram}
          title="Save this schema as an Excalidraw diagram artifact"
        >
          {savingDiagram ? (
            <Loader variant="dots" size={3} gap={2} />
          ) : (
            <PhosphorIcon icon={GraphIcon} size={13} strokeWidth={1.5} color="currentColor" />
          )}
          {savingDiagram ? 'Saving…' : 'Save as diagram'}
        </button>
        <button
          type="button"
          className="haru-erd-btn"
          onClick={() => setPositions(autoLayout(schema.tables))}
        >
          <PhosphorIcon icon={Layout01Icon} size={13} strokeWidth={1.5} color="currentColor" />
          Auto layout
        </button>
      </div>

      {diagramStatus && (
        <div
          className={`haru-erd-status${diagramStatus.tone === 'error' ? ' is-error' : ''}`}
          role={diagramStatus.tone === 'error' ? 'alert' : 'status'}
        >
          <span>{diagramStatus.text}</span>
          {diagramStatus.artifactId && <code>{diagramStatus.artifactId}</code>}
        </div>
      )}

      <div className="haru-erd-canvas-wrap">
        <div className="haru-erd-canvas" style={{ width, height }}>
          <svg className="haru-erd-lines" width={width} height={height} aria-hidden="true">
            <defs>
              <marker id="haru-erd-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
                <path d="M 0 0 L 10 5 L 0 10 z" fill="var(--text-faint)" />
              </marker>
            </defs>
            {schema.tables.flatMap((source) => source.foreignKeys.map((fk, i) => {
              const target = byName.get(fk.table);
              if (!target || !visibleTables.includes(source) || !visibleTables.includes(target)) return null;
              const d = linePath(source, fk.from, target, fk.to);
              if (!d) return null;
              return (
                <path
                  key={`${tableKey(source)}:${fk.from}:${i}`}
                  d={d}
                  className="haru-erd-line"
                  markerEnd="url(#haru-erd-arrow)"
                />
              );
            }))}
          </svg>

          {visibleTables.map((table) => {
            const pos = positions[tableKey(table)] ?? { x: 36, y: 36 };
            const dim = needle.length > 0 && !table.name.toLowerCase().includes(needle);
            return (
              <div
                key={tableKey(table)}
                className="haru-erd-card"
                data-dim={dim || undefined}
                style={{ left: pos.x, top: pos.y, width: CARD_W }}
              >
                <div
                  className="haru-erd-card-head"
                  onPointerDown={(event) => {
                    if ((event.target as HTMLElement).closest('button')) return;
                    setDrag({
                      key: tableKey(table),
                      startX: event.clientX,
                      startY: event.clientY,
                      originX: pos.x,
                      originY: pos.y,
                    });
                  }}
                  title="Drag to move"
                >
                  <PhosphorIcon icon={Table01Icon} size={12} strokeWidth={1.5} color="var(--text-dim)" />
                  <span className="haru-erd-table-name">
                    {table.schema && table.schema !== 'public' && <span className="haru-erd-schema">{table.schema}.</span>}
                    {table.name}
                  </span>
                  <span className="haru-erd-kind">{table.kind}</span>
                </div>
                <div className="haru-erd-cols">
                  {table.columns.map((column) => {
                    const facts = columnFacts(table, column.name);
                    return (
                      <div key={column.name} className="haru-erd-col" title={`${column.name} ${column.declType ?? ''}`.trim()}>
                        <span className="haru-erd-glyphs">
                          {facts.primaryKey && <ColumnGlyph kind="key" />}
                          {facts.identity && <ColumnGlyph kind="identity" />}
                          {facts.unique && <ColumnGlyph kind="unique" />}
                          <ColumnGlyph kind={facts.nullable ? 'nullable' : 'required'} />
                        </span>
                        <span className="haru-erd-col-name">{column.name}</span>
                        <span className="haru-erd-col-type">{column.declType ?? 'any'}</span>
                      </div>
                    );
                  })}
                </div>
              </div>
            );
          })}

          {visibleTables.length === 0 && (
            <div className="haru-erd-empty">
              <PhosphorIcon icon={Table01Icon} size={26} strokeWidth={1.3} color="var(--text-faint)" />
              <span>No tables in this schema.</span>
            </div>
          )}
        </div>
      </div>

      <div className="haru-erd-legend" aria-label="Column legend">
        <span><ColumnGlyph kind="key" /> Primary key</span>
        <span><ColumnGlyph kind="identity" /> Identity</span>
        <span><ColumnGlyph kind="unique" /> Unique</span>
        <span><ColumnGlyph kind="nullable" /> Nullable</span>
        <span><ColumnGlyph kind="required" /> Non-Nullable</span>
      </div>
    </div>
  );
}
