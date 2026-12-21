import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../../PhosphorIcon';
import {
  ArrowClockwiseIcon as RefreshIcon,
  ArrowRightIcon as ArrowRight01Icon,
  CheckCircleIcon as CheckCircle01Icon,
  CubeIcon,
  FolderIcon,
  GlobeIcon as Globe02Icon,
  KeyIcon as Key01Icon,
  ListBulletsIcon,
  LockKeyIcon as LockPasswordIcon,
  MagnifyingGlassIcon as SearchIcon,
  PencilSimpleIcon as Edit02Icon,
  PlusIcon,
  ShieldCheckIcon as ShieldCheck01Icon,
  TerminalWindowIcon,
  TrashIcon as Delete02Icon,
  TreeStructureIcon,
  WarningCircleIcon as Alert02Icon,
  XIcon,
} from '@phosphor-icons/react';
import { useHaruStore } from '../../../store/haruStore';
import { useAgentPrefs } from '../../../agent-window/prefs';
import { easeSnappy, errorText, useDialogFocus } from '../../../packages/settings/shared';
import {
  remoteForwardList,
  remoteForwardStart,
  remoteForwardStop,
  remoteServerClearCredential,
  remoteServerDelete,
  remoteServerSave,
  remoteServerStoreCredential,
  remoteServerTest,
  remoteServerTrust,
  remoteServersList,
  remoteSshConfigDiscover,
  remoteSshConfigImport,
  type RemoteAuthKind,
  type RemoteForward,
  type RemoteServer,
  type RemoteTestResult,
  type SshConfigDiscovery,
  type SshConfigHost,
} from '../../../lib/api/remoteServers';
import { Modal } from '../../ui/Modal';
import SftpBrowser from '../../sftp/SftpBrowser';
import ServerCanvas from './ServerCanvas';
import './servers-tab.css';

const DEFAULT_SSH_PORT = 22;

interface SshConfigState {
  title: string;
  detail?: string;
  retry: boolean;
}

interface ServerDraft {
  id?: string;
  name: string;
  host: string;
  port: string;
  username: string;
  authKind: RemoteAuthKind;
  projectScoped: boolean;
  viaServerId: string;
  tags: string;
  credential: string;
  passphrase: string;
  certificate: string;
}

const EMPTY_DRAFT: ServerDraft = {
  name: '',
  host: '',
  port: String(DEFAULT_SSH_PORT),
  username: '',
  authKind: 'key',
  projectScoped: false,
  viaServerId: '',
  tags: '',
  credential: '',
  passphrase: '',
  certificate: '',
};

function relTime(ms: number | null | undefined): string {
  if (!ms) return 'never';
  const delta = Math.max(0, Date.now() - ms);
  if (delta < 60_000) return 'just now';
  if (delta < 3_600_000) return `${Math.floor(delta / 60_000)}m ago`;
  if (delta < 86_400_000) return `${Math.floor(delta / 3_600_000)}h ago`;
  return new Date(ms).toLocaleDateString();
}

function statusLabel(status: RemoteServer['status']): string {
  switch (status) {
    case 'online': return 'Online';
    case 'connecting': return 'Connecting';
    case 'error': return 'Error';
    case 'needs_credential': return 'Needs credential';
    case 'host_key_unverified': return 'Verify host';
    default: return 'Not tested';
  }
}

function statusTone(status: RemoteServer['status']): string {
  if (status === 'online') return 'online';
  if (status === 'error') return 'error';
  if (status === 'needs_credential' || status === 'host_key_unverified') return 'warn';
  return 'idle';
}

function serverAddress(server: RemoteServer): string {
  return `${server.username}@${server.host}${server.port === 22 ? '' : `:${server.port}`}`;
}

function draftFrom(server: RemoteServer): ServerDraft {
  return {
    id: server.id,
    name: server.name,
    host: server.host,
    port: String(server.port),
    username: server.username,
    authKind: server.auth_kind,
    projectScoped: Boolean(server.project_dir),
    viaServerId: server.via_server_id ?? '',
    tags: server.tags.join(', '),
    credential: '',
    passphrase: '',
    certificate: '',
  };
}

function parseSshTarget(raw: string): { host: string; username?: string; port?: string } {
  let value = raw.trim();
  if (!value) return { host: '' };
  if (/^ssh\s+/i.test(value)) value = value.replace(/^ssh\s+/i, '');
  let port: string | undefined;
  const portMatch = value.match(/(?:^|\s)-p\s*(\d{1,5})(?:\s|$)/);
  if (portMatch) {
    port = portMatch[1];
    value = value.replace(portMatch[0], ' ').trim();
  }
  value = value.split(/\s+/)[0] || '';
  let username: string | undefined;
  const at = value.lastIndexOf('@');
  if (at > 0) {
    username = value.slice(0, at);
    value = value.slice(at + 1);
  }
  if (!port) {
    const colon = value.lastIndexOf(':');
    if (colon > 0 && /^\d{1,5}$/.test(value.slice(colon + 1))) {
      port = value.slice(colon + 1);
      value = value.slice(0, colon);
    }
  }
  return { host: value, username, port };
}

function machineLabel(draft: ServerDraft): string {
  const host = draft.host.trim() || 'host';
  const user = draft.username.trim() || 'user';
  const port = draft.port.trim() || '22';
  return port === '22' ? `${user}@${host}` : `${user}@${host}:${port}`;
}

export default function ServersTab() {
  const currentProject = useHaruStore((state) => state.currentProject);
  const agentProjectPath = useAgentPrefs((state) => state.lastProjectPath);
  const projectDir = agentProjectPath || currentProject?.path || '';
  const hasProject = projectDir.length > 0;

  const [servers, setServers] = useState<RemoteServer[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [notice, setNotice] = useState<{ tone: 'ok' | 'error'; text: string } | null>(null);
  const [serverQuery, setServerQuery] = useState('');
  const [viewMode, setViewMode] = useState<'list' | 'canvas'>('list');

  const [discovery, setDiscovery] = useState<SshConfigDiscovery | null>(null);
  const [discoveryState, setDiscoveryState] = useState<'idle' | 'loading' | 'ready' | 'error'>('idle');
  const [discoveryError, setDiscoveryError] = useState<string | null>(null);
  const [importingAlias, setImportingAlias] = useState<string | null>(null);

  const [editor, setEditor] = useState<ServerDraft | null>(null);
  const [editorStep, setEditorStep] = useState(0);
  const editorRef = useRef<HTMLDivElement | null>(null);
  const closeEditor = useCallback(() => setEditor(null), []);
  useDialogFocus(editorRef, closeEditor, Boolean(editor));
  const [editorError, setEditorError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [credentialOpen, setCredentialOpen] = useState(false);
  const [credentialValue, setCredentialValue] = useState('');
  const [credentialPassphrase, setCredentialPassphrase] = useState('');
  const [credentialCertificate, setCredentialCertificate] = useState('');
  const [credentialError, setCredentialError] = useState<string | null>(null);
  const [credentialBusy, setCredentialBusy] = useState(false);

  const [testing, setTesting] = useState(false);
  const [testResult, setTestResult] = useState<RemoteTestResult | null>(null);

  const [sftpOpen, setSftpOpen] = useState(false);

  const [forwards, setForwards] = useState<RemoteForward[]>([]);
  const [forwardBind, setForwardBind] = useState('0');
  const [forwardHost, setForwardHost] = useState('127.0.0.1');
  const [forwardPort, setForwardPort] = useState('80');
  const [forwardBusy, setForwardBusy] = useState<string | null>(null);

  const [remoteBusy, setRemoteBusy] = useState<string | null>(null);

  const baseId = useId();

  const selected = useMemo(
    () => servers.find((server) => server.id === selectedId) ?? null,
    [servers, selectedId],
  );

  const filteredServers = useMemo(() => {
    const query = serverQuery.trim().toLowerCase();
    if (!query) return servers;
    return servers.filter((server) =>
      `${server.name} ${server.host} ${server.username}`.toLowerCase().includes(query),
    );
  }, [servers, serverQuery]);

  const onlineCount = servers.filter((server) => server.status === 'online').length;
  const projectServers = filteredServers.filter((server) => Boolean(server.project_dir));
  const globalServers = filteredServers.filter((server) => !server.project_dir);

  const isDiscoveredSaved = useCallback(
    (host: SshConfigHost) =>
      host.already_saved ||
      servers.some(
        (server) =>
          server.host.toLowerCase() === host.host_name.toLowerCase() &&
          server.port === host.port &&
          server.username === host.username,
      ),
    [servers],
  );

  const unsavedDiscoveredCount = useMemo(() => {
    if (!discovery) return 0;
    return discovery.hosts.filter((host) => !isDiscoveredSaved(host)).length;
  }, [discovery, isDiscoveredSaved]);

  const discoveredHosts = useMemo(() => {
    if (!discovery) return [];
    const query = serverQuery.trim().toLowerCase();
    return discovery.hosts.filter((host) => {
      if (isDiscoveredSaved(host)) return false;
      if (!query) return true;
      return `${host.alias} ${host.host_name} ${host.username}`.toLowerCase().includes(query);
    });
  }, [discovery, isDiscoveredSaved, serverQuery]);

  const sshConfigState = useMemo<SshConfigState | null>(() => {
    if (discoveryState === 'idle' || discoveryState === 'loading') {
      return { title: 'Checking ~/.ssh/config...', retry: false };
    }
    if (discoveryState === 'error') {
      return {
        title: 'Could not read ~/.ssh/config.',
        detail: discoveryError ?? undefined,
        retry: true,
      };
    }
    if (discovery?.primary_error) {
      return { title: discovery.primary_error, retry: true };
    }
    if (!discovery?.ssh_dir_present) {
      return { title: 'No ~/.ssh folder was found on this computer.', retry: false };
    }
    if (!discovery.config_path) {
      return { title: 'No ~/.ssh/config file was found.', retry: false };
    }
    if (discovery.hosts.length === 0) {
      return {
        title: 'No literal Host aliases were found in ~/.ssh/config.',
        detail:
          discovery.skipped_patterns > 0
            ? 'Wildcard Host patterns are skipped; only named aliases are shown.'
            : undefined,
        retry: false,
      };
    }
    if (unsavedDiscoveredCount === 0) {
      return { title: 'All SSH config aliases are already saved.', retry: false };
    }
    if (discoveredHosts.length === 0) {
      return { title: 'No SSH config host matches that search.', retry: false };
    }
    return null;
  }, [
    discovery,
    discoveryError,
    discoveryState,
    discoveredHosts.length,
    unsavedDiscoveredCount,
  ]);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      const next = await remoteServersList(projectDir || null);
      setServers(next);
      setLoadError(null);
      setSelectedId((current) =>
        current && next.some((server) => server.id === current) ? current : null,
      );
    } catch (cause) {
      setLoadError(errorText(cause));
    } finally {
      setLoading(false);
    }
  }, [projectDir]);

  const refreshDiscovery = useCallback(async () => {
    setDiscoveryState('loading');
    try {
      const next = await remoteSshConfigDiscover(projectDir || null);
      setDiscovery(next);
      setDiscoveryError(null);
      setDiscoveryState('ready');
    } catch (cause) {
      setDiscovery(null);
      setDiscoveryError(errorText(cause));
      setDiscoveryState('error');
    }
  }, [projectDir]);

  const refreshForwards = useCallback(async () => {
    try {
      setForwards(await remoteForwardList());
    } catch {
      setForwards([]);
    }
  }, []);

  useEffect(() => {
    void refresh();
    void refreshDiscovery();
    void refreshForwards();
  }, [refresh, refreshDiscovery, refreshForwards]);

  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), 5000);
    return () => window.clearTimeout(timer);
  }, [notice]);

  useEffect(() => {
    if (!credentialOpen) return;
    setCredentialValue('');
    setCredentialPassphrase('');
    setCredentialCertificate('');
    setCredentialError(null);
  }, [credentialOpen, selectedId]);

  const showNotice = (tone: 'ok' | 'error', text: string) => setNotice({ tone, text });

  const updateServer = (server: RemoteServer) => {
    setServers((current) => {
      const exists = current.some((entry) => entry.id === server.id);
      return exists
        ? current.map((entry) => (entry.id === server.id ? server : entry))
        : [...current, server];
    });
  };

  const openEditor = (draft: ServerDraft) => {
    setEditor(draft);
    setEditorStep(0);
    setEditorError(null);
  };

  const saveServer = async () => {
    if (!editor) return;
    setSaving(true);
    setEditorError(null);
    try {
      let saved = await remoteServerSave({
        id: editor.id ?? null,
        name: editor.name.trim() || editor.host.trim(),
        host: editor.host.trim(),
        port: Number.parseInt(editor.port, 10) || DEFAULT_SSH_PORT,
        username: editor.username.trim(),
        auth_kind: editor.authKind,
        project_dir: editor.projectScoped && hasProject ? projectDir : null,
        via_server_id: editor.viaServerId || null,
        tags: editor.tags.split(',').map((tag) => tag.trim()).filter(Boolean),
      });
      updateServer(saved);

      if (editor.credential.trim()) {
        try {
          await remoteServerStoreCredential({
            serverId: saved.id,
            authKind: editor.authKind,
            privateKey: editor.authKind === 'key' ? editor.credential : undefined,
            passphrase: editor.authKind === 'key' ? editor.passphrase : undefined,
            certificate: editor.authKind === 'key' ? editor.certificate : undefined,
            password: editor.authKind === 'password' ? editor.credential : undefined,
          });
          saved = { ...saved, has_credential: true };
          updateServer(saved);
        } catch (cause) {
          setEditor((current) => (current ? { ...current, id: saved.id } : current));
          setEditorError(`Server saved, but the credential could not be stored: ${errorText(cause)}`);
          return;
        }
      }

      setSelectedId(saved.id);
      setEditor(null);
      setTestResult(null);
      setCredentialOpen(false);
      showNotice('ok', `${saved.name} saved.`);
      if (saved.has_credential) {
        void testConnection(saved);
      } else {
        setCredentialOpen(true);
      }
    } catch (cause) {
      setEditorError(errorText(cause));
    } finally {
      setSaving(false);
    }
  };

  const removeServer = async (server: RemoteServer) => {
    setRemoteBusy(`delete:${server.id}`);
    try {
      await remoteServerDelete(server.id);
      setServers((current) => current.filter((entry) => entry.id !== server.id));
      setSelectedId(null);
      setCredentialOpen(false);
      showNotice('ok', `${server.name} deleted.`);
      void refreshDiscovery();
    } catch (cause) {
      showNotice('error', errorText(cause));
    } finally {
      setRemoteBusy(null);
    }
  };

  const importDiscovered = async (host: SshConfigHost) => {
    if (importingAlias) return;
    if (host.has_proxy_jump || host.has_proxy_command) {
      showNotice(
        'error',
        'This alias uses ProxyJump or ProxyCommand. Aleph does not import jump routes from the OpenSSH config; add the host manually and choose a saved server as its jump host.',
      );
      return;
    }
    setImportingAlias(host.alias);
    try {
      const saved = await remoteSshConfigImport(host.alias, projectDir || null);
      updateServer(saved);
      setSelectedId(saved.id);
      setTestResult(null);
      setCredentialOpen(false);
      showNotice(
        'ok',
        saved.name !== host.alias
          ? `${host.alias} is already saved as ${saved.name}.`
          : saved.has_credential
            ? `${saved.name} imported from the SSH config.`
            : `${saved.name} imported from the SSH config. Add a credential before connecting.`,
      );
      await refreshDiscovery();
    } catch (cause) {
      showNotice('error', errorText(cause));
    } finally {
      setImportingAlias(null);
    }
  };

  const saveCredential = async () => {
    if (!selected) return;
    setCredentialBusy(true);
    setCredentialError(null);
    try {
      await remoteServerStoreCredential({
        serverId: selected.id,
        authKind: selected.auth_kind,
        privateKey: selected.auth_kind === 'key' ? credentialValue : undefined,
        passphrase: selected.auth_kind === 'key' ? credentialPassphrase : undefined,
        certificate: selected.auth_kind === 'key' ? credentialCertificate : undefined,
        password: selected.auth_kind === 'password' ? credentialValue : undefined,
      });
      setCredentialValue('');
      setCredentialPassphrase('');
      setCredentialCertificate('');
      setCredentialOpen(false);
      await refresh();
      showNotice('ok', 'Credential stored. Testing the connection...');
      void testConnection(selected);
    } catch (cause) {
      setCredentialError(errorText(cause));
    } finally {
      setCredentialBusy(false);
    }
  };

  const clearCredential = async (server: RemoteServer) => {
    setRemoteBusy(`credential:${server.id}`);
    try {
      await remoteServerClearCredential(server.id);
      await refresh();
      showNotice('ok', 'Credential removed.');
    } catch (cause) {
      showNotice('error', errorText(cause));
    } finally {
      setRemoteBusy(null);
    }
  };

  const testConnection = async (server: RemoteServer) => {
    setTesting(true);
    setTestResult(null);
    try {
      const result = await remoteServerTest(server.id);
      setTestResult(result);
      await refresh();
      showNotice(
        result.ok ? 'ok' : 'error',
        result.ok ? result.detail : result.detail,
      );
    } catch (cause) {
      setTestResult({ ok: false, status: 'error', detail: errorText(cause), host_key_unverified: false });
    } finally {
      setTesting(false);
    }
  };

  const trustHost = async (server: RemoteServer, fingerprint: string) => {
    setTesting(true);
    try {
      await remoteServerTrust(server.id, fingerprint);
      const result = await remoteServerTest(server.id);
      setTestResult(result);
      await refresh();
      showNotice(result.ok ? 'ok' : 'error', result.detail);
    } catch (cause) {
      setTestResult({ ok: false, status: 'error', detail: errorText(cause), host_key_unverified: false });
    } finally {
      setTesting(false);
    }
  };

  const openSftp = () => {
    setSftpOpen(true);
  };

  const startForward = async (server: RemoteServer) => {
    setForwardBusy('start');
    try {
      const forward = await remoteForwardStart({
        serverId: server.id,
        bindPort: Number.parseInt(forwardBind, 10) || 0,
        targetHost: forwardHost,
        targetPort: Number.parseInt(forwardPort, 10) || 0,
      });
      await refreshForwards();
      showNotice('ok', `Forward listening on 127.0.0.1:${forward.bind_port}.`);
    } catch (cause) {
      showNotice('error', errorText(cause));
    } finally {
      setForwardBusy(null);
    }
  };

  const stopForward = async (forward: RemoteForward) => {
    setForwardBusy(forward.id);
    try {
      await remoteForwardStop(forward.id);
      await refreshForwards();
      showNotice('ok', 'Forward stopped.');
    } catch (cause) {
      showNotice('error', errorText(cause));
    } finally {
      setForwardBusy(null);
    }
  };

  const editingServer = editor?.id ? servers.find((server) => server.id === editor.id) : null;
  const hasStoredCredential = Boolean(editingServer?.has_credential);
  const machineReady = Boolean(editor?.host.trim() && editor?.username.trim());
  const authReady = Boolean(
    editor &&
      (editor.credential.trim() ||
        (hasStoredCredential && editingServer?.auth_kind === editor.authKind)),
  );

  const selectServer = (id: string) => {
    setSelectedId(id);
    setTestResult(null);
    setCredentialOpen(false);
  };

  const clearSelection = () => {
    setSelectedId(null);
    setTestResult(null);
    setCredentialOpen(false);
  };

  return (
    <div className="haru-servers-page">
      <div className="haru-servers-toolbar">
        <div className="haru-servers-toolbar__meta">
          <span>{servers.length} {servers.length === 1 ? 'host' : 'hosts'}</span>
          <span>{onlineCount} online</span>
        </div>
        <div className="haru-servers-view" role="group" aria-label="Server view">
          <button
            type="button"
            className="haru-servers-view__btn"
            aria-pressed={viewMode === 'list'}
            onClick={() => setViewMode('list')}
            title="Show the saved server list"
          >
            <PhosphorIcon icon={ListBulletsIcon} size={14} strokeWidth={1.7} color="currentColor" />
            List
          </button>
          <button
            type="button"
            className="haru-servers-view__btn"
            aria-pressed={viewMode === 'canvas'}
            onClick={() => setViewMode('canvas')}
            title="Show saved servers on a connection canvas"
          >
            <PhosphorIcon icon={TreeStructureIcon} size={14} strokeWidth={1.7} color="currentColor" />
            Canvas
          </button>
        </div>
        <label className="haru-servers-toolbar__search">
          <PhosphorIcon icon={SearchIcon} size={13} strokeWidth={1.7} color="currentColor" />
          <input
            value={serverQuery}
            onChange={(event) => setServerQuery(event.target.value)}
            placeholder="Find a server"
            aria-label="Find a server"
            spellCheck={false}
          />
        </label>
        <button
          type="button"
          className="haru-servers-btn"
          onClick={() => {
            void refresh();
            void refreshDiscovery();
          }}
        >
          <PhosphorIcon icon={RefreshIcon} size={13} strokeWidth={1.8} color="currentColor" />
          Refresh
        </button>
        <button
          type="button"
          className="haru-servers-btn haru-servers-btn--accent"
          onClick={() => openEditor({ ...EMPTY_DRAFT, projectScoped: false })}
        >
          <PhosphorIcon icon={PlusIcon} size={13} strokeWidth={2} color="currentColor" />
          New server
        </button>
      </div>

      <AnimatePresence>
        {notice && (
          <motion.div
            className="haru-servers-notice"
            data-tone={notice.tone}
            initial={{ opacity: 0, y: -4 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, y: -4 }}
            transition={easeSnappy}
            role={notice.tone === 'error' ? 'alert' : 'status'}
          >
            <PhosphorIcon
              icon={notice.tone === 'error' ? Alert02Icon : CheckCircle01Icon}
              size={14}
              strokeWidth={1.8}
              color="currentColor"
            />
            <span>{notice.text}</span>
          </motion.div>
        )}
      </AnimatePresence>

      {loadError && (
        <div className="haru-servers-notice" data-tone="error" role="alert">
          <PhosphorIcon icon={Alert02Icon} size={14} strokeWidth={1.8} color="currentColor" />
          <span>{loadError}</span>
        </div>
      )}

      {viewMode === 'canvas' && unsavedDiscoveredCount > 0 && (
        <div className="haru-servers-canvas-hint" role="status">
          <PhosphorIcon icon={TerminalWindowIcon} size={14} strokeWidth={1.7} color="currentColor" />
          <span>
            {unsavedDiscoveredCount} SSH config {unsavedDiscoveredCount === 1 ? 'host is' : 'hosts are'} waiting in List view.
          </span>
          <button type="button" onClick={() => setViewMode('list')}>Show list</button>
        </div>
      )}

      <div className={`haru-servers-stage${viewMode === 'canvas' ? ' is-canvas' : ''}`}>
        {viewMode === 'canvas' && (
          <ServerCanvas
            servers={filteredServers}
            selectedId={selectedId}
            onSelect={selectServer}
            onAdd={() => openEditor({ ...EMPTY_DRAFT, projectScoped: false })}
            onClose={clearSelection}
          />
        )}

        {/* Compact grouped rows; detail stays in the same measured column. */}
        <section className="haru-servers-workspace">
          <aside className="haru-server-list" aria-label="Saved servers">
          <div className="haru-server-list__items">
            {loading ? (
              <div className="haru-server-list__empty">Reading server profiles...</div>
            ) : (
              <>
                {projectServers.length > 0 && (
                  <div className="haru-server-group">
                    <div className="haru-server-group__label">This project</div>
                    {projectServers.map((server) => (
                      <button
                        key={server.id}
                        type="button"
                        className="haru-server-list__item"
                        data-selected={server.id === selectedId || undefined}
                        onClick={() => selectServer(server.id)}
                      >
                        <span className="haru-server-list__icon" aria-hidden="true">
                          <PhosphorIcon
                            icon={server.via_server_id ? CubeIcon : server.project_dir ? FolderIcon : Globe02Icon}
                            size={15}
                            strokeWidth={1.6}
                            color="currentColor"
                          />
                        </span>
                        <span className="haru-server-list__copy">
                          <strong>{server.name}</strong>
                          <small>{serverAddress(server)}</small>
                        </span>
                        <span
                          className="haru-server-list__dot"
                          data-tone={statusTone(server.status)}
                          title={statusLabel(server.status)}
                        />
                      </button>
                    ))}
                  </div>
                )}
                {globalServers.length > 0 && (
                  <div className="haru-server-group">
                    <div className="haru-server-group__label">Global</div>
                    {globalServers.map((server) => (
                      <button
                        key={server.id}
                        type="button"
                        className="haru-server-list__item"
                        data-selected={server.id === selectedId || undefined}
                        onClick={() => selectServer(server.id)}
                      >
                        <span className="haru-server-list__icon" aria-hidden="true">
                          <PhosphorIcon
                            icon={server.via_server_id ? CubeIcon : server.project_dir ? FolderIcon : Globe02Icon}
                            size={15}
                            strokeWidth={1.6}
                            color="currentColor"
                          />
                        </span>
                        <span className="haru-server-list__copy">
                          <strong>{server.name}</strong>
                          <small>{serverAddress(server)}</small>
                        </span>
                        <span
                          className="haru-server-list__dot"
                          data-tone={statusTone(server.status)}
                          title={statusLabel(server.status)}
                        />
                      </button>
                    ))}
                  </div>
                )}
                <div className="haru-server-group haru-server-group--discovered">
                  <div className="haru-server-group__label">
                    <span>SSH config</span>
                    {discoveredHosts.length > 0 && (
                      <span className="haru-server-group__count">{discoveredHosts.length}</span>
                    )}
                  </div>
                  {sshConfigState && (
                    <div className="haru-server-group__state" role="status">
                      <span>{sshConfigState.title}</span>
                      {sshConfigState.detail && <small>{sshConfigState.detail}</small>}
                      {sshConfigState.retry && (
                        <button
                          type="button"
                          className="haru-server-group__state-action"
                          onClick={() => void refreshDiscovery()}
                        >
                          Retry
                        </button>
                      )}
                    </div>
                  )}
                  {discoveredHosts.map((host) => {
                    const unsupported = host.has_proxy_jump || host.has_proxy_command;
                    const importing = importingAlias === host.alias;
                    return (
                      <button
                        key={host.alias}
                        type="button"
                        className="haru-server-list__item haru-server-discovered"
                        data-unsupported={unsupported || undefined}
                        aria-disabled={importing || undefined}
                        title={
                          unsupported
                            ? 'ProxyJump and ProxyCommand routes are not imported from the SSH config'
                            : `Import ${host.alias} from ${host.source}`
                        }
                        onClick={() => void importDiscovered(host)}
                      >
                        <span className="haru-server-list__icon" aria-hidden="true">
                          <PhosphorIcon
                            icon={TerminalWindowIcon}
                            size={15}
                            strokeWidth={1.6}
                            color="currentColor"
                          />
                        </span>
                        <span className="haru-server-list__copy">
                          <strong>{host.alias}</strong>
                          <small>
                            {host.username}@{host.host_name}
                            {host.port === DEFAULT_SSH_PORT ? '' : `:${host.port}`}
                          </small>
                          <span className="haru-server-discovered__note">
                            {unsupported ? 'Jump route not imported' : `${host.source} · not saved`}
                          </span>
                        </span>
                        <span className="haru-server-discovered__action">
                          {importing ? 'Importing...' : unsupported ? 'Manual only' : 'Import'}
                        </span>
                      </button>
                    );
                  })}
                  {discovery && discovery.skipped_patterns > 0 && (
                    <p className="haru-server-group__note">
                      Wildcard Host patterns stay in OpenSSH and are not imported.
                    </p>
                  )}
                </div>
                {servers.length === 0 && discoveredHosts.length === 0 && (
                  <div className="haru-server-list__empty">
                    <span>No saved servers yet.</span>
                    <small>Use an SSH config host below, or add one.</small>
                  </div>
                )}
                {servers.length > 0 && filteredServers.length === 0 && (
                  <div className="haru-server-list__empty">
                    <span>No saved server matches.</span>
                    <small>Try a name, host, or username.</small>
                  </div>
                )}
              </>
            )}
          </div>

          <button
            type="button"
            className="haru-server-list__add"
            onClick={() => openEditor({ ...EMPTY_DRAFT, projectScoped: false })}
          >
            <PhosphorIcon icon={PlusIcon} size={13} strokeWidth={1.9} color="currentColor" />
            Add server or VM
          </button>
        </aside>

        <div className="haru-server-detail" data-empty={!selected || undefined}>
          {viewMode === 'canvas' && selected && (
            <button
              type="button"
              className="haru-conncanvas__float-close"
              onClick={clearSelection}
              aria-label="Close server details"
            >
              <PhosphorIcon icon={XIcon} size={12} strokeWidth={1.8} color="currentColor" />
            </button>
          )}
          <aside className="haru-server-preview">
            {selected ? (
              <>
                <div className="haru-server-preview__head">
                  <div>
                    <span className="haru-servers-eyebrow">{selected.project_dir ? 'Project server' : 'Global server'}</span>
                    <h5>{selected.name}</h5>
                  </div>
                  <span className="haru-server-preview__status" data-tone={statusTone(selected.status)}>
                    {statusLabel(selected.status)}
                  </span>
                </div>

                <dl className="haru-server-preview__meta">
                  <div><dt>Host</dt><dd>{selected.host}{selected.port === 22 ? '' : `:${selected.port}`}</dd></div>
                  <div><dt>User</dt><dd>{selected.username}</dd></div>
                  <div><dt>Auth</dt><dd>{selected.auth_kind === 'key' ? 'Private key' : 'Password'}</dd></div>
                  <div><dt>Route</dt><dd>{selected.via_server_id ? servers.find((server) => server.id === selected.via_server_id)?.name ?? 'Jump host' : 'Direct'}</dd></div>
                  <div><dt>Last seen</dt><dd>{relTime(selected.last_connected_ms)}</dd></div>
                </dl>

                {selected.fingerprint ? (
                  <div className="haru-server-preview__fingerprint">
                    <span>Trusted host key</span>
                    <code>{selected.fingerprint}</code>
                  </div>
                ) : (
                  <div className="haru-server-preview__warning">
                    <PhosphorIcon icon={Alert02Icon} size={13} strokeWidth={1.8} color="currentColor" />
                    Host key is verified on the first connection.
                  </div>
                )}

                <div className="haru-server-preview__agent">
                  <span>
                    <PhosphorIcon icon={ShieldCheck01Icon} size={12} strokeWidth={1.8} color="currentColor" />
                    Agent access
                  </span>
                  <small>
                    The remote tool can run commands here. The credential stays encrypted and never
                    enters the prompt.
                  </small>
                </div>

                {selected.last_error && (
                  <div className="haru-server-preview__error">{selected.last_error}</div>
                )}

                {testResult && (
                  <div className="haru-server-preview__test" data-ok={testResult.ok || undefined}>
                    <strong>{testResult.ok ? 'Connection OK' : testResult.detail}</strong>
                    {testResult.host_key_unverified && testResult.fingerprint && (
                      <div className="haru-server-preview__trust">
                        <span>Fingerprint</span>
                        <code>{testResult.fingerprint}</code>
                        <button
                          type="button"
                          className="haru-servers-btn haru-servers-btn--accent"
                          disabled={testing}
                          onClick={() => void trustHost(selected, testResult.fingerprint!)}
                        >
                          Trust &amp; test
                        </button>
                      </div>
                    )}
                  </div>
                )}

                <div className="haru-server-preview__actions">
                  <button
                    type="button"
                    className="haru-servers-btn haru-servers-btn--accent"
                    disabled={testing || !selected.has_credential}
                    title={selected.has_credential ? 'Connect and run a no-op command' : 'Add a credential first'}
                    onClick={() => void testConnection(selected)}
                  >
                    {testing ? 'Testing...' : 'Test connection'}
                  </button>
                  <button
                    type="button"
                    className="haru-servers-btn"
                    onClick={() => {
                      openEditor(draftFrom(selected));
                    }}
                  >
                    <PhosphorIcon icon={Edit02Icon} size={13} strokeWidth={1.8} color="currentColor" />
                    Edit
                  </button>
                  <button
                    type="button"
                    className="haru-servers-btn"
                    disabled={!selected.has_credential}
                    title={selected.has_credential ? 'Browse remote files over SFTP' : 'Add a credential first'}
                    onClick={openSftp}
                  >
                    Files
                  </button>
                </div>

                <div className="haru-server-preview__credential">
                  <div className="haru-server-preview__credential-head">
                    <span>
                      <PhosphorIcon icon={LockPasswordIcon} size={13} strokeWidth={1.7} color="currentColor" />
                      Encrypted credential
                    </span>
                    {selected.has_credential && (
                      <button
                        type="button"
                        className="haru-server-preview__link"
                        disabled={remoteBusy !== null}
                        onClick={() => void clearCredential(selected)}
                      >
                        Remove
                      </button>
                    )}
                  </div>
                  {credentialOpen ? (
                    <motion.div
                      className="haru-server-credential-form"
                      initial={{ opacity: 0, y: 4 }}
                      animate={{ opacity: 1, y: 0 }}
                    >
                      <label htmlFor={`${baseId}-credential`}>
                        {selected.auth_kind === 'key' ? 'Private key' : 'Password'}
                      </label>
                      {selected.auth_kind === 'key' ? (
                        <textarea
                          id={`${baseId}-credential`}
                          value={credentialValue}
                          onChange={(event) => setCredentialValue(event.target.value)}
                          placeholder={'-----BEGIN OPENSSH PRIVATE KEY-----'}
                          spellCheck={false}
                          autoComplete="off"
                          rows={5}
                        />
                      ) : (
                        <input
                          id={`${baseId}-credential`}
                          type="password"
                          value={credentialValue}
                          onChange={(event) => setCredentialValue(event.target.value)}
                          autoComplete="new-password"
                          placeholder="SSH password"
                        />
                      )}
                      {selected.auth_kind === 'key' && (
                        <>
                          <input
                            type="password"
                            value={credentialPassphrase}
                            onChange={(event) => setCredentialPassphrase(event.target.value)}
                            autoComplete="new-password"
                            placeholder="Key passphrase (if encrypted)"
                          />
                          <textarea
                            value={credentialCertificate}
                            onChange={(event) => setCredentialCertificate(event.target.value)}
                            placeholder="OpenSSH certificate (optional, -----BEGIN OPENSSH CERTIFICATE-----)"
                            spellCheck={false}
                            autoComplete="off"
                            rows={3}
                            aria-label="OpenSSH certificate"
                          />
                        </>
                      )}
                      {credentialError && <p className="haru-server-credential-form__error">{credentialError}</p>}
                      <div className="haru-server-credential-form__actions">
                        <button
                          type="button"
                          className="haru-servers-btn"
                          onClick={() => setCredentialOpen(false)}
                        >
                          Cancel
                        </button>
                        <button
                          type="button"
                          className="haru-servers-btn haru-servers-btn--accent"
                          disabled={credentialBusy || !credentialValue.trim()}
                          onClick={() => void saveCredential()}
                        >
                          {credentialBusy ? 'Saving...' : 'Save credential'}
                        </button>
                      </div>
                    </motion.div>
                  ) : (
                    <div className="haru-server-preview__credential-body">
                      <span>{selected.has_credential ? 'Stored and encrypted at rest.' : 'No credential stored.'}</span>
                      <button
                        type="button"
                        className="haru-servers-btn"
                        onClick={() => setCredentialOpen(true)}
                      >
                        {selected.has_credential ? 'Replace' : 'Add credential'}
                      </button>
                    </div>
                  )}
                </div>

                <div className="haru-server-preview__forward">
                  <div className="haru-server-preview__credential-head">
                    <span>
                      <PhosphorIcon icon={Globe02Icon} size={13} strokeWidth={1.7} color="currentColor" />
                      Local port forward
                    </span>
                    <span className="haru-server-preview__forward-hint">127.0.0.1 only</span>
                  </div>
                  <div className="haru-server-forward-form">
                    <input
                      value={forwardBind}
                      onChange={(event) => setForwardBind(event.target.value.replace(/[^0-9]/g, ''))}
                      placeholder="Local port (0 = auto)"
                      aria-label="Local bind port"
                      inputMode="numeric"
                    />
                    <input
                      value={forwardHost}
                      onChange={(event) => setForwardHost(event.target.value)}
                      placeholder="Target host"
                      aria-label="Target host"
                      spellCheck={false}
                    />
                    <input
                      value={forwardPort}
                      onChange={(event) => setForwardPort(event.target.value.replace(/[^0-9]/g, ''))}
                      placeholder="Target port"
                      aria-label="Target port"
                      inputMode="numeric"
                    />
                    <button
                      type="button"
                      className="haru-servers-btn"
                      disabled={forwardBusy !== null || !forwardHost.trim() || !forwardPort}
                      onClick={() => void startForward(selected)}
                    >
                      {forwardBusy === 'start' ? 'Starting...' : 'Start'}
                    </button>
                  </div>
                  {forwards.filter((forward) => forward.server_id === selected.id).length > 0 && (
                    <div className="haru-server-forward-list">
                      {forwards
                        .filter((forward) => forward.server_id === selected.id)
                        .map((forward) => (
                          <div className="haru-server-forward-row" key={forward.id}>
                            <code>127.0.0.1:{forward.bind_port}</code>
                            <span>to {forward.target_host}:{forward.target_port}</span>
                            <button
                              type="button"
                              className="haru-server-preview__link"
                              disabled={forwardBusy !== null}
                              onClick={() => void stopForward(forward)}
                            >
                              Stop
                            </button>
                          </div>
                        ))}
                    </div>
                  )}
                </div>

                <button
                  type="button"
                  className="haru-server-preview__delete"
                  disabled={remoteBusy !== null}
                  onClick={() => void removeServer(selected)}
                >
                  <PhosphorIcon icon={Delete02Icon} size={12} strokeWidth={1.8} color="currentColor" />
                  Delete server
                </button>
              </>
            ) : (
              <div className="haru-server-preview__empty">
                <PhosphorIcon icon={Globe02Icon} size={24} strokeWidth={1.4} color="currentColor" />
                <strong>No server selected</strong>
                <span>Pick a host from the list or add your first server.</span>
              </div>
            )}
              </aside>
        </div>
        </section>
      </div>

      {/* Server editor */}
      <AnimatePresence>
        {editor && (
          <motion.div
            className="haru-server-modal-backdrop"
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            onClick={() => setEditor(null)}
          >
            <motion.div
              ref={editorRef}
              className="haru-server-modal"
              role="dialog"
              aria-modal="true"
              aria-labelledby={`${baseId}-editor-title`}
              initial={{ opacity: 0, y: 12, scale: 0.98 }}
              animate={{ opacity: 1, y: 0, scale: 1 }}
              exit={{ opacity: 0, y: 8, scale: 0.98 }}
              transition={easeSnappy}
              onClick={(event) => event.stopPropagation()}
            >
              <header>
                <div>
                  <span className="haru-servers-eyebrow">
                    {editor.id ? 'Edit machine' : 'Add a machine'}
                  </span>
                  <h4 id={`${baseId}-editor-title`}>
                    {editorStep === 0
                      ? 'Where is it?'
                      : editorStep === 1
                        ? 'How should Aleph sign in?'
                        : 'Ready to connect'}
                  </h4>
                </div>
                <button type="button" className="haru-server-modal__close" onClick={() => setEditor(null)} aria-label="Close">
                  X
                </button>
              </header>

              <div className="haru-server-steps" aria-label="Connection setup steps">
                {['Machine', 'Sign in', 'Review'].map((label, index) => (
                  <button
                    key={label}
                    type="button"
                    data-active={index === editorStep || undefined}
                    data-done={index < editorStep || undefined}
                    onClick={() => {
                      if (index < editorStep) setEditorStep(index);
                    }}
                    disabled={index > editorStep}
                  >
                    <span>
                      {index < editorStep ? (
                        <PhosphorIcon icon={CheckCircle01Icon} size={12} strokeWidth={2} color="currentColor" />
                      ) : (
                        index + 1
                      )}
                    </span>
                    {label}
                  </button>
                ))}
              </div>

              {editorStep === 0 && (
                <div className="haru-server-wizard">
                  <p className="haru-server-wizard__intro">
                    Enter the address of the machine you want to reach. It can be a physical server,
                    a cloud VM, or a local VM with SSH enabled.
                  </p>

                  <label className="haru-field">
                    <span>Host or IP address</span>
                    <input
                      value={editor.host}
                      onChange={(event) => {
                        const raw = event.target.value;
                        if (raw.includes('@') || /^ssh\s/i.test(raw)) {
                          const parsed = parseSshTarget(raw);
                          setEditor({
                            ...editor,
                            host: parsed.host,
                            username: parsed.username ?? editor.username,
                            port: parsed.port ?? editor.port,
                          });
                        } else {
                          setEditor({ ...editor, host: raw });
                        }
                      }}
                      onBlur={(event) => {
                        const parsed = parseSshTarget(event.target.value);
                        if (parsed.username || parsed.port) {
                          setEditor({
                            ...editor,
                            host: parsed.host,
                            username: parsed.username ?? editor.username,
                            port: parsed.port ?? editor.port,
                          });
                        }
                      }}
                      placeholder="192.168.1.20 or server.example.com"
                      spellCheck={false}
                      autoFocus
                    />
                    <small>
                      Paste <code>user@host</code> or <code>ssh user@host -p 2222</code> and Aleph
                      fills in the username and port.
                    </small>
                  </label>

                  <label className="haru-field">
                    <span>Username</span>
                    <input
                      value={editor.username}
                      onChange={(event) => setEditor({ ...editor, username: event.target.value })}
                      placeholder="root, ubuntu, or deploy"
                      spellCheck={false}
                    />
                    <small>The account Aleph should use on that machine.</small>
                  </label>

                  <label className="haru-field">
                    <span>Display name <em>optional</em></span>
                    <input
                      value={editor.name}
                      onChange={(event) => setEditor({ ...editor, name: event.target.value })}
                      placeholder="Build VM, staging box, home lab..."
                    />
                  </label>

                  <div className="haru-server-target">
                    <span>Aleph will connect to</span>
                    <code>{machineLabel(editor)}</code>
                  </div>
                </div>
              )}

              {editorStep === 1 && (
                <div className="haru-server-wizard">
                  <p className="haru-server-wizard__intro">
                    Aleph signs in over SSH. Pick the method the machine already accepts.
                  </p>

                  <div className="haru-auth-choice" role="radiogroup" aria-label="Authentication method">
                    <button
                      type="button"
                      role="radio"
                      aria-checked={editor.authKind === 'key'}
                      data-active={editor.authKind === 'key' || undefined}
                      onClick={() => setEditor({ ...editor, authKind: 'key' })}
                    >
                      <span className="haru-auth-choice__icon">
                        <PhosphorIcon icon={Key01Icon} size={17} strokeWidth={1.7} color="currentColor" />
                      </span>
                      <span className="haru-auth-choice__copy">
                        <strong>Private key (.pem)</strong>
                        <small>Use the private key from your cloud provider or ~/.ssh.</small>
                      </span>
                    </button>
                    <button
                      type="button"
                      role="radio"
                      aria-checked={editor.authKind === 'password'}
                      data-active={editor.authKind === 'password' || undefined}
                      onClick={() => setEditor({ ...editor, authKind: 'password' })}
                    >
                      <span className="haru-auth-choice__icon">
                        <PhosphorIcon icon={LockPasswordIcon} size={17} strokeWidth={1.7} color="currentColor" />
                      </span>
                      <span className="haru-auth-choice__copy">
                        <strong>Password</strong>
                        <small>Use the SSH password for this username.</small>
                      </span>
                    </button>
                  </div>

                  {editor.authKind === 'key' ? (
                    <>
                      <label className="haru-field">
                        <span>Private key contents</span>
                        <textarea
                          value={editor.credential}
                          onChange={(event) => setEditor({ ...editor, credential: event.target.value })}
                          placeholder={'-----BEGIN OPENSSH PRIVATE KEY-----\n...\n-----END OPENSSH PRIVATE KEY-----'}
                          spellCheck={false}
                          autoComplete="off"
                          rows={5}
                        />
                        <small>
                          Open the <code>.pem</code> or private key file in a text editor and paste
                          everything, including the BEGIN and END lines. Never paste a{' '}
                          <code>.pub</code> file.
                        </small>
                      </label>
                      <label className="haru-field">
                        <span>Key passphrase <em>if encrypted</em></span>
                        <input
                          type="password"
                          value={editor.passphrase}
                          onChange={(event) => setEditor({ ...editor, passphrase: event.target.value })}
                          autoComplete="new-password"
                          placeholder="Leave blank if the key has no passphrase"
                        />
                      </label>
                      <details className="haru-server-advanced">
                        <summary>Advanced: SSH certificate</summary>
                        <label className="haru-field">
                          <span>Certificate</span>
                          <textarea
                            value={editor.certificate}
                            onChange={(event) => setEditor({ ...editor, certificate: event.target.value })}
                            placeholder="-----BEGIN OPENSSH CERTIFICATE-----"
                            spellCheck={false}
                            autoComplete="off"
                            rows={3}
                          />
                          <small>Optional. Only needed for short-lived SSH certificates.</small>
                        </label>
                      </details>
                    </>
                  ) : (
                    <label className="haru-field">
                      <span>Password</span>
                      <input
                        type="password"
                        value={editor.credential}
                        onChange={(event) => setEditor({ ...editor, credential: event.target.value })}
                        autoComplete="new-password"
                        placeholder="SSH password"
                      />
                      <small>
                        This is the password for <code>{editor.username || 'this user'}</code> on{' '}
                        <code>{editor.host || 'this machine'}</code>, not your Aleph password.
                      </small>
                    </label>
                  )}

                  {hasStoredCredential && (
                    <p className="haru-server-wizard__note">
                      A credential is already stored for this machine. Leave this blank to keep it.
                    </p>
                  )}
                </div>
              )}

              {editorStep === 2 && (
                <div className="haru-server-wizard">
                  <div className="haru-server-review">
                    <div>
                      <span>Machine</span>
                      <strong>{editor.name.trim() || editor.host}</strong>
                      <code>{machineLabel(editor)}</code>
                    </div>
                    <div>
                      <span>Sign in</span>
                      <strong>{editor.authKind === 'key' ? 'Private key' : 'Password'}</strong>
                      <small>
                        {editor.credential.trim()
                          ? 'New encrypted credential'
                          : 'Existing credential kept'}
                      </small>
                    </div>
                    <div>
                      <span>Route</span>
                      <strong>
                        {editor.viaServerId
                          ? servers.find((server) => server.id === editor.viaServerId)?.name ?? 'Jump host'
                          : 'Direct connection'}
                      </strong>
                    </div>
                    <div>
                      <span>Scope</span>
                      <strong>{editor.projectScoped ? 'This project only' : 'All projects'}</strong>
                    </div>
                  </div>

                  <label className="haru-field">
                    <span>Jump host <em>optional</em></span>
                    <select
                      value={editor.viaServerId}
                      onChange={(event) => setEditor({ ...editor, viaServerId: event.target.value })}
                    >
                      <option value="">Direct connection</option>
                      {servers
                        .filter((server) => server.id !== editor.id && !server.via_server_id)
                        .map((server) => (
                          <option key={server.id} value={server.id}>
                            {server.name} - {server.username}@{server.host}:{server.port}
                          </option>
                        ))}
                    </select>
                    <small>Use another saved server as a bastion if this machine is private.</small>
                  </label>

                  <div className="haru-field-row">
                    <label className="haru-field">
                      <span>Tags <em>optional</em></span>
                      <input
                        value={editor.tags}
                        onChange={(event) => setEditor({ ...editor, tags: event.target.value })}
                        placeholder="staging, web"
                      />
                    </label>
                    <label className="haru-server-modal__check">
                      <input
                        type="checkbox"
                        checked={editor.projectScoped}
                        disabled={!hasProject}
                        onChange={(event) => setEditor({ ...editor, projectScoped: event.target.checked })}
                      />
                      <span>Only this project</span>
                    </label>
                  </div>

                  <p className="haru-server-modal__note">
                    <PhosphorIcon icon={ShieldCheck01Icon} size={13} strokeWidth={1.7} color="currentColor" />
                    The credential is stored encrypted. On the first connection Aleph shows the host
                    key fingerprint so you can verify the machine before trusting it.
                  </p>
                </div>
              )}

              {editorError && <div className="haru-server-credential-form__error">{editorError}</div>}

              <footer>
                <button
                  type="button"
                  className="haru-servers-btn"
                  onClick={() => {
                    if (editorStep === 0) setEditor(null);
                    else setEditorStep((step) => step - 1);
                  }}
                >
                  {editorStep === 0 ? 'Cancel' : 'Back'}
                </button>
                {editorStep < 2 ? (
                  <button
                    type="button"
                    className="haru-servers-btn haru-servers-btn--accent"
                    disabled={editorStep === 0 ? !machineReady : !authReady}
                    onClick={() => setEditorStep((step) => step + 1)}
                  >
                    Continue
                    <PhosphorIcon icon={ArrowRight01Icon} size={13} strokeWidth={1.8} color="currentColor" />
                  </button>
                ) : (
                  <button
                    type="button"
                    className="haru-servers-btn haru-servers-btn--accent"
                    disabled={saving || !machineReady || !authReady}
                    onClick={() => void saveServer()}
                  >
                    {saving ? 'Connecting...' : editor.id ? 'Save changes' : 'Save and connect'}
                  </button>
                )}
              </footer>
            </motion.div>
          </motion.div>
        )}
      </AnimatePresence>

      {/* SFTP browser — the same shared remote-files surface the dock uses. */}
      <Modal
        open={sftpOpen && Boolean(selected)}
        onClose={() => setSftpOpen(false)}
        size="lg"
        title={selected ? `Files on ${selected.name}` : 'Server files'}
        ariaLabel={selected ? `Files on ${selected.name}` : 'Server files'}
      >
        {selected && (
          <SftpBrowser
            servers={servers}
            serverId={selected.id}
            lockServer
            variant="modal"
          />
        )}
      </Modal>
    </div>
  );
}
