import { useCallback, useEffect, useId, useMemo, useRef, useState, type FormEvent } from 'react';
import { createPortal } from 'react-dom';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  ArrowClockwiseIcon as RefreshIcon,
  ArrowUpIcon,
  ArrowsLeftRightIcon,
  CaretRightIcon,
  DownloadSimpleIcon,
  FileIcon,
  FolderIcon,
  FolderPlusIcon,
  HardDrivesIcon,
  MagnifyingGlassIcon,
  UploadSimpleIcon,
  WarningCircleIcon as Alert02Icon,
} from '@phosphor-icons/react';
import { open as openDialog, save as saveDialog } from '@tauri-apps/plugin-dialog';
import { Modal } from '../ui/Modal';
import ProgressDots from '../agentic/ProgressDots';
import {
  remoteServersList,
  remoteSftpDownload,
  remoteSftpList,
  remoteSftpMkdir,
  remoteSftpUpload,
  type RemoteServer,
  type SftpEntry,
} from '../../lib/api/remoteServers';
import {
  formatSftpSize,
  isRemoteRoot,
  isSafeEntryName,
  joinRemotePath,
  normalizeRemotePath,
  parentRemotePath,
  remoteBreadcrumbs,
} from './sftpPath';
import './sftp-browser.css';

type SftpBrowserVariant = 'panel' | 'dock' | 'modal';

export interface SftpBrowserProps {
  /** Preloaded saved servers. Omit to load them from the local profile store. */
  servers?: RemoteServer[];
  /** Preselect a saved server without connecting to it. */
  serverId?: string | null;
  /** Hide the server chooser, e.g. when opened from a server's Settings card. */
  lockServer?: boolean;
  /** Project root used to include project-scoped saved servers. */
  projectDir?: string | null;
  variant?: SftpBrowserVariant;
}

function errorText(cause: unknown): string {
  const text = cause instanceof Error ? cause.message : typeof cause === 'string' ? cause : '';
  return text.trim() || 'The request could not be completed.';
}

function serverAddress(server: RemoteServer): string {
  return `${server.username}@${server.host}${server.port === 22 ? '' : `:${server.port}`}`;
}

/**
 * A real SFTP browser over the saved-server vault.
 *
 * Nothing connects on its own: the component reads the local server list, and
 * an SSH/SFTP session starts only after the person presses "Browse files".
 * Uploads and downloads always go through the OS picker, and no credential is
 * ever rendered. Host-key trust stays in Settings; a failure is shown as an
 * error with a retry, never auto-approved here.
 */
export default function SftpBrowser({
  servers,
  serverId,
  lockServer = false,
  projectDir,
  variant = 'panel',
}: SftpBrowserProps) {
  const baseId = useId();
  const [loadedServers, setLoadedServers] = useState<RemoteServer[]>(servers ?? []);
  const [serversState, setServersState] = useState<'loading' | 'ready' | 'error'>(
    servers ? 'ready' : 'loading',
  );
  const [serversError, setServersError] = useState('');
  const [serversNonce, setServersNonce] = useState(0);

  const [selectedId, setSelectedId] = useState<string | null>(serverId ?? null);
  const [path, setPath] = useState('.');
  const [entries, setEntries] = useState<SftpEntry[]>([]);
  const [browsed, setBrowsed] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [query, setQuery] = useState('');

  const [folderOpen, setFolderOpen] = useState(false);
  const [folderName, setFolderName] = useState('');
  const [folderError, setFolderError] = useState('');
  const [folderBusy, setFolderBusy] = useState(false);
  const folderInputRef = useRef<HTMLInputElement>(null);
  const browseSeq = useRef(0);
  const previousServerId = useRef<string | null>(serverId ?? null);

  // A caller that already owns the list (Settings) passes it in; the dock and
  // the agent window let the component read the vault itself.
  useEffect(() => {
    if (!servers) return;
    setLoadedServers(servers);
    setServersState('ready');
    setServersError('');
  }, [servers]);

  useEffect(() => {
    if (servers) return;
    let cancelled = false;
    setServersState('loading');
    void remoteServersList(projectDir ?? null)
      .then((list) => {
        if (cancelled) return;
        setLoadedServers(list);
        setServersState('ready');
        setServersError('');
      })
      .catch((cause) => {
        if (cancelled) return;
        setServersState('error');
        setServersError(errorText(cause));
      });
    return () => {
      cancelled = true;
    };
  }, [projectDir, servers, serversNonce]);

  useEffect(() => {
    if (serverId === undefined) return;
    setSelectedId(serverId ?? null);
  }, [serverId]);

  // Selecting another host must not carry the previous directory or error over.
  // The first (automatic) selection is already a clean slate, so it must not
  // clear a browse the person started in the same tick the CTA appeared.
  useEffect(() => {
    const previous = previousServerId.current;
    previousServerId.current = selectedId;
    if (previous === selectedId || previous === null) return;
    browseSeq.current += 1;
    setBrowsed(false);
    setBusy(false);
    setEntries([]);
    setPath('.');
    setError(null);
    setNotice(null);
    setQuery('');
  }, [selectedId]);

  useEffect(() => {
    if (serversState !== 'ready') return;
    const stillSaved = selectedId && loadedServers.some((server) => server.id === selectedId);
    if (stillSaved) return;
    setSelectedId(loadedServers[0]?.id ?? null);
  }, [loadedServers, selectedId, serversState]);

  useEffect(() => {
    if (!folderOpen) return;
    const frame = requestAnimationFrame(() => folderInputRef.current?.focus());
    return () => cancelAnimationFrame(frame);
  }, [folderOpen]);

  const selectedServer = useMemo(
    () => loadedServers.find((server) => server.id === selectedId) ?? null,
    [loadedServers, selectedId],
  );

  const visibleEntries = useMemo(() => {
    const needle = query.trim().toLowerCase();
    if (!needle) return entries;
    return entries.filter((entry) => entry.name.toLowerCase().includes(needle));
  }, [entries, query]);

  const canBrowse = Boolean(selectedServer?.has_credential);

  const browse = useCallback(
    async (target: string) => {
      if (!selectedServer) return;
      const next = normalizeRemotePath(target);
      const seq = ++browseSeq.current;
      setBusy(true);
      setError(null);
      setNotice(null);
      try {
        const list = await remoteSftpList(selectedServer.id, next);
        if (seq !== browseSeq.current) return;
        setEntries(list);
        setPath(next);
        setBrowsed(true);
        setQuery('');
      } catch (cause) {
        if (seq !== browseSeq.current) return;
        // Keep the attempted path so the retry button means "try this again".
        setEntries([]);
        setPath(next);
        setBrowsed(true);
        setError(errorText(cause));
      } finally {
        if (seq === browseSeq.current) setBusy(false);
      }
    },
    [selectedServer],
  );

  const goUp = useCallback(() => {
    const parent = parentRemotePath(path);
    if (parent) void browse(parent);
  }, [browse, path]);

  const refresh = useCallback(() => {
    if (browsed) void browse(path);
  }, [browse, browsed, path]);

  const upload = useCallback(async () => {
    if (!selectedServer || !browsed) return;
    let source: string | string[] | null;
    try {
      source = await openDialog({
        multiple: false,
        directory: false,
        title: 'Choose a file to upload',
      });
    } catch (cause) {
      setError(errorText(cause));
      return;
    }
    if (typeof source !== 'string' || !source) return;
    const name = source.split(/[\\/]/).filter(Boolean).pop();
    if (!name) return;

    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      await remoteSftpUpload(selectedServer.id, source, joinRemotePath(path, name));
      const list = await remoteSftpList(selectedServer.id, path);
      setEntries(list);
      setNotice(`Uploaded ${name}.`);
    } catch (cause) {
      setError(errorText(cause));
    } finally {
      setBusy(false);
    }
  }, [browsed, path, selectedServer]);

  const download = useCallback(
    async (entry: SftpEntry) => {
      if (!selectedServer) return;
      let target: string | string[] | null;
      try {
        target = await saveDialog({
          defaultPath: entry.name,
          title: `Save ${entry.name}`,
        });
      } catch (cause) {
        setError(errorText(cause));
        return;
      }
      if (typeof target !== 'string' || !target) return;

      setBusy(true);
      setError(null);
      setNotice(null);
      try {
        const bytes = await remoteSftpDownload(selectedServer.id, entry.path, target);
        setNotice(`Downloaded ${entry.name} (${formatSftpSize(bytes)}).`);
      } catch (cause) {
        setError(errorText(cause));
      } finally {
        setBusy(false);
      }
    },
    [selectedServer],
  );

  const openNewFolder = useCallback(() => {
    setFolderName('');
    setFolderError('');
    setFolderOpen(true);
  }, []);

  const createFolder = useCallback(
    async (event?: FormEvent) => {
      event?.preventDefault();
      if (!selectedServer) return;
      const name = folderName.trim();
      if (!isSafeEntryName(name)) {
        setFolderError('Use one folder name. Slashes and dot-only names are not allowed.');
        return;
      }
      setFolderBusy(true);
      setFolderError('');
      try {
        await remoteSftpMkdir(selectedServer.id, joinRemotePath(path, name));
        setFolderOpen(false);
        setFolderName('');
        setNotice(`Created ${name}.`);
        try {
          const list = await remoteSftpList(selectedServer.id, path);
          setEntries(list);
        } catch (cause) {
          setError(errorText(cause));
        }
      } catch (cause) {
        setFolderError(errorText(cause));
      } finally {
        setFolderBusy(false);
      }
    },
    [folderName, path, selectedServer],
  );

  const crumbs = useMemo(() => remoteBreadcrumbs(path), [path]);
  const atRoot = isRemoteRoot(path);
  const hostLabel = selectedServer ? serverAddress(selectedServer) : '';

  const serverBar = (
    <div className="haru-remote-files-serverbar">
      {lockServer || !selectedServer ? (
        <span className="haru-remote-files-server-lock">
          <PhosphorIcon icon={HardDrivesIcon} size={15} strokeWidth={1.6} color="currentColor" />
          <span>
            <strong>{selectedServer?.name ?? 'Saved server'}</strong>
            {selectedServer && <small>{hostLabel}</small>}
          </span>
        </span>
      ) : (
        <label className="haru-remote-files-server-select" htmlFor={`${baseId}-server`}>
          <span>Server</span>
          <select
            id={`${baseId}-server`}
            aria-label="Server"
            value={selectedId ?? ''}
            disabled={busy || serversState === 'loading'}
            onChange={(event) => setSelectedId(event.target.value || null)}
          >
            {loadedServers.length === 0 && <option value="">No saved servers</option>}
            {loadedServers.map((server) => (
              <option key={server.id} value={server.id}>
                {server.name} — {serverAddress(server)}
                {server.has_credential ? '' : ' (no credential)'}
              </option>
            ))}
          </select>
        </label>
      )}
      {selectedServer && (
        <span
          className="haru-remote-files-vault"
          data-missing={!selectedServer.has_credential || undefined}
          title={
            selectedServer.has_credential
              ? 'The credential is stored in the encrypted vault'
              : 'Add a credential in Settings → Servers before browsing'
          }
        >
          <PhosphorIcon icon={ArrowsLeftRightIcon} size={13} strokeWidth={1.6} color="currentColor" />
          {selectedServer.has_credential ? 'Encrypted vault' : 'Credential needed'}
        </span>
      )}
    </div>
  );

  if (serversState === 'loading') {
    return (
      <section className="haru-remote-files" data-variant={variant} aria-label="Remote files">
        {selectedServer && serverBar}
        <div className="haru-remote-files-state" role="status">
          <span>Reading saved servers…</span>
        </div>
      </section>
    );
  }

  if (serversState === 'error') {
    return (
      <section className="haru-remote-files" data-variant={variant} aria-label="Remote files">
        <div className="haru-remote-files-state" role="alert">
          <PhosphorIcon icon={Alert02Icon} size={18} strokeWidth={1.7} color="currentColor" />
          <span>{serversError}</span>
          <button type="button" onClick={() => setServersNonce((value) => value + 1)}>
            Try again
          </button>
        </div>
      </section>
    );
  }

  if (loadedServers.length === 0) {
    return (
      <section className="haru-remote-files" data-variant={variant} aria-label="Remote files">
        <div className="haru-remote-files-state">
          <PhosphorIcon icon={HardDrivesIcon} size={22} strokeWidth={1.5} color="currentColor" />
          <strong>No saved servers yet</strong>
          <span>Add an SSH server in Settings → Servers, then come back here.</span>
        </div>
      </section>
    );
  }

  if (!selectedServer) {
    return (
      <section className="haru-remote-files" data-variant={variant} aria-label="Remote files">
        <div className="haru-remote-files-state">
          <PhosphorIcon icon={HardDrivesIcon} size={22} strokeWidth={1.5} color="currentColor" />
          <strong>That server is no longer saved</strong>
          <span>Pick another saved server, or add it again in Settings → Servers.</span>
        </div>
      </section>
    );
  }

  if (!browsed) {
    return (
      <section className="haru-remote-files" data-variant={variant} aria-label="Remote files">
        {serverBar}
        <div className="haru-remote-files-start">
          <span className="haru-remote-files-start-icon" aria-hidden="true">
            <PhosphorIcon icon={FolderIcon} size={24} strokeWidth={1.45} color="currentColor" />
          </span>
          <strong>Browse files on {selectedServer.name}</strong>
          <p>
            SFTP opens only when you choose. Nothing connects on its own, and the credential stays
            in the encrypted vault.
          </p>
          <button
            type="button"
            className="haru-remote-files-primary"
            disabled={!canBrowse || busy}
            onClick={() => void browse('.')}
          >
            {busy ? 'Opening…' : 'Browse files'}
          </button>
          {!canBrowse && (
            <small className="haru-remote-files-hint">
              Add a credential for this server in Settings → Servers first.
            </small>
          )}
        </div>
      </section>
    );
  }

  return (
    <section className="haru-remote-files" data-variant={variant} aria-label="Remote files">
      {serverBar}

      <div className="haru-remote-files-toolbar">
        <button
          type="button"
          className="haru-remote-files-tool"
          onClick={goUp}
          disabled={atRoot || busy}
          aria-label="Go up one folder"
          title="Go up one folder"
        >
          <PhosphorIcon icon={ArrowUpIcon} size={14} strokeWidth={1.8} color="currentColor" />
        </button>

        <nav className="haru-remote-files-crumbs" aria-label="Remote path">
          <ol>
            {crumbs.map((crumb, index) => {
              const current = index === crumbs.length - 1;
              return (
                <li key={crumb.path}>
                  {index > 0 && (
                    <PhosphorIcon
                      icon={CaretRightIcon}
                      size={10}
                      strokeWidth={1.8}
                      color="currentColor"
                      className="haru-remote-files-crumb-sep"
                    />
                  )}
                  {current ? (
                    <span aria-current="page">{crumb.label}</span>
                  ) : (
                    <button type="button" onClick={() => void browse(crumb.path)} disabled={busy}>
                      {crumb.label}
                    </button>
                  )}
                </li>
              );
            })}
          </ol>
        </nav>

        <button
          type="button"
          className="haru-remote-files-tool"
          onClick={refresh}
          disabled={busy}
          aria-label="Refresh this folder"
          title="Refresh this folder"
        >
          <PhosphorIcon icon={RefreshIcon} size={14} strokeWidth={1.8} color="currentColor" />
        </button>
        <button
          type="button"
          className="haru-remote-files-tool haru-remote-files-tool--labeled"
          onClick={openNewFolder}
          disabled={busy}
          title="New folder"
        >
          <PhosphorIcon icon={FolderPlusIcon} size={14} strokeWidth={1.7} color="currentColor" />
          <span>New folder</span>
        </button>
        <button
          type="button"
          className="haru-remote-files-tool haru-remote-files-tool--labeled"
          onClick={() => void upload()}
          disabled={busy}
          title="Upload a file"
        >
          <PhosphorIcon icon={UploadSimpleIcon} size={14} strokeWidth={1.7} color="currentColor" />
          <span>Upload</span>
        </button>
      </div>

      <div className="haru-remote-files-subbar">
        <label className="haru-remote-files-filter">
          <PhosphorIcon icon={MagnifyingGlassIcon} size={13} strokeWidth={1.7} color="currentColor" />
          <span className="haru-remote-files-sr-only">Filter files</span>
          <input
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder="Filter this folder"
            spellCheck={false}
          />
        </label>
        <span className="haru-remote-files-count">
          {visibleEntries.length} of {entries.length}
        </span>
        {busy && (
          <span className="haru-remote-files-working" role="status">
            <ProgressDots size={3} gap={2} style={{ color: 'var(--accent)' }} />
            Working
          </span>
        )}
      </div>

      {notice && (
        <div className="haru-remote-files-notice" role="status">
          {notice}
        </div>
      )}

      <div className="haru-remote-files-scroll" aria-busy={busy || undefined}>
        {error ? (
          <div className="haru-remote-files-state" role="alert">
            <PhosphorIcon icon={Alert02Icon} size={18} strokeWidth={1.7} color="currentColor" />
            <span>{error}</span>
            {/trust the host key/i.test(error) && (
              <small className="haru-remote-files-hint">
                Verify the fingerprint in Settings → Servers, then try again.
              </small>
            )}
            <button
              type="button"
              onClick={() => {
                // Trust is deliberately not offered here: the fingerprint must
                // be reviewed in Settings → Servers before the key is pinned.
                void browse(path);
              }}
              disabled={busy}
            >
              Try again
            </button>
          </div>
        ) : entries.length === 0 ? (
          <div className="haru-remote-files-state" role="status">
            <PhosphorIcon icon={FolderIcon} size={22} strokeWidth={1.45} color="currentColor" />
            <strong>This folder is empty</strong>
            <span>Upload a file or create a folder to get started.</span>
          </div>
        ) : visibleEntries.length === 0 ? (
          <div className="haru-remote-files-state" role="status">
            <PhosphorIcon icon={MagnifyingGlassIcon} size={20} strokeWidth={1.5} color="currentColor" />
            <strong>No files match</strong>
            <span>Clear the filter to see this folder again.</span>
          </div>
        ) : (
          <ul className="haru-remote-files-list">
            {visibleEntries.map((entry) => (
              <li key={entry.path} className="haru-remote-files-row" data-dir={entry.is_dir || undefined}>
                {entry.is_dir ? (
                  <button
                    type="button"
                    className="haru-remote-files-entry"
                    onClick={() => void browse(entry.path)}
                    disabled={busy}
                    aria-label={`Open folder ${entry.name}`}
                  >
                    <PhosphorIcon icon={FolderIcon} size={15} strokeWidth={1.55} color="currentColor" />
                    <span className="haru-remote-files-name">{entry.name}</span>
                    <span className="haru-remote-files-meta">Folder</span>
                    <PhosphorIcon
                      icon={CaretRightIcon}
                      size={11}
                      strokeWidth={1.8}
                      color="currentColor"
                      className="haru-remote-files-chevron"
                    />
                  </button>
                ) : (
                  <>
                    <span className="haru-remote-files-entry haru-remote-files-entry--file">
                      <PhosphorIcon icon={FileIcon} size={15} strokeWidth={1.55} color="currentColor" />
                      <span className="haru-remote-files-name">{entry.name}</span>
                      <span className="haru-remote-files-meta">{formatSftpSize(entry.size)}</span>
                    </span>
                    <button
                      type="button"
                      className="haru-remote-files-download"
                      onClick={() => void download(entry)}
                      disabled={busy}
                      aria-label={`Download ${entry.name}`}
                      title={`Download ${entry.name}`}
                    >
                      <PhosphorIcon icon={DownloadSimpleIcon} size={14} strokeWidth={1.8} color="currentColor" />
                    </button>
                  </>
                )}
              </li>
            ))}
          </ul>
        )}
      </div>

      {createPortal(
        <Modal
          open={folderOpen}
          onClose={() => {
            if (folderBusy) return;
            setFolderOpen(false);
          }}
          title="New folder"
          size="sm"
        >
          <form className="haru-remote-files-folder-form" onSubmit={(event) => void createFolder(event)}>
            <label>
              <span>Folder name</span>
              <input
                ref={folderInputRef}
                value={folderName}
                onChange={(event) => setFolderName(event.target.value)}
                placeholder="releases, assets, logs…"
                spellCheck={false}
                autoComplete="off"
              />
            </label>
            <p>{path === '.' ? 'Creates a new folder in Home.' : `Creates a new folder in ${path}.`}</p>
            {folderError && (
              <div className="haru-remote-files-folder-error" role="alert">
                {folderError}
              </div>
            )}
            <div className="haru-remote-files-folder-actions">
              <button
                type="button"
                className="haru-remote-files-secondary"
                onClick={() => setFolderOpen(false)}
                disabled={folderBusy}
              >
                Cancel
              </button>
              <button type="submit" className="haru-remote-files-primary" disabled={folderBusy || !folderName.trim()}>
                {folderBusy ? 'Creating…' : 'Create folder'}
              </button>
            </div>
          </form>
        </Modal>,
        document.body,
      )}
    </section>
  );
}
