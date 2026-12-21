// Pure helpers for the database panel. Kept out of the component so the
// SQL-default and qualification rules are unit-testable without Monaco.
import type { DatabaseProfile, DatabaseSchema, DatabaseTable } from '../../lib/api/database';

export const SQLITE_DEFAULT_SQL = [
  'SELECT name, type',
  'FROM sqlite_master',
  "WHERE type IN ('table', 'view')",
  'ORDER BY name;',
].join('\n');

export const POSTGRES_DEFAULT_SQL = [
  'SELECT table_schema, table_name, table_type',
  'FROM information_schema.tables',
  "WHERE table_schema NOT IN ('pg_catalog', 'information_schema')",
  'ORDER BY 1, 2;',
].join('\n');

export function defaultSqlFor(kind: string | null | undefined): string {
  return kind === 'postgres' ? POSTGRES_DEFAULT_SQL : SQLITE_DEFAULT_SQL;
}

/** True while the editor still holds either untouched template. */
export function isDefaultSql(sql: string): boolean {
  const value = sql.trim();
  return value === SQLITE_DEFAULT_SQL.trim() || value === POSTGRES_DEFAULT_SQL.trim();
}

export function quoteIdent(name: string): string {
  return `"${name.replace(/"/g, '""')}"`;
}

/** `schema.table` when needed, so same-named tables in two schemas differ. */
export function tableReference(table: Pick<DatabaseTable, 'schema' | 'name'>): string {
  return table.schema
    ? `${quoteIdent(table.schema)}.${quoteIdent(table.name)}`
    : quoteIdent(table.name);
}

export function profileLocation(profile: DatabaseProfile): string {
  return profile.kind === 'postgres'
    ? `${profile.host}:${profile.port}/${profile.database}`
    : profile.path;
}

export function blankPostgresProfile(): DatabaseProfile {
  return {
    id: '',
    name: '',
    kind: 'postgres',
    path: '',
    readOnly: true,
    host: 'localhost',
    port: 5432,
    database: '',
    user: 'postgres',
    sslMode: 'prefer',
    sslInsecure: false,
    password: '',
    hasPassword: false,
  };
}

/* -- Schema -> diagram document -------------------------------------------- */

/**
 * Best-effort column flags from the schema payload (which carries columns and
 * indexes, not constraint metadata). Shared by the ERD cards and the saved
 * Excalidraw document so both say the same thing about a column.
 */
export function columnFacts(table: DatabaseTable, column: string) {
  const referencedBy = table.foreignKeys.some((fk) => fk.to === column);
  const primaryKey = column === 'id' || referencedBy;
  const lower = column.toLowerCase();
  const unique = table.indexes.some((index) => {
    const i = index.toLowerCase();
    return i.includes('unique') && i.includes(lower);
  });
  const identity = primaryKey && /int|serial/i.test(
    table.columns.find((c) => c.name === column)?.declType ?? '',
  );
  return { primaryKey, identity, unique, nullable: !primaryKey };
}

/** Result line shown under the schema toolbar after saving a diagram. */
export interface SchemaDiagramStatus {
  tone: 'ok' | 'error';
  text: string;
  artifactId?: string;
}

/** One node per table, one item per column, one edge per foreign key. */
export interface SchemaDiagramItem {
  label: string;
  meta?: string;
  badges?: string[];
}

export interface SchemaDiagramNode {
  id: string;
  label: string;
  items: SchemaDiagramItem[];
}

export interface SchemaDiagramEdge {
  from: string;
  to: string;
  label?: string;
}

export interface SchemaDiagramDocument {
  kind: 'database';
  title: string;
  caption: string;
  source: string;
  nodes: SchemaDiagramNode[];
  edges: SchemaDiagramEdge[];
}

/** Stable node id: mirrors the Rust `diagram` tool's `table:<name>` ids. */
export function schemaNodeId(table: Pick<DatabaseTable, 'schema' | 'name'>): string {
  const schema = table.schema && table.schema !== 'public' ? `${table.schema}.` : '';
  return `table:${schema}${table.name}`;
}

/** A short, human title for the diagram: the database's own name. */
export function schemaDiagramTitle(schema: DatabaseSchema): string {
  const location = schema.location.trim();
  if (!location) return 'Database diagram';
  const leaf = location.split(/[\\/]/).filter(Boolean).pop() ?? location;
  return `Database · ${leaf}`;
}

/**
 * Turn the live schema into the card document the Excalidraw viewer renders.
 * Nodes are tables, items are columns with PK/FK/UQ badges, and edges are
 * foreign keys (child -> parent, labelled 1:N like the Rust tool).
 */
export function schemaToDiagramDocument(schema: DatabaseSchema): SchemaDiagramDocument {
  const byName = new Map<string, DatabaseTable>();
  for (const table of schema.tables) {
    if (!byName.has(table.name)) byName.set(table.name, table);
  }
  const nodes: SchemaDiagramNode[] = schema.tables.map((table) => ({
    id: schemaNodeId(table),
    label: table.name,
    items: table.columns.map((column) => {
      const facts = columnFacts(table, column.name);
      const fk = table.foreignKeys.find((entry) => entry.from === column.name);
      const badges: string[] = [];
      if (facts.primaryKey) badges.push('PK');
      if (fk) badges.push('FK');
      if (facts.unique) badges.push('UQ');
      const meta = [column.declType ?? undefined, fk ? `→ ${fk.table}.${fk.to}` : undefined]
        .filter((part): part is string => Boolean(part))
        .join(' ');
      return { label: column.name, meta: meta || undefined, badges: badges.length ? badges : undefined };
    }),
  }));
  const edges: SchemaDiagramEdge[] = [];
  const seen = new Set<string>();
  for (const table of schema.tables) {
    for (const fk of table.foreignKeys) {
      const target = byName.get(fk.table) ?? schema.tables.find((t) => t.name === fk.table);
      if (!target) continue;
      const child = schemaNodeId(table);
      const parent = schemaNodeId(target);
      const key = `${parent}->${child}`;
      if (parent === child || seen.has(key)) continue;
      seen.add(key);
      // Parent -> child, labelled 1:N, exactly like the Rust diagram tool.
      edges.push({ from: parent, to: child, label: '1:N' });
    }
  }
  return {
    kind: 'database',
    title: schemaDiagramTitle(schema),
    caption: `${schema.tables.length} table${schema.tables.length === 1 ? '' : 's'} · ${edges.length} relation${edges.length === 1 ? '' : 's'} · ${schema.kind}`,
    source: schema.location,
    nodes,
    edges,
  };
}
