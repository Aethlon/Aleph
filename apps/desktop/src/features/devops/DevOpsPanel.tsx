// DevOps cockpit: GitHub Actions, SSH (terminal + remote browser + exec),
// managed SSH tunnels and the project's environment profiles.
import { useCallback, useEffect, useMemo, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  PlusIcon as Add01Icon,
  WarningCircleIcon as AlertCircleIcon,
  ArrowLeftIcon as ArrowLeft01Icon,
  CloudIcon as CloudServerIcon,
  TrashIcon as Delete02Icon,
  FileIcon as File01Icon,
  FolderIcon as Folder01Icon,
  LinkIcon as Link01Icon,
  PlayIcon,
  ArrowClockwiseIcon as RefreshIcon,
  StackIcon as ServerStack01Icon,
  GearIcon as Settings02Icon,
  TerminalIcon,
  CheckIcon as Tick02Icon,
  FlowArrowIcon as WorkflowSquare01Icon,
} from '@phosphor-icons/react';
import { openUrl } from '@tauri-apps/plugin-opener';
import { useStore } from '../../store';
import { useHaruStore } from '../../store/haruStore';
import {
  githubActionsRepo,
  githubActionsRuns,
  sshExec,
  sshListDir,
  sshReadFile,
  sshTerminalCommand,
  sshTest,
  sshTunnelList,
  sshTunnelStart,
  sshTunnelStop,
  sshWriteFile,
  type GithubRepo,
  type GithubRun,
  type SshEntry,
  type SshHost,
  type TunnelInfo,
} from '../../lib/api/devops';
import {
  blankEnvProfile,
  envProfileToArray,
  loadEnvProfiles,
  profileCwd,
  saveEnvProfiles,
  type TaskEnvProfile,
} from '../terminal/envProfiles';
import { runTaskInTerminal } from '../terminal/runHandoff';
import { Loader } from '../../packages/motion';
import './devops.css';

type Tab = 'ci' | 'ssh' | 'tunnels' | 'env';
type SshRecord = SshHost & { id: string };

const HOSTS_KEY = 'haru:ssh-hosts';

function loadHosts(): SshRecord[] {
  try {
    const raw = localStorage.getItem(HOSTS_KEY);
    const parsed = raw ? JSON.parse(raw) : [];
    return Array.isArray(parsed) ? parsed.filter((h) => h && typeof h.host === 'string') : [];
  } catch {
    return [];
  }
}

function saveHosts(hosts: SshRecord[]): void {
  try { localStorage.setItem(HOSTS_KEY, JSON.stringify(hosts)); } catch { /* quota */ }
}

function newHostId(): string {
  return `ssh-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 5)}`;
}

function remoteJoin(base: string, name: string): string {
  if (name === '..') {
    const parts = base.split('/').filter(Boolean);
    parts.pop();
    return parts.length ? parts.join('/') : '.';
  }
  if (base === '.' || base === '') return name;
  return `${base.replace(/\/+$/, '')}/${name}`;
}

function shortTime(iso: string): string {
  if (!iso) return '';
  const date = new Date(iso);
  return Number.isNaN(date.getTime()) ? iso : date.toLocaleString();
}

const TABS: Array<{ id: Tab; label: string; icon: typeof WorkflowSquare01Icon }> = [
  { id: 'ci', label: 'Pipelines', icon: WorkflowSquare01Icon },
  { id: 'ssh', label: 'SSH', icon: ServerStack01Icon },
  { id: 'tunnels', label: 'Tunnels', icon: Link01Icon },
  { id: 'env', label: 'Environment', icon: Settings02Icon },
];

export default function DevOpsPanel() {
  const project = useHaruStore((s) => s.currentProject);
  const currentDir = useStore((s) => s.currentDir);
  const createTerminalTab = useStore((s) => s.createTerminalTab);
  const root = project?.path ?? currentDir ?? '';
  const [tab, setTab] = useState<Tab>('ci');
  const [error, setError] = useState<string | null>(null);

  // ── CI ───────────────────────────────────────────────────────────────────
  const [runs, setRuns] = useState<GithubRun[]>([]);
  const [repo, setRepo] = useState<GithubRepo | null>(null);
  const [ciLoading, setCiLoading] = useState(false);

  const loadCi = useCallback(async () => {
    if (!root) return;
    setCiLoading(true);
    setError(null);
    try {
      const [r, list] = await Promise.all([githubActionsRepo(root), githubActionsRuns(root, 20)]);
      setRepo(r);
      setRuns(list);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      setRuns([]);
    } finally {
      setCiLoading(false);
    }
  }, [root]);

  useEffect(() => { if (tab === 'ci' && root) void loadCi(); }, [tab, root, loadCi]);

  // ── SSH hosts ───────────────────────────────────────────────────────────
  const [hosts, setHosts] = useState<SshRecord[]>(() => loadHosts());
  const [activeHostId, setActiveHostId] = useState<string | null>(() => loadHosts()[0]?.id ?? null);
  const [hostForm, setHostForm] = useState<SshRecord | null>(null);
  const [remotePath, setRemotePath] = useState('.');
  const [entries, setEntries] = useState<SshEntry[]>([]);
  const [remoteFile, setRemoteFile] = useState<{ path: string; text: string } | null>(null);
  const [sshBusy, setSshBusy] = useState<string | null>(null);
  const [remoteCommand, setRemoteCommand] = useState('');
  const [commandOutput, setCommandOutput] = useState<string | null>(null);
  const activeHost = useMemo(() => hosts.find((h) => h.id === activeHostId) ?? null, [hosts, activeHostId]);

  const persistHosts = (next: SshRecord[]) => {
    setHosts(next);
    saveHosts(next);
  };

  const saveHostForm = () => {
    if (!hostForm || !hostForm.host.trim() || !hostForm.user.trim()) {
      setError('SSH host and user are required.');
      return;
    }
    const record = { ...hostForm, label: hostForm.label.trim() || hostForm.host, port: Number(hostForm.port) || 22 };
    const exists = hosts.some((h) => h.id === record.id);
    persistHosts(exists ? hosts.map((h) => h.id === record.id ? record : h) : [...hosts, record]);
    setActiveHostId(record.id);
    setHostForm(null);
  };

  const deleteHost = (id: string) => {
    const next = hosts.filter((h) => h.id !== id);
    persistHosts(next);
    if (activeHostId === id) setActiveHostId(next[0]?.id ?? null);
  };

  const openSshTerminal = (host: SshRecord) => {
    void createTerminalTab(root || undefined, `SSH: ${host.label}`, sshTerminalCommand(host));
  };

  const testHost = async (host: SshRecord) => {
    setSshBusy(`test:${host.id}`);
    setError(null);
    try {
      await sshTest(host);
      useStore.getState().addNotification(`SSH connection to ${host.label} works.`, 'success');
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSshBusy(null);
    }
  };

  const browse = useCallback(async (host: SshRecord, path: string) => {
    setSshBusy('browse');
    setError(null);
    try {
      const list = await sshListDir(host, path);
      setEntries(list);
      setRemotePath(path);
      setRemoteFile(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSshBusy(null);
    }
  }, []);

  const openRemoteEntry = async (host: SshRecord, entry: SshEntry) => {
    const next = remoteJoin(remotePath, entry.name);
    if (entry.isDir) {
      await browse(host, next);
      return;
    }
    setSshBusy('read');
    setError(null);
    try {
      setRemoteFile({ path: next, text: await sshReadFile(host, next) });
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSshBusy(null);
    }
  };

  const runRemoteCommand = async () => {
    if (!activeHost || !remoteCommand.trim()) return;
    setSshBusy('exec');
    setError(null);
    try {
      setCommandOutput(await sshExec(activeHost, remoteCommand));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
      setCommandOutput(null);
    } finally {
      setSshBusy(null);
    }
  };

  // ── Tunnels ─────────────────────────────────────────────────────────────
  const [tunnels, setTunnels] = useState<TunnelInfo[]>([]);
  const [tunnelHostId, setTunnelHostId] = useState<string | null>(null);
  const [localPort, setLocalPort] = useState('8080');
  const [remoteHost, setRemoteHost] = useState('localhost');
  const [remotePort, setRemotePort] = useState('3000');
  const [tunnelBusy, setTunnelBusy] = useState(false);

  const loadTunnels = useCallback(async () => {
    try { setTunnels(await sshTunnelList()); } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, []);

  useEffect(() => {
    if (tab === 'tunnels') void loadTunnels();
    if (tab === 'tunnels' && !tunnelHostId) setTunnelHostId(hosts[0]?.id ?? null);
  }, [tab, loadTunnels, hosts, tunnelHostId]);

  const startTunnel = async () => {
    const host = hosts.find((h) => h.id === tunnelHostId);
    if (!host) { setError('Choose an SSH host first.'); return; }
    const lp = Number(localPort);
    const rp = Number(remotePort);
    if (!Number.isInteger(lp) || lp < 1 || lp > 65535 || !Number.isInteger(rp) || rp < 1 || rp > 65535) {
      setError('Ports must be between 1 and 65535.');
      return;
    }
    setTunnelBusy(true);
    setError(null);
    try {
      await sshTunnelStart(host, lp, remoteHost.trim() || 'localhost', rp);
      await loadTunnels();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setTunnelBusy(false);
    }
  };

  const stopTunnel = async (id: string) => {
    try {
      await sshTunnelStop(id);
      await loadTunnels();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  };

  // ── Env profiles ────────────────────────────────────────────────────────
  const [profiles, setProfiles] = useState<TaskEnvProfile[]>([]);
  const [editing, setEditing] = useState<TaskEnvProfile | null>(null);
  const [envText, setEnvText] = useState('');

  useEffect(() => {
    if (!root) return;
    setProfiles(loadEnvProfiles(root));
  }, [root]);

  const persistProfiles = (next: TaskEnvProfile[]) => {
    setProfiles(next);
    if (root) saveEnvProfiles(root, next);
  };

  const editProfile = (profile: TaskEnvProfile) => {
    setEditing({ ...profile, env: profile.env.map((e) => ({ ...e })) });
    setEnvText(profile.env.map((e) => `${e.key}=${e.value}`).join('\n'));
  };

  const saveEditing = () => {
    if (!editing) return;
    const env = envText.split(/\r?\n/).map((line) => line.trim()).filter(Boolean).map((line) => {
      const at = line.indexOf('=');
      return at > 0 ? { key: line.slice(0, at).trim(), value: line.slice(at + 1) } : null;
    }).filter((v): v is { key: string; value: string } => !!v);
    const record: TaskEnvProfile = {
      ...editing,
      name: editing.name.trim() || editing.command.trim() || 'Environment profile',
      env,
      subdir: editing.subdir.trim(),
    };
    persistProfiles(profiles.some((p) => p.id === record.id)
      ? profiles.map((p) => p.id === record.id ? record : p)
      : [...profiles, record]);
    setEditing(null);
  };

  const runProfile = (profile: TaskEnvProfile) => {
    if (!profile.command.trim()) return;
    void runTaskInTerminal({
      command: profile.command,
      cwd: profileCwd(profile, root),
      env: envProfileToArray(profile),
      label: profile.name,
      origin: 'task',
    });
  };

  return (
    <div className="haru-devops">
      <header className="haru-devops-header">
        <span className="haru-devops-title">
          <PhosphorIcon icon={CloudServerIcon} size={15} strokeWidth={1.6} color="var(--accent)" />
          DevOps
        </span>
        <span className="haru-devops-repo" title={root}>
          {repo ? `${repo.owner}/${repo.repo}` : root.split(/[\\/]/).pop() || 'no project'}
        </span>
        <span className="haru-devops-spacer" />
        {tab === 'ci' && (
          <button className="haru-devops-icon" onClick={() => void loadCi()} disabled={ciLoading} title="Refresh runs">
            {ciLoading ? <Loader variant="dots" size={3} gap={2} /> : <PhosphorIcon icon={RefreshIcon} size={14} strokeWidth={1.6} />}
          </button>
        )}
        {tab === 'tunnels' && (
          <button className="haru-devops-icon" onClick={() => void loadTunnels()} title="Refresh tunnels">
            <PhosphorIcon icon={RefreshIcon} size={14} strokeWidth={1.6} />
          </button>
        )}
      </header>

      <nav className="haru-devops-tabs" aria-label="DevOps sections">
        {TABS.map((t) => (
          <button
            key={t.id}
            className={`haru-devops-tab${tab === t.id ? ' active' : ''}`}
            onClick={() => { setTab(t.id); setError(null); }}
            aria-pressed={tab === t.id}
          >
            <PhosphorIcon icon={t.icon} size={12} strokeWidth={1.6} color="currentColor" />
            {t.label}
          </button>
        ))}
      </nav>

      {error && (
        <div className="haru-devops-error" role="alert">
          <PhosphorIcon icon={AlertCircleIcon} size={13} strokeWidth={1.6} />
          {error}
        </div>
      )}

      <div className="haru-devops-body">
        {tab === 'ci' && (
          <>
            {!ciLoading && runs.length === 0 && (
              <div className="haru-devops-empty">
                <PhosphorIcon icon={WorkflowSquare01Icon} size={22} strokeWidth={1.3} color="var(--text-dim)" />
                <span>No GitHub Actions runs found for this remote.</span>
                <span className="haru-devops-hint">Set GITHUB_TOKEN for private repositories and rate limits.</span>
              </div>
            )}
            {runs.map((run) => (
              <article key={run.id} className="haru-devops-run">
                <span className="haru-devops-run-dot" data-conclusion={run.conclusion ?? run.status} />
                <div className="haru-devops-run-main">
                  <div className="haru-devops-run-title">{run.name}</div>
                  <div className="haru-devops-run-sub" title={run.displayTitle}>
                    {run.branch || 'unknown branch'} · {run.event} · {shortTime(run.createdAt)}
                  </div>
                </div>
                <span className="haru-devops-run-state" data-conclusion={run.conclusion ?? run.status}>
                  {run.conclusion ?? run.status}
                </span>
                {run.htmlUrl && (
                  <button className="haru-devops-open" onClick={() => void openUrl(run.htmlUrl).catch(() => {})} title="Open run in browser">
                    <PhosphorIcon icon={Link01Icon} size={12} strokeWidth={1.6} />
                  </button>
                )}
              </article>
            ))}
          </>
        )}

        {tab === 'ssh' && (
          <div className="haru-devops-split">
            <aside className="haru-devops-side">
              <div className="haru-devops-section">
                Hosts
                <button className="haru-devops-mini" onClick={() => setHostForm({ id: newHostId(), label: '', host: '', port: 22, user: '' })} title="Add SSH host">
                  <PhosphorIcon icon={Add01Icon} size={12} strokeWidth={1.8} />
                </button>
              </div>
              {hosts.length === 0 && <div className="haru-devops-hint-pad">Add an SSH host to begin.</div>}
              {hosts.map((h) => (
                <div key={h.id} className={`haru-devops-host${h.id === activeHostId ? ' active' : ''}`}>
                  <button className="haru-devops-host-main" onClick={() => { setActiveHostId(h.id); setRemotePath('.'); setEntries([]); setRemoteFile(null); }} title={`${h.user}@${h.host}:${h.port}`}>
                    <PhosphorIcon icon={ServerStack01Icon} size={12} strokeWidth={1.6} />
                    <span>{h.label}</span>
                  </button>
                  <button className="haru-devops-mini" onClick={() => setHostForm(h)} title="Edit host">
                    <PhosphorIcon icon={Settings02Icon} size={11} strokeWidth={1.6} />
                  </button>
                  <button className="haru-devops-mini danger" onClick={() => deleteHost(h.id)} title="Delete host">
                    <PhosphorIcon icon={Delete02Icon} size={11} strokeWidth={1.6} />
                  </button>
                </div>
              ))}

              {hostForm && (
                <div className="haru-devops-host-form">
                  {(['label', 'host', 'user', 'identityFile'] as const).map((key) => (
                    <label key={key} className="haru-devops-field">
                      <span>{key === 'identityFile' ? 'Identity file' : key}</span>
                      <input
                        value={String(hostForm[key] ?? '')}
                        onChange={(e) => setHostForm({ ...hostForm, [key]: e.target.value })}
                        placeholder={key === 'host' ? 'server.example.com' : key === 'identityFile' ? '~/.ssh/id_ed25519' : ''}
                        spellCheck={false}
                      />
                    </label>
                  ))}
                  <label className="haru-devops-field">
                    <span>port</span>
                    <input value={hostForm.port} onChange={(e) => setHostForm({ ...hostForm, port: Number(e.target.value) || 22 })} inputMode="numeric" />
                  </label>
                  <div className="haru-devops-form-actions">
                    <button className="haru-devops-primary" onClick={saveHostForm}>Save</button>
                    <button className="haru-devops-secondary" onClick={() => setHostForm(null)}>Cancel</button>
                  </div>
                </div>
              )}
            </aside>

            <div className="haru-devops-main">
              {!activeHost ? (
                <div className="haru-devops-empty"><PhosphorIcon icon={ServerStack01Icon} size={22} strokeWidth={1.3} color="var(--text-dim)" /><span>Select an SSH host.</span></div>
              ) : (
                <>
                  <div className="haru-devops-toolbar">
                    <button className="haru-devops-primary" onClick={() => openSshTerminal(activeHost)} disabled={sshBusy === `test:${activeHost.id}`}>
                      <PhosphorIcon icon={TerminalIcon} size={12} strokeWidth={1.7} /> Open terminal
                    </button>
                    <button className="haru-devops-secondary" onClick={() => void testHost(activeHost)} disabled={sshBusy === `test:${activeHost.id}`}>
                      {sshBusy === `test:${activeHost.id}` ? <Loader variant="dots" size={3} gap={2} /> : <PhosphorIcon icon={Tick02Icon} size={12} strokeWidth={1.7} />} Test
                    </button>
                    <span className="haru-devops-spacer" />
                    <button className="haru-devops-secondary" onClick={() => void browse(activeHost, remotePath)} disabled={sshBusy === 'browse'}>
                      <PhosphorIcon icon={RefreshIcon} size={12} strokeWidth={1.6} /> Browse
                    </button>
                  </div>

                  <div className="haru-devops-pathbar">
                    <button className="haru-devops-mini" onClick={() => void browse(activeHost, remoteJoin(remotePath, '..'))} title="Parent folder">
                      <PhosphorIcon icon={ArrowLeft01Icon} size={12} strokeWidth={1.6} />
                    </button>
                    <span className="haru-devops-path" title={remotePath}>{activeHost.user}@{activeHost.host}:{remotePath}</span>
                    <span className="haru-devops-pathcount">{entries.length} entries</span>
                  </div>

                  <div className="haru-devops-remote-grid">
                    <div className="haru-devops-remote-list">
                      {entries.map((entry) => (
                        <button key={entry.name} className="haru-devops-entry" onClick={() => void openRemoteEntry(activeHost, entry)}>
                          <PhosphorIcon icon={entry.isDir ? Folder01Icon : File01Icon} size={12} strokeWidth={1.6} color={entry.isDir ? 'var(--warning)' : 'var(--text-dim)'} />
                          <span>{entry.name}</span>
                        </button>
                      ))}
                      {entries.length === 0 && !sshBusy && <div className="haru-devops-hint-pad">Click Browse to list the remote directory.</div>}
                    </div>
                    {remoteFile && (
                      <div className="haru-devops-file">
                        <div className="haru-devops-file-head" title={remoteFile.path}>
                          <span>{remoteFile.path.split('/').pop()}</span>
                          <button
                            className="haru-devops-secondary"
                            onClick={() => {
                              if (!activeHost) return;
                              setSshBusy('write');
                              void sshWriteFile(activeHost, remoteFile.path, remoteFile.text)
                                .then(() => useStore.getState().addNotification(`Saved ${remoteFile.path}`, 'success'))
                                .catch((e) => setError(e instanceof Error ? e.message : String(e)))
                                .finally(() => setSshBusy(null));
                            }}
                            disabled={sshBusy === 'write'}
                          >
                            {sshBusy === 'write' ? <Loader variant="dots" size={3} gap={2} /> : null} Save
                          </button>
                        </div>
                        <textarea
                          className="haru-devops-file-body"
                          value={remoteFile.text}
                          onChange={(e) => setRemoteFile({ ...remoteFile, text: e.target.value })}
                          spellCheck={false}
                        />
                      </div>
                    )}
                  </div>

                  <div className="haru-devops-exec">
                    <span className="haru-devops-section">Remote command</span>
                    <div className="haru-devops-exec-row">
                      <input
                        value={remoteCommand}
                        onChange={(e) => setRemoteCommand(e.target.value)}
                        placeholder="uname -a"
                        spellCheck={false}
                        onKeyDown={(e) => { if (e.key === 'Enter') void runRemoteCommand(); }}
                      />
                      <button className="haru-devops-primary" onClick={() => void runRemoteCommand()} disabled={sshBusy === 'exec' || !remoteCommand.trim()}>
                        <PhosphorIcon icon={PlayIcon} size={12} strokeWidth={1.8} /> Run
                      </button>
                    </div>
                    {commandOutput !== null && <pre className="haru-devops-file-body">{commandOutput || '(no output)'}</pre>}
                  </div>
                </>
              )}
            </div>
          </div>
        )}

        {tab === 'tunnels' && (
          <div className="haru-devops-split">
            <aside className="haru-devops-side">
              <div className="haru-devops-section">New tunnel</div>
              <label className="haru-devops-field">
                <span>SSH host</span>
                <select value={tunnelHostId ?? ''} onChange={(e) => setTunnelHostId(e.target.value || null)}>
                  <option value="">Choose…</option>
                  {hosts.map((h) => <option key={h.id} value={h.id}>{h.label}</option>)}
                </select>
              </label>
              <label className="haru-devops-field"><span>Local port</span><input value={localPort} onChange={(e) => setLocalPort(e.target.value)} inputMode="numeric" /></label>
              <label className="haru-devops-field"><span>Remote host</span><input value={remoteHost} onChange={(e) => setRemoteHost(e.target.value)} spellCheck={false} /></label>
              <label className="haru-devops-field"><span>Remote port</span><input value={remotePort} onChange={(e) => setRemotePort(e.target.value)} inputMode="numeric" /></label>
              <div className="haru-devops-form-actions">
                <button className="haru-devops-primary" onClick={() => void startTunnel()} disabled={tunnelBusy}>
                  {tunnelBusy ? <Loader variant="dots" size={3} gap={2} /> : <PhosphorIcon icon={Add01Icon} size={12} strokeWidth={1.8} />} Start
                </button>
              </div>
            </aside>
            <div className="haru-devops-main">
              <div className="haru-devops-section">Active tunnels</div>
              {tunnels.length === 0 && <div className="haru-devops-empty"><PhosphorIcon icon={Link01Icon} size={22} strokeWidth={1.3} color="var(--text-dim)" /><span>No active tunnels.</span></div>}
              {tunnels.map((t) => (
                <div key={t.id} className="haru-devops-run">
                  <PhosphorIcon icon={Link01Icon} size={13} strokeWidth={1.6} color="var(--success)" />
                  <div className="haru-devops-run-main">
                    <div className="haru-devops-run-title">localhost:{t.localPort} → {t.remoteHost}:{t.remotePort}</div>
                    <div className="haru-devops-run-sub">pid {t.pid}</div>
                  </div>
                  <button className="haru-devops-secondary" onClick={() => void stopTunnel(t.id)}>Stop</button>
                </div>
              ))}
            </div>
          </div>
        )}

        {tab === 'env' && (
          <div className="haru-devops-split">
            <aside className="haru-devops-side">
              <div className="haru-devops-section">
                Profiles
                <button className="haru-devops-mini" onClick={() => editProfile(blankEnvProfile())} title="Add profile">
                  <PhosphorIcon icon={Add01Icon} size={12} strokeWidth={1.8} />
                </button>
              </div>
              {profiles.length === 0 && <div className="haru-devops-hint-pad">No environment profiles yet.</div>}
              {profiles.map((p) => (
                <div key={p.id} className={`haru-devops-host${editing?.id === p.id ? ' active' : ''}`}>
                  <button className="haru-devops-host-main" onClick={() => editProfile(p)} title={p.command}>
                    <PhosphorIcon icon={Settings02Icon} size={12} strokeWidth={1.6} />
                    <span>{p.name}</span>
                  </button>
                  <button className="haru-devops-mini" onClick={() => runProfile(p)} title="Run profile">
                    <PhosphorIcon icon={PlayIcon} size={11} strokeWidth={1.8} />
                  </button>
                  <button className="haru-devops-mini danger" onClick={() => persistProfiles(profiles.filter((x) => x.id !== p.id))} title="Delete profile">
                    <PhosphorIcon icon={Delete02Icon} size={11} strokeWidth={1.6} />
                  </button>
                </div>
              ))}
            </aside>
            <div className="haru-devops-main">
              {!editing ? (
                <div className="haru-devops-empty"><PhosphorIcon icon={Settings02Icon} size={22} strokeWidth={1.3} color="var(--text-dim)" /><span>Select a profile or add one.</span></div>
              ) : (
                <div className="haru-devops-profile-form">
                  <div className="haru-devops-section">Profile</div>
                  <label className="haru-devops-field"><span>Name</span><input value={editing.name} onChange={(e) => setEditing({ ...editing, name: e.target.value })} /></label>
                  <label className="haru-devops-field"><span>Command</span><input value={editing.command} onChange={(e) => setEditing({ ...editing, command: e.target.value })} placeholder="npm run dev" spellCheck={false} /></label>
                  <label className="haru-devops-field"><span>Subdirectory</span><input value={editing.subdir} onChange={(e) => setEditing({ ...editing, subdir: e.target.value })} placeholder="frontend" spellCheck={false} /></label>
                  <label className="haru-devops-field">
                    <span>Environment</span>
                    <textarea value={envText} onChange={(e) => setEnvText(e.target.value)} rows={4} placeholder={'KEY=VALUE\nNODE_ENV=development'} spellCheck={false} />
                  </label>
                  <div className="haru-devops-form-actions">
                    <button className="haru-devops-primary" onClick={saveEditing}>Save</button>
                    <button className="haru-devops-secondary" onClick={() => setEditing(null)}>Cancel</button>
                    <span className="haru-devops-spacer" />
                    <button className="haru-devops-secondary" onClick={() => runProfile(editing)} disabled={!editing.command.trim()}>
                      <PhosphorIcon icon={PlayIcon} size={12} strokeWidth={1.8} /> Run
                    </button>
                  </div>
                </div>
              )}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
