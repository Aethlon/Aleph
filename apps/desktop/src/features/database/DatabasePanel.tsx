// Database explorer - SQLite and PostgreSQL connections, schema tree, SQL
// editor and a result grid. The Rust side owns every connection; this panel
// never touches a database file or socket directly.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import Editor, { type OnMount } from '@monaco-editor/react';
import { open } from '@tauri-apps/plugin-dialog';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  PlusIcon as Add01Icon,
  WarningCircleIcon as AlertCircleIcon,
  XIcon as Cancel01Icon,
  CloudIcon as CloudServerIcon,
  DatabaseIcon as Database02Icon,
  TrashIcon as Delete02Icon,
  PencilSimpleIcon as PencilEdit01Icon,
  PlayIcon,
  ArrowClockwiseIcon as RefreshIcon,
  DatabaseIcon as SqlIcon,
  TableIcon as Table01Icon,
  CheckIcon as Tick02Icon,
} from '@phosphor-icons/react';
import {
  dbDeleteProfile,
  dbListProfiles,
  dbOpen,
  dbQuery,
  dbSaveProfile,
  dbSaveSchemaDiagram,
  dbTestProfile,
  type DatabaseCell,
  type DatabaseProfile,
  type DatabaseQueryResult,
  type DatabaseSchema,
  type DatabaseTable,
} from '../../lib/api/database';
import { activeHaruThemeName } from '../../lib/editor/monacoSetup';
import { Loader } from '../../packages/motion';
import { useHaruStore } from '../../store/haruStore';
import {
  blankPostgresProfile,
  defaultSqlFor,
  isDefaultSql,
  profileLocation,
  schemaToDiagramDocument,
  tableReference,
  type SchemaDiagramStatus,
} from './databaseModel';
import SchemaDiagram from './SchemaDiagram';
import './database.css';

/* A browser-only sample so the ERD can be reviewed without a Tauri backend. */
const DEV_PREVIEW = import.meta.env.DEV && typeof window !== 'undefined' && !('__TAURI_INTERNALS__' in window);

const DEMO_SCHEMA: DatabaseSchema = {
  profileId: 'demo',
  kind: 'postgres',
  location: 'demo.local:5432/haru',
  readOnly: true,
  tables: [
    {
      name: 'profiles', schema: 'public', kind: 'table',
      indexes: ['profiles_pkey', 'profiles_email_unique'],
      columns: [
        { name: 'id', declType: 'uuid' }, { name: 'email', declType: 'text' },
        { name: 'name', declType: 'text' }, { name: 'avatar_url', declType: 'text' },
        { name: 'plan', declType: 'text' }, { name: 'created_at', declType: 'timestamptz' },
      ],
      foreignKeys: [],
    },
    {
      name: 'documents', schema: 'public', kind: 'table',
      indexes: ['documents_pkey'],
      columns: [
        { name: 'id', declType: 'uuid' }, { name: 'owner_id', declType: 'uuid' },
        { name: 'name', declType: 'text' }, { name: 'kind', declType: 'text' },
        { name: 'size_bytes', declType: 'int8' }, { name: 'status', declType: 'text' },
        { name: 'created_at', declType: 'timestamptz' },
      ],
      foreignKeys: [{ table: 'profiles', from: 'owner_id', to: 'id' }],
    },
    {
      name: 'document_versions', schema: 'public', kind: 'table',
      indexes: ['document_versions_pkey'],
      columns: [
        { name: 'id', declType: 'uuid' }, { name: 'document_id', declType: 'uuid' },
        { name: 'version', declType: 'int4' }, { name: 'size_bytes', declType: 'int8' },
        { name: 'storage_path', declType: 'text' }, { name: 'created_at', declType: 'timestamptz' },
      ],
      foreignKeys: [{ table: 'documents', from: 'document_id', to: 'id' }],
    },
    {
      name: 'storage_connections', schema: 'public', kind: 'table',
      indexes: ['storage_connections_pkey'],
      columns: [
        { name: 'id', declType: 'uuid' }, { name: 'owner_id', declType: 'uuid' },
        { name: 'provider', declType: 'text' }, { name: 'label', declType: 'text' },
        { name: 'region', declType: 'text' }, { name: 'bucket', declType: 'text' },
        { name: 'created_at', declType: 'timestamptz' },
      ],
      foreignKeys: [{ table: 'profiles', from: 'owner_id', to: 'id' }],
    },
    {
      name: 'agent_run_documents', schema: 'public', kind: 'table',
      indexes: ['agent_run_documents_pkey'],
      columns: [
        { name: 'id', declType: 'uuid' }, { name: 'run_id', declType: 'uuid' },
        { name: 'document_id', declType: 'uuid' }, { name: 'permission', declType: 'text' },
        { name: 'pages', declType: 'int4' }, { name: 'exported_at', declType: 'timestamptz' },
      ],
      foreignKeys: [{ table: 'documents', from: 'document_id', to: 'id' }],
    },
  ],
};

function CellValue({ value }: { value: DatabaseCell }) {
  if (value === null) return <span className="haru-db-null">NULL</span>;
  if (typeof value === 'number') return <span className="haru-db-number">{value}</span>;
  if (typeof value === 'boolean') return <span className="haru-db-number">{String(value)}</span>;
  if (typeof value === 'object') {
    return <span className="haru-db-json">{JSON.stringify(value)}</span>;
  }
  return <span>{value}</span>;
}

function TableNode({ table, onPreview }: { table: DatabaseTable; onPreview: () => void }) {
  const [open, setOpen] = useState(false);
  const reference = tableReference(table);
  return (
    <div className="haru-db-table">
      <div className="haru-db-table-head">
        <button className="haru-db-table-toggle" onClick={() => setOpen((v) => !v)} title={reference}>
          <PhosphorIcon icon={Table01Icon} size={12} strokeWidth={1.6} color="var(--text-dim)" />
          {table.schema && table.schema !== 'public' && (
            <span className="haru-db-table-schema">{table.schema}.</span>
          )}
          <span className="haru-db-table-name">{table.name}</span>
          <span className="haru-db-table-kind">{table.kind}</span>
        </button>
        <button className="haru-db-table-play" onClick={onPreview} title={`Preview ${reference}`}>
          <PhosphorIcon icon={PlayIcon} size={11} strokeWidth={1.8} />
        </button>
      </div>
      {open && (
        <div className="haru-db-columns">
          {table.columns.map((c) => (
            <div key={c.name} className="haru-db-column" title={c.declType ?? ''}>
              <span className="haru-db-column-name">{c.name}</span>
              <span className="haru-db-column-type">{c.declType ?? 'ANY'}</span>
            </div>
          ))}
          {table.foreignKeys.map((fk, i) => (
            <div key={`${fk.from}:${i}`} className="haru-db-fk" title={`${fk.from} → ${fk.table}.${fk.to}`}>
              {fk.from} → {fk.table}.{fk.to}
            </div>
          ))}
          {table.indexes.length > 0 && (
            <div className="haru-db-indexes">idx · {table.indexes.join(', ')}</div>
          )}
        </div>
      )}
    </div>
  );
}

function ConnectionDialog({
  draft,
  saving,
  testing,
  note,
  error,
  onChange,
  onTest,
  onSave,
  onClose,
}: {
  draft: DatabaseProfile;
  saving: boolean;
  testing: boolean;
  note: string | null;
  error: string | null;
  onChange: (next: DatabaseProfile) => void;
  onTest: () => void;
  onSave: () => void;
  onClose: () => void;
}) {
  const busy = saving || testing;
  const valid = draft.host.trim() && draft.database.trim() && draft.user.trim();
  const field = (
    key: keyof DatabaseProfile,
    label: string,
    props: { placeholder?: string; type?: string; autoFocus?: boolean; wide?: boolean } = {},
  ) => (
    <label className={`haru-db-field${props.wide ? ' wide' : ''}`}>
      <span>{label}</span>
      <input
        type={props.type ?? 'text'}
        value={String(draft[key] ?? '')}
        placeholder={props.placeholder}
        autoFocus={props.autoFocus}
        spellCheck={false}
        disabled={busy}
        onChange={(e) => onChange({ ...draft, [key]: e.target.value })}
      />
    </label>
  );

  return (
    <div
      className="haru-db-dialog-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !busy) onClose();
      }}
    >
      <form
        className="haru-db-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="haru-db-dialog-title"
        onSubmit={(e) => {
          e.preventDefault();
          if (valid && !busy) onSave();
        }}
      >
        <header className="haru-db-dialog-head">
          <span className="haru-db-dialog-title" id="haru-db-dialog-title">
            <PhosphorIcon icon={CloudServerIcon} size={15} strokeWidth={1.7} color="var(--accent)" />
            {draft.id ? 'Edit PostgreSQL connection' : 'Add PostgreSQL connection'}
          </span>
          <button type="button" className="haru-db-icon-btn" onClick={onClose} disabled={busy} title="Close">
            <PhosphorIcon icon={Cancel01Icon} size={14} strokeWidth={1.6} />
          </button>
        </header>

        <div className="haru-db-form-grid">
          {field('name', 'Name', { placeholder: 'Optional label', wide: true })}
          {field('host', 'Host', { placeholder: 'localhost', autoFocus: true })}
          <label className="haru-db-field">
            <span>Port</span>
            <input
              type="number"
              min={1}
              max={65535}
              value={draft.port}
              disabled={busy}
              onChange={(e) => onChange({ ...draft, port: Number(e.target.value) || 5432 })}
            />
          </label>
          {field('database', 'Database', { placeholder: 'postgres' })}
          {field('user', 'User', { placeholder: 'postgres' })}
          {field('password', 'Password', {
            type: 'password',
            placeholder: draft.hasPassword ? 'Stored password (unchanged)' : 'Optional',
            wide: true,
          })}
          <label className="haru-db-field wide">
            <span>SSL mode</span>
            <select
              value={draft.sslMode}
              disabled={busy}
              onChange={(e) => onChange({ ...draft, sslMode: e.target.value })}
            >
              <option value="prefer">prefer — TLS when the server offers it</option>
              <option value="require">require — fail if TLS is unavailable</option>
              <option value="disable">disable — plaintext (local only)</option>
            </select>
          </label>
        </div>

        <label className="haru-db-check">
          <input
            type="checkbox"
            checked={draft.readOnly}
            disabled={busy}
            onChange={(e) => onChange({ ...draft, readOnly: e.target.checked })}
          />
          <span>Read-only connection</span>
          <small>Writes are rejected until this is turned off.</small>
        </label>
        <label className="haru-db-check">
          <input
            type="checkbox"
            checked={draft.sslInsecure}
            disabled={busy || draft.sslMode === 'disable'}
            onChange={(e) => onChange({ ...draft, sslInsecure: e.target.checked })}
          />
          <span>Allow self-signed certificate</span>
          <small>Only for servers whose TLS certificate is not trusted.</small>
        </label>

        {error && <div className="haru-db-dialog-error" role="alert">{error}</div>}
        {note && <div className="haru-db-dialog-note" role="status" title={note}>{note}</div>}

        <footer className="haru-db-dialog-actions">
          <button type="button" className="haru-db-secondary" onClick={onTest} disabled={busy || !valid}>
            {testing ? <Loader variant="dots" size={3} gap={2} /> : <PhosphorIcon icon={Tick02Icon} size={12} strokeWidth={1.7} />}
            Test connection
          </button>
          <span className="haru-db-spacer" />
          <button type="button" className="haru-db-secondary" onClick={onClose} disabled={busy}>
            Cancel
          </button>
          <button type="submit" className="haru-db-primary" disabled={busy || !valid}>
            {saving ? <Loader variant="dots" size={3} gap={2} /> : <PhosphorIcon icon={CloudServerIcon} size={12} strokeWidth={1.7} />}
            Save &amp; connect
          </button>
        </footer>
      </form>
    </div>
  );
}

export default function DatabasePanel() {
  const [profiles, setProfiles] = useState<DatabaseProfile[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [schema, setSchema] = useState<DatabaseSchema | null>(null);
  const [view, setView] = useState<'schema' | 'sql'>('schema');
  const [sql, setSql] = useState(defaultSqlFor('sqlite'));
  const [result, setResult] = useState<DatabaseQueryResult | null>(null);
  const [loadingProfiles, setLoadingProfiles] = useState(false);
  const [opening, setOpening] = useState(false);
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [draft, setDraft] = useState<DatabaseProfile | null>(null);
  const [draftError, setDraftError] = useState<string | null>(null);
  const [testNote, setTestNote] = useState<string | null>(null);
  const [testing, setTesting] = useState(false);
  const [saving, setSaving] = useState(false);
  const runRef = useRef<() => void>(() => {});
  const schemaRequestRef = useRef(0);
  const queryRequestRef = useRef(0);

  const active = useMemo(() => profiles.find((p) => p.id === activeId) ?? null, [profiles, activeId]);
  const projectDir = useHaruStore((s) => s.currentProject?.path ?? null);
  const [diagramSaving, setDiagramSaving] = useState(false);
  const [diagramStatus, setDiagramStatus] = useState<SchemaDiagramStatus | null>(null);

  const loadProfiles = useCallback(async () => {
    setLoadingProfiles(true);
    try {
      const next = await dbListProfiles();
      setProfiles(next);
      setActiveId((cur) => (cur && next.some((p) => p.id === cur) ? cur : next[0]?.id ?? null));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoadingProfiles(false);
    }
  }, []);

  useEffect(() => { void loadProfiles(); }, [loadProfiles]);

  const loadSchema = useCallback(async (profileId: string) => {
    const request = ++schemaRequestRef.current;
    setOpening(true);
    setError(null);
    try {
      const next = await dbOpen(profileId);
      if (request === schemaRequestRef.current) setSchema(next);
    } catch (e) {
      if (request === schemaRequestRef.current) {
        setError(e instanceof Error ? e.message : String(e));
        setSchema(null);
      }
    } finally {
      if (request === schemaRequestRef.current) setOpening(false);
    }
  }, []);

  useEffect(() => {
    if (!activeId) {
      setSchema(null);
      setResult(null);
      return;
    }
    void loadSchema(activeId);
    setResult(null);
  }, [activeId, loadSchema]);

  useEffect(() => {
    // Keep the template in sync with the driver, but never overwrite a query
    // the user has started typing.
    if (!active) return;
    setSql((current) => (isDefaultSql(current) ? defaultSqlFor(active.kind) : current));
  }, [active]);

  useEffect(() => {
    if (!draft) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape' && !saving && !testing) setDraft(null);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [draft, saving, testing]);

  const run = useCallback(async () => {
    if (!activeId || !sql.trim()) return;
    const request = ++queryRequestRef.current;
    setRunning(true);
    setError(null);
    try {
      const next = await dbQuery(activeId, sql, 500);
      if (request === queryRequestRef.current) setResult(next);
    } catch (e) {
      if (request === queryRequestRef.current) {
        setError(e instanceof Error ? e.message : String(e));
        setResult(null);
      }
    } finally {
      if (request === queryRequestRef.current) setRunning(false);
    }
  }, [activeId, sql]);
  runRef.current = () => { void run(); };

  const addDatabase = useCallback(async () => {
    try {
      const picked = await open({
        multiple: false,
        title: 'Open SQLite database',
        filters: [{ name: 'SQLite', extensions: ['db', 'sqlite', 'sqlite3', 'db3'] }],
      });
      if (!picked || typeof picked !== 'string') return;
      const name = picked.split(/[\\/]/).pop() ?? 'SQLite database';
      const next = await dbSaveProfile({
        id: '',
        name,
        kind: 'sqlite',
        path: picked,
        readOnly: true,
        host: '',
        port: 5432,
        database: '',
        user: '',
        sslMode: 'prefer',
        sslInsecure: false,
        password: '',
        hasPassword: false,
      });
      setProfiles(next);
      const created = next[next.length - 1];
      if (created) setActiveId(created.id);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, []);

  const openDialog = useCallback((profile?: DatabaseProfile) => {
    setError(null);
    setDraftError(null);
    setTestNote(null);
    setDraft(profile
      ? { ...profile, kind: 'postgres', password: '' }
      : blankPostgresProfile());
  }, []);

  const testDraft = useCallback(async () => {
    if (!draft) return;
    setTesting(true);
    setDraftError(null);
    setTestNote(null);
    try {
      const banner = await dbTestProfile({ ...draft, password: draft.password ?? '' });
      setTestNote(banner);
    } catch (e) {
      setDraftError(e instanceof Error ? e.message : String(e));
    } finally {
      setTesting(false);
    }
  }, [draft]);

  const saveDraft = useCallback(async () => {
    if (!draft) return;
    setSaving(true);
    setDraftError(null);
    try {
      const next = await dbSaveProfile({ ...draft, password: draft.password ?? '' });
      setProfiles(next);
      const saved = draft.id
        ? next.find((p) => p.id === draft.id)
        : next[next.length - 1];
      if (!saved) throw new Error('The connection was saved but could not be reloaded.');
      setDraft(null);
      setActiveId(saved.id);
      // Saving drops the pooled connection in Rust. If this is already the
      // active profile the id-effect will not fire, so reopen explicitly.
      if (saved.id === activeId) await loadSchema(saved.id);
    } catch (e) {
      setDraftError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  }, [draft, activeId, loadSchema]);

  const toggleReadOnly = useCallback(async () => {
    if (!active) return;
    try {
      const next = await dbSaveProfile({ ...active, readOnly: !active.readOnly });
      setProfiles(next);
      await loadSchema(active.id);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, [active, loadSchema]);

  const deleteProfile = useCallback(async (profile: DatabaseProfile) => {
    try {
      const next = await dbDeleteProfile(profile.id);
      setProfiles(next);
      if (activeId === profile.id) setActiveId(next[0]?.id ?? null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, [activeId]);

  const preview = (table: DatabaseTable) => {
    setSql(`SELECT * FROM ${tableReference(table)} LIMIT 200;`);
  };

  // Turn the live schema into a reusable Excalidraw artifact. The document is
  // the artifact source, so the Artifacts workspace lays it out at its own
  // width and the same diagram can be updated later.
  const saveSchemaDiagram = useCallback(async () => {
    if (!schema) return;
    setDiagramSaving(true);
    setDiagramStatus(null);
    try {
      const document = schemaToDiagramDocument(schema);
      const created = await dbSaveSchemaDiagram({
        title: document.title,
        document,
        projectDir,
      });
      setDiagramStatus({
        tone: 'ok',
        text: created ? `Saved “${created.title}” to Artifacts` : 'Saved to Artifacts',
        artifactId: created?.id,
      });
    } catch (e) {
      setDiagramStatus({ tone: 'error', text: e instanceof Error ? e.message : String(e) });
    } finally {
      setDiagramSaving(false);
    }
  }, [schema, projectDir]);

  const onMount: OnMount = (editor, monaco) => {
    editor.addCommand(monaco.KeyMod.CtrlCmd | monaco.KeyCode.Enter, () => runRef.current());
  };

  return (
    <div className="haru-db">
      <header className="haru-db-header">
        <span className="haru-db-title">
          <PhosphorIcon icon={Database02Icon} size={15} strokeWidth={1.6} color="var(--accent)" />
          Database
          <span className="haru-db-muted" style={{ marginLeft: 4, fontWeight: 400 }}>schema browser</span>
        </span>
        <div className="haru-db-views" role="tablist" aria-label="Database views">
          <button type="button" role="tab" aria-selected={view === 'schema'} onClick={() => setView('schema')}>
            Schema
          </button>
          <button type="button" role="tab" aria-selected={view === 'sql'} onClick={() => setView('sql')}>
            SQL
          </button>
        </div>
        {active ? (
          <>
            <span className="haru-db-active-name" title={profileLocation(active)}>{active.name}</span>
            <span className="haru-db-kind">{active.kind === 'postgres' ? 'PG' : 'SQLite'}</span>
            <span className={`haru-db-mode${active.readOnly ? '' : ' write'}`}>
              {active.readOnly ? 'read-only' : 'write enabled'}
            </span>
            <button className="haru-db-text-btn" onClick={() => void toggleReadOnly()} title="Change connection mode">
              {active.readOnly ? 'Enable writes' : 'Make read-only'}
            </button>
          </>
        ) : schema ? (
          <span className="haru-db-muted" title={schema.location}>{schema.location}</span>
        ) : <span className="haru-db-muted">No database open</span>}
        <span className="haru-db-spacer" />
        {schema && (
          <span className="haru-db-count">{schema.tables.length} object{schema.tables.length === 1 ? '' : 's'}</span>
        )}
        <button className="haru-db-icon-btn" onClick={() => activeId && void loadSchema(activeId)} disabled={!activeId || opening} title="Refresh schema">
          {opening ? <Loader variant="dots" size={3} gap={2} /> : <PhosphorIcon icon={RefreshIcon} size={14} strokeWidth={1.6} />}
        </button>
        <button className="haru-db-add haru-db-add-secondary" onClick={() => openDialog()} title="Add a PostgreSQL connection">
          <PhosphorIcon icon={CloudServerIcon} size={13} strokeWidth={1.7} />
          Postgres
        </button>
        <button className="haru-db-add" onClick={() => void addDatabase()} title="Open a SQLite database">
          <PhosphorIcon icon={Add01Icon} size={13} strokeWidth={1.8} />
          Open
        </button>
      </header>

      {error && (
        <div className="haru-db-error" role="alert">
          <PhosphorIcon icon={AlertCircleIcon} size={13} strokeWidth={1.6} />
          {error}
        </div>
      )}

      {view === 'schema' ? (
        schema ? (
          <SchemaDiagram
            schema={schema}
            onSaveDiagram={() => void saveSchemaDiagram()}
            savingDiagram={diagramSaving}
            diagramStatus={diagramStatus}
          />
        ) : (
          <div className="haru-db-schema-empty">
            <PhosphorIcon icon={Database02Icon} size={30} strokeWidth={1.3} color="var(--text-faint)" />
            <strong>Schema viewer</strong>
            <span>Open a SQLite file or add a PostgreSQL connection to explore tables, columns and relationships.</span>
            <div className="haru-db-schema-actions">
              <button className="haru-db-add" onClick={() => void addDatabase()}>Open SQLite</button>
              <button className="haru-db-add haru-db-add-secondary" onClick={() => openDialog()}>PostgreSQL</button>
              {DEV_PREVIEW && (
                <button className="haru-db-text-btn" onClick={() => setSchema(DEMO_SCHEMA)} title="Browser preview only">
                  Preview sample schema
                </button>
              )}
            </div>
          </div>
        )
      ) : (
      <div className="haru-db-body">
        <aside className="haru-db-sidebar">
          <div className="haru-db-section-title">Connections</div>
          {loadingProfiles && profiles.length === 0 && (
            <div className="haru-db-loading"><Loader variant="dots" size={3} gap={2} /> loading</div>
          )}
          {profiles.length === 0 && !loadingProfiles && (
            <div className="haru-db-empty-small">Open a SQLite file or add a PostgreSQL connection to begin.</div>
          )}
          {profiles.map((p) => (
            <div key={p.id} className={`haru-db-profile${p.id === activeId ? ' active' : ''}`}>
              <button className="haru-db-profile-main" onClick={() => setActiveId(p.id)} title={profileLocation(p)}>
                <PhosphorIcon
                  icon={p.kind === 'postgres' ? CloudServerIcon : Database02Icon}
                  size={12}
                  strokeWidth={1.6}
                  color="currentColor"
                />
                <span className="haru-db-profile-name">{p.name}</span>
                {p.kind === 'postgres' && <span className="haru-db-profile-mode pg">PG</span>}
                {p.readOnly && <span className="haru-db-profile-mode">RO</span>}
              </button>
              {p.kind === 'postgres' && (
                <button className="haru-db-profile-edit" onClick={() => openDialog(p)} title="Edit connection">
                  <PhosphorIcon icon={PencilEdit01Icon} size={11} strokeWidth={1.6} />
                </button>
              )}
              <button className="haru-db-profile-delete" onClick={() => void deleteProfile(p)} title="Remove connection">
                <PhosphorIcon icon={Delete02Icon} size={11} strokeWidth={1.6} />
              </button>
            </div>
          ))}

          <div className="haru-db-section-title haru-db-schema-title">
            Schema
            <span title={schema?.location}>
              {schema
                ? schema.kind === 'postgres'
                  ? schema.location
                  : schema.location.split(/[\\/]/).pop()
                : 'not connected'}
            </span>
          </div>
          {schema ? (
            <div className="haru-db-schema">
              {schema.tables.map((t) => (
                <TableNode key={`${t.schema ?? ''}:${t.name}`} table={t} onPreview={() => preview(t)} />
              ))}
            </div>
          ) : (
            <div className="haru-db-empty-small">
              Open a database to browse its tables, columns, indexes and relationships here.
            </div>
          )}
        </aside>

        <div className="haru-db-main">
          <div className="haru-db-editor">
            <Editor
              height="100%"
              language="sql"
              theme={activeHaruThemeName()}
              value={sql}
              onChange={(value) => setSql(value ?? '')}
              onMount={onMount}
              options={{
                minimap: { enabled: false },
                lineNumbers: 'on',
                glyphMargin: false,
                folding: false,
                fontSize: 13,
                fontFamily: 'var(--font-mono)',
                scrollBeyondLastLine: false,
                wordWrap: 'on',
                padding: { top: 10, bottom: 10 },
                renderLineHighlight: 'none',
                overviewRulerBorder: false,
                scrollbar: { verticalScrollbarSize: 8, horizontalScrollbarSize: 8 },
              }}
            />
          </div>
          <div className="haru-db-runbar">
            <button className="haru-db-run" onClick={() => void run()} disabled={!activeId || running || !sql.trim()} title="Run (Ctrl+Enter)">
              {running ? <Loader variant="dots" size={3} gap={2} /> : <PhosphorIcon icon={PlayIcon} size={12} strokeWidth={1.8} />}
              {running ? 'Running' : 'Run'}
            </button>
            <span className="haru-db-hint">Ctrl+Enter</span>
            <span className="haru-db-spacer" />
            {result && (
              <span className="haru-db-result-meta">
                {result.columns.length > 0
                  ? `${result.rows.length} row${result.rows.length === 1 ? '' : 's'}${result.truncated ? ' (truncated)' : ''}`
                  : `${result.rowsAffected} row${result.rowsAffected === 1 ? '' : 's'} affected`}
                {' · '}{result.elapsedMs} ms
              </span>
            )}
          </div>

          <div className="haru-db-results">
            {!result && !running && (
              <div className="haru-db-empty">
                <PhosphorIcon icon={SqlIcon} size={22} strokeWidth={1.3} color="var(--text-dim)" />
                <span>{active ? 'Run a query to see results.' : 'Open a database.'}</span>
              </div>
            )}
            {result && result.columns.length === 0 && (
              <div className="haru-db-status">
                <PhosphorIcon icon={Tick02Icon} size={16} strokeWidth={1.8} color="var(--success)" />
                <span>{result.rowsAffected} row{result.rowsAffected === 1 ? '' : 's'} affected · {result.elapsedMs} ms</span>
              </div>
            )}
            {result && result.columns.length > 0 && (
              <div className="haru-db-grid-wrap">
                <table className="haru-db-grid">
                  <thead>
                    <tr>
                      {result.columns.map((c, ci) => (
                        <th key={`${c.name}:${ci}`} title={c.declType ?? ''}>
                          <span>{c.name}</span>
                          {c.declType && <em>{c.declType}</em>}
                        </th>
                      ))}
                    </tr>
                  </thead>
                  <tbody>
                    {result.rows.map((row, ri) => (
                      <tr key={ri}>
                        {row.map((value, ci) => (
                          <td key={ci}><CellValue value={value} /></td>
                        ))}
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </div>
        </div>
      </div>
      )}

      {draft && (
        <ConnectionDialog
          draft={draft}
          saving={saving}
          testing={testing}
          note={testNote}
          error={draftError}
          onChange={(next) => {
            setDraft(next);
            setDraftError(null);
            setTestNote(null);
          }}
          onTest={() => void testDraft()}
          onSave={() => void saveDraft()}
          onClose={() => setDraft(null)}
        />
      )}
    </div>
  );
}
