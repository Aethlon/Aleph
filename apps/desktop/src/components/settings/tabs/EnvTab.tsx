import { useCallback, useEffect, useRef, useState } from 'react';
import { PhosphorIcon } from '../../PhosphorIcon';
import {
  ArrowClockwiseIcon as RefreshIcon,
  CheckCircleIcon as CheckCircle01Icon,
  EyeIcon as ViewIcon,
  EyeSlashIcon as ViewOffIcon,
  FileCodeIcon as FileCode01Icon,
  FolderIcon,
  PlusIcon,
  TrashIcon as Delete02Icon,
  WarningCircleIcon as Alert02Icon,
  LockKeyIcon,
} from '@phosphor-icons/react';
import { useHaruStore } from '../../../store/haruStore';
import { getTransport } from '../../../lib/transport/selection';
import { Select } from '../../ui/Select';
import {
  secretsEnvFileRead,
  secretsEnvFileWrite,
  secretsEnvFiles,
  secretsImportEnv,
  type EnvFileEntry,
  type EnvFileStatus,
} from '../../../lib/api/secrets';
import { errorText } from '../../../packages/settings/shared';
import './env-tab.css';

interface EditableEntry extends EnvFileEntry {
  id: string;
}

function baseName(path: string): string {
  return path.replace(/[\\/]+$/, '').split(/[\\/]/).pop() || path;
}

function nextId(): string {
  return `env-${Date.now()}-${Math.random().toString(16).slice(2)}`;
}

export default function EnvTab() {
  const projects = useHaruStore((state) => state.projects);
  const loadProjects = useHaruStore((state) => state.loadProjects);
  const currentProject = useHaruStore((state) => state.currentProject);

  const [project, setProject] = useState<{ id: string; name: string; path: string } | null>(null);
  const [files, setFiles] = useState<EnvFileStatus[]>([]);
  const [file, setFile] = useState<EnvFileStatus | null>(null);
  const [entries, setEntries] = useState<EditableEntry[]>([]);
  const [savedEntries, setSavedEntries] = useState<EditableEntry[]>(entries);
  const dirty = entries !== savedEntries;
  const [showValues, setShowValues] = useState(false);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const autoSelected = useRef(false);
  const chooseProjectRef = useRef<(next: { id: string; name: string; path: string }) => Promise<void>>(
    async () => {},
  );

  const canLeaveEditor = useCallback(() => {
    if (!dirty) return true;
    return window.confirm('Discard unsaved changes in this env file?');
  }, [dirty]);

  useEffect(() => {
    // A plain browser bundle has no project command surface; asking anyway
    // only logs a transport failure. The empty state below is the honest
    // answer, and the desktop/daemon transports still load normally.
    if (projects.length === 0 && getTransport().isAvailable()) void loadProjects();
  }, [projects.length, loadProjects]);

  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), 4500);
    return () => window.clearTimeout(timer);
  }, [notice]);

  const refreshFiles = useCallback(async (target: { path: string }): Promise<EnvFileStatus[]> => {
    setBusy('files');
    setError(null);
    try {
      const next = await secretsEnvFiles(target.path);
      setFiles(next);
      setFile((current) => {
        if (!current) return null;
        return next.find((entry) => entry.path === current.path) ?? null;
      });
      return next;
    } catch (cause) {
      setError(errorText(cause));
      return [];
    } finally {
      setBusy(null);
    }
  }, []);

  const chooseFile = async (next: EnvFileStatus, force = false) => {
    if (!force && (busy || file?.path === next.path || !canLeaveEditor())) return;
    setFile(null);
    setShowValues(false);
    setNotice(null);
    const empty: EditableEntry[] = [];
    setEntries(empty);
    setSavedEntries(empty);
    setBusy('read');
    setError(null);
    try {
      const rows = await secretsEnvFileRead(next.path);
      const draft = rows.map((row) => ({ ...row, id: nextId() }));
      setEntries(draft);
      setSavedEntries(draft);
      setFile(next);
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(null);
    }
  };

  const chooseProject = async (next: { id: string; name: string; path: string }) => {
    if (busy || project?.id === next.id || !canLeaveEditor()) return;
    setProject(next);
    setFile(null);
    const empty: EditableEntry[] = [];
    setEntries(empty);
    setSavedEntries(empty);
    setFiles([]);
    setNotice(null);
    setShowValues(false);
    const scanned = await refreshFiles(next);
    const defaultFile = scanned.find((item) => item.name === '.env') ?? scanned[0];
    if (defaultFile) await chooseFile(defaultFile, true);
  };
  chooseProjectRef.current = chooseProject;

  // Open the current project's env file on arrival. The page is a project
  // tool, so asking for the same click twice (pick project, pick file) was the
  // most common way to land on an empty screen.
  useEffect(() => {
    if (autoSelected.current || project || projects.length === 0) return;
    const preferred = currentProject
      ? projects.find((item) => item.id === currentProject.id) ?? projects[0]
      : projects[0];
    if (!preferred) return;
    autoSelected.current = true;
    void chooseProjectRef.current(preferred);
  }, [currentProject, project, projects]);

  const updateEntry = (id: string, patch: Partial<EditableEntry>) => {
    setEntries((current) =>
      current.map((entry) => (entry.id === id ? { ...entry, ...patch } : entry)),
    );
  };

  const addEntry = () => {
    setEntries((current) => [...current, { id: nextId(), key: 'NEW_KEY', value: '' }]);
  };

  const removeEntry = (id: string) => {
    setEntries((current) => current.filter((entry) => entry.id !== id));
  };

  const saveFile = async () => {
    if (!project || !file || busy || !dirty) return;
    setBusy('save');
    setError(null);
    try {
      await secretsEnvFileWrite(
        file.path,
        entries.map(({ key, value }) => ({ key, value })),
      );
      setSavedEntries(entries);
      setNotice(`Saved ${file.name}.`);
      await refreshFiles(project);
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(null);
    }
  };

  const importToVault = async () => {
    if (!project || !file || busy || dirty) return;
    setBusy('import');
    setError(null);
    try {
      const result = await secretsImportEnv({
        dir: file.path,
        scope: 'project',
        projectDir: project.path,
      });
      setNotice(
        `Imported ${result.imported} key(s) into the agent vault${result.skipped ? `, skipped ${result.skipped}` : ''}.`,
      );
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(null);
    }
  };

  const reloadProjects = async () => {
    setBusy('projects');
    setError(null);
    try {
      await loadProjects();
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(null);
    }
  };

  const rescan = async () => {
    if (!project || busy || dirty) return;
    const scanned = await refreshFiles(project);
    const next = scanned.find((item) => item.path === file?.path)
      ?? scanned.find((item) => item.name === '.env')
      ?? scanned[0];
    if (next) await chooseFile(next, true);
  };

  const filledCount = entries.filter(({ value }) => value.trim()).length;
  const projectName = project ? project.name || baseName(project.path) : '';

  return (
    <div className="haru-env-page">
      <header className="haru-env-intro">
        <div>
          <h2>Project secrets</h2>
          <p>
            Edit a project&apos;s env file, or copy it into the encrypted agent vault. Values stay
            masked until you reveal them.
          </p>
        </div>
        <button
          type="button"
          className="haru-env-icon-btn"
          disabled={busy !== null}
          onClick={() => void reloadProjects()}
          title="Reload projects"
          aria-label="Reload projects"
        >
          <PhosphorIcon icon={RefreshIcon} size={14} strokeWidth={1.8} color="currentColor" />
        </button>
      </header>

      {notice && (
        <div className="haru-env-notice" data-tone="ok" role="status">
          <PhosphorIcon icon={CheckCircle01Icon} size={14} strokeWidth={1.8} color="currentColor" />
          {notice}
        </div>
      )}
      {error && (
        <div className="haru-env-notice" data-tone="error" role="alert">
          <PhosphorIcon icon={Alert02Icon} size={14} strokeWidth={1.8} color="currentColor" />
          {error}
        </div>
      )}

      <div className="haru-env-scope">
        <div className="haru-env-scope__field">
          <span>Project</span>
          <Select
            ariaLabel="Project"
            value={project?.id ?? ''}
            disabled={busy !== null || projects.length === 0}
            placeholder="Choose a project…"
            onChange={(id) => {
              const next = projects.find((item) => item.id === id);
              if (next) void chooseProject(next);
            }}
            options={projects.map((item) => ({
              value: item.id,
              label: `${item.name || baseName(item.path)}${currentProject?.id === item.id ? ' (current)' : ''}`,
            }))}
          />
        </div>
        <span className="haru-env-scope__path" title={project?.path || undefined}>
          {project ? project.path : projects.length === 0 ? 'No projects registered yet.' : 'No project selected.'}
        </span>
      </div>

      {!project ? (
        <div className="haru-env-empty">
          <PhosphorIcon icon={FolderIcon} size={26} strokeWidth={1.3} color="currentColor" />
          <strong>{projects.length === 0 ? 'No projects yet' : 'Choose a project'}</strong>
          <span>
            {projects.length === 0
              ? 'Add a project to Aleph, then reload this list.'
              : 'Its .env and .env.* files appear here.'}
          </span>
          {projects.length === 0 && (
            <button type="button" className="haru-env-btn" disabled={busy !== null} onClick={() => void reloadProjects()}>
              Reload projects
            </button>
          )}
        </div>
      ) : (
        <div className="haru-env-workbench">
          <div className="haru-env-filebar">
            <div className="haru-env-filebar__chips" role="group" aria-label={`Env files in ${projectName}`}>
              {files.map((item) => (
                <button
                  key={item.path}
                  type="button"
                  className="haru-env-file-chip"
                  data-selected={file?.path === item.path || undefined}
                  aria-pressed={file?.path === item.path}
                  disabled={busy !== null}
                  onClick={() => void chooseFile(item)}
                  title={item.path}
                >
                  <PhosphorIcon icon={FileCode01Icon} size={14} strokeWidth={1.7} color="currentColor" />
                  <span className="haru-env-file-chip__name">{item.name}</span>
                  <span className="haru-env-file-chip__count">
                    {item.keys.length} key{item.keys.length === 1 ? '' : 's'}
                  </span>
                </button>
              ))}
              {busy === 'files' && <span className="haru-env-filebar__hint">Scanning…</span>}
              {busy !== 'files' && files.length === 0 && (
                <span className="haru-env-filebar__hint">No .env files found.</span>
              )}
            </div>
            <button
              type="button"
              className="haru-env-btn"
              onClick={() => void rescan()}
              disabled={busy !== null || dirty}
              title={dirty ? 'Save or discard changes before rescanning' : 'Look for .env files again'}
            >
              <PhosphorIcon icon={RefreshIcon} size={14} strokeWidth={1.8} color="currentColor" />
              Rescan
            </button>
          </div>

          {file ? (
            <section className="haru-env-editor" aria-label={`${file.name} keys`}>
              <div className="haru-env-editor-head">
                <div className="haru-env-editor-title">
                  <strong>{file.name}</strong>
                  <span>
                    {entries.length} key{entries.length === 1 ? '' : 's'} · {filledCount} set
                  </span>
                </div>
                <div className="haru-env-editor-actions">
                  {showValues && <span className="haru-env-visible">Values visible</span>}
                  <button
                    type="button"
                    className="haru-env-btn"
                    aria-pressed={showValues}
                    onClick={() => setShowValues((show) => !show)}
                  >
                    <PhosphorIcon
                      icon={showValues ? ViewOffIcon : ViewIcon}
                      size={14}
                      strokeWidth={1.7}
                      color="currentColor"
                    />
                    {showValues ? 'Hide values' : 'Reveal values'}
                  </button>
                </div>
              </div>

              <div className="haru-env-table" role="table" aria-label={`${file.name} keys`}>
                <div className="haru-env-table-head" role="row">
                  <span role="columnheader">Key</span>
                  <span role="columnheader">Value</span>
                  <span role="columnheader">State</span>
                  <span role="columnheader" aria-label="Actions" />
                </div>
                {entries.map((entry) => (
                  <div className="haru-env-table-row" role="row" key={entry.id}>
                    <div role="cell">
                      <input
                        value={entry.key}
                        disabled={busy !== null}
                        onChange={(event) => updateEntry(entry.id, { key: event.target.value })}
                        spellCheck={false}
                        aria-label="Environment key"
                      />
                    </div>
                    <div role="cell">
                      <input
                        type={showValues ? 'text' : 'password'}
                        value={entry.value}
                        disabled={busy !== null}
                        onChange={(event) => updateEntry(entry.id, { value: event.target.value })}
                        spellCheck={false}
                        autoComplete="new-password"
                        aria-label={`Value for ${entry.key || 'key'}`}
                      />
                    </div>
                    <span
                      role="cell"
                      className="haru-env-state"
                      data-filled={Boolean(entry.value.trim()) || undefined}
                    >
                      {entry.value.trim() ? 'Set' : 'Empty'}
                    </span>
                    <div role="cell" className="haru-env-row-action">
                      <button
                        type="button"
                        className="haru-env-row-delete"
                        disabled={busy !== null}
                        onClick={() => removeEntry(entry.id)}
                        title="Remove key"
                        aria-label={`Remove ${entry.key || 'key'}`}
                      >
                        <PhosphorIcon icon={Delete02Icon} size={14} strokeWidth={1.7} color="currentColor" />
                      </button>
                    </div>
                  </div>
                ))}
                {entries.length === 0 && (
                  <div className="haru-env-table-empty" role="row">
                    No keys in this file yet.
                  </div>
                )}
              </div>

              <div className="haru-env-editor-foot">
                <button type="button" className="haru-env-btn" disabled={busy !== null} onClick={addEntry}>
                  <PhosphorIcon icon={PlusIcon} size={14} strokeWidth={1.9} color="currentColor" />
                  Add key
                </button>
                <div className="haru-env-editor-save">
                  {dirty && <span className="haru-env-dirty" role="status">Unsaved changes</span>}
                  {dirty && (
                    <button
                      type="button"
                      className="haru-env-btn"
                      disabled={busy !== null}
                      onClick={() => {
                        setEntries(savedEntries);
                        setShowValues(false);
                        setError(null);
                      }}
                    >
                      Discard
                    </button>
                  )}
                  <button
                    type="button"
                    className="haru-env-btn haru-env-btn--primary"
                    disabled={!dirty || busy !== null}
                    onClick={() => void saveFile()}
                  >
                    {busy === 'save' ? 'Saving…' : 'Save changes'}
                  </button>
                </div>
              </div>

              <div className="haru-env-vault">
                <PhosphorIcon icon={LockKeyIcon} size={18} strokeWidth={1.6} color="currentColor" aria-hidden="true" />
                <div>
                  <strong>Encrypted agent vault</strong>
                  <p>
                    {dirty
                      ? 'Save the file before importing it.'
                      : 'Copy this file into the project vault. The agent sees key names and whether they are set; values stay encrypted.'}
                  </p>
                </div>
                <button
                  type="button"
                  className="haru-env-btn"
                  disabled={busy !== null || dirty || !entries.length}
                  onClick={() => void importToVault()}
                >
                  {busy === 'import' ? 'Importing…' : 'Import to vault'}
                </button>
              </div>
            </section>
          ) : (
            <div className="haru-env-empty haru-env-empty--small">
              <PhosphorIcon icon={FileCode01Icon} size={24} strokeWidth={1.3} color="currentColor" />
              <strong>
                {busy === 'read'
                  ? 'Opening file…'
                  : busy === 'files'
                    ? 'Looking for files…'
                    : files.length
                      ? 'Choose an environment file'
                      : 'No environment files found'}
              </strong>
              {busy === null && (
                <span>
                  {files.length
                    ? 'Select a file above to open its keys.'
                    : 'Add a .env file to the project root, then rescan.'}
                </span>
              )}
              {busy === null && files.length === 0 && (
                <button type="button" className="haru-env-btn" onClick={() => void rescan()} disabled={dirty}>
                  Rescan files
                </button>
              )}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
