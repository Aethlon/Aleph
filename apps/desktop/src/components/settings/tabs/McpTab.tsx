import { useState, useEffect, useCallback } from 'react';
import { motion, AnimatePresence } from 'framer-motion';
import { PhosphorIcon } from '../../PhosphorIcon';
import {
  PlugIcon as Plug01Icon,
  PlusIcon as Add01Icon,
  ArrowClockwiseIcon as RefreshIcon,
  RocketIcon as Rocket01Icon,
  TrashIcon as Delete02Icon,
  LinkBreakIcon as Unlink01Icon,
  CaretDownIcon as ArrowDown01Icon,
  BracketsCurlyIcon as BracketsIcon,
  NoteIcon as Note01Icon,
} from '@phosphor-icons/react';
import { listen } from '@tauri-apps/api/event';
import type { UnlistenFn } from '@tauri-apps/api/event';
import { Section, GhostInput, F, easeSnappy, ghostButtonStyle, chipStyle } from '../../../packages/settings/shared';
import { Select } from '../../ui/Select';
import { Loader } from '../../../packages/motion/primitives/Loader';
import './mcp-settings.css';
import { refreshMcpStatus } from '../../../lib/mcpStatus';
import {
  listMcpServerDetails,
  saveMcpServer,
  saveHostedMcpServer,
  testMcpServer,
  removeMcpServer,
  disconnectMcpServer,
  reloadMcpServers,
  listMcpTools,
  MCP_RELOADED_EVENT,
  type McpServerDetail,
  type McpToolDetail,
  type McpReloadedPayload,
} from '../../../lib/api/mcp';

interface McpForm {
  name: string;
  mode: 'http' | 'stdio';
  url: string;
  command: string;
  args: string;
  envRows: string[];
}

const emptyForm: McpForm = { name: '', mode: 'http', url: '', command: '', args: '', envRows: [] };

function statusDot(on: boolean) {
  return {
    width: 8, height: 8, borderRadius: 'var(--radius-circle)', flexShrink: 0,
    background: on ? 'var(--success)' : 'var(--text-faint)',
  };
}

function hoverAccent(e: React.MouseEvent<HTMLButtonElement>) {
  e.currentTarget.style.borderColor = 'var(--accent)';
  e.currentTarget.style.color = 'var(--accent)';
}

function unhoverAccent(e: React.MouseEvent<HTMLButtonElement>) {
  e.currentTarget.style.borderColor = 'var(--border)';
  e.currentTarget.style.color = 'var(--text-main)';
}

function logBlockStyle(tone: 'error' | 'muted'): React.CSSProperties {
  return {
    margin: 0, padding: '8px 10px', borderRadius: '6px', maxHeight: 140, overflow: 'auto',
    background: 'var(--bg-deep)', border: '1px solid var(--border)',
    fontSize: 'var(--font-2xs)', fontFamily: F.mono, whiteSpace: 'pre-wrap', wordBreak: 'break-word',
    color: tone === 'error' ? 'var(--error)' : 'var(--text-muted)',
  };
}

export default function McpTab() {
  const [servers, setServers] = useState<McpServerDetail[]>([]);
  const [tools, setTools] = useState<McpToolDetail[]>([]);
  const [loadingServers, setLoadingServers] = useState(false);
  const [loadingTools, setLoadingTools] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [formOpen, setFormOpen] = useState(false);
  const [form, setForm] = useState<McpForm>(emptyForm);
  const [saving, setSaving] = useState(false);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [expandedTool, setExpandedTool] = useState<string | null>(null);
  const [collapsedGroups, setCollapsedGroups] = useState<Record<string, boolean>>({});
  const [logsOpen, setLogsOpen] = useState<Record<string, boolean>>({});
  const [jsonConfig, setJsonConfig] = useState('');
  const [testResults, setTestResults] = useState<Record<string, { text: string; pending?: boolean }>>({});

  const loadServers = useCallback(async () => {
    setLoadingServers(true);
    setError(null);
    try {
      setServers(await listMcpServerDetails());
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
      setServers([]);
    } finally {
      setLoadingServers(false);
    }
  }, []);

  const loadTools = useCallback(async () => {
    setLoadingTools(true);
    try {
      setTools(await listMcpTools());
    } catch {
      setTools([]);
    } finally {
      setLoadingTools(false);
    }
  }, []);

  const refreshAll = useCallback(async () => {
    await Promise.all([loadServers(), loadTools()]);
  }, [loadServers, loadTools]);

  useEffect(() => {
    refreshAll();
  }, [refreshAll]);

  // `mcp.json` is watched by the backend: saving it reconnects the servers and
  // emits this event, so the tab follows the file without a manual reload.
  useEffect(() => {
    let unlisten: UnlistenFn | null = null;
    void listen<McpReloadedPayload>(MCP_RELOADED_EVENT, async (e) => {
      const payload = e.payload;
      await refreshAll();
      void refreshMcpStatus();
      const failures = Object.values(payload?.errors ?? {});
      setError(payload?.config_error ?? (failures.length ? failures.join('\n') : null));
    })
      .then((fn) => { unlisten = fn; })
      .catch(() => { /* the window may be tearing down */ });
    return () => { unlisten?.(); };
  }, [refreshAll]);

  const handleDisconnect = async (name: string) => {
    setError(null);
    try {
      await disconnectMcpServer(name);
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    }
    await refreshAll();
  };

  const handleRemove = async (name: string) => {
    setError(null);
    try {
      const res = await removeMcpServer(name);
      if (!res.ok) setError(res.error || 'failed to remove server');
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    }
    await refreshAll();
  };

  const handleReloadAll = async () => {
    setError(null);
    try {
      await reloadMcpServers();
    } catch (e: unknown) {
      setError(e instanceof Error ? e.message : String(e));
    }
    await refreshAll();
  };

  const handleSave = async () => {
    if (!form.name.trim() || !(form.mode === 'http' ? form.url.trim() : form.command.trim())) {
      setSaveError(form.mode === 'http' ? 'Enter a name and server URL.' : 'Enter a name and executable command.');
      return;
    }
    setSaving(true);
    setSaveError(null);
    const args = form.args.split(/\r?\n/).filter((arg) => arg.trim());
    const entries: [string, string][] = [];
    for (const row of form.envRows) {
      const trimmed = row.trim();
      if (!trimmed) continue;
      const idx = trimmed.indexOf('=');
      if (idx <= 0) {
        setSaveError('Enter each entry as NAME=value.');
        setSaving(false);
        return;
      }
      entries.push([trimmed.slice(0, idx).trim(), trimmed.slice(idx + 1)]);
    }
    try {
      if (form.mode === 'http') {
        await saveHostedMcpServer(form.name.trim(), form.url.trim(), Object.fromEntries(entries));
      } else {
        await saveMcpServer(form.name.trim(), form.command.trim(), args, Object.fromEntries(entries));
      }
      setFormOpen(false);
      setForm(emptyForm);
      setJsonConfig('');
      await refreshAll();
    } catch (e: unknown) {
      setSaveError(e instanceof Error ? e.message : String(e));
      await refreshAll();
    } finally {
      setSaving(false);
    }
  };

  const importServer = () => {
    try {
      const config = JSON.parse(jsonConfig);
      const entries = Object.entries(config.mcpServers ?? config.mcp_servers ?? config.mcp?.servers ?? {});
      if (entries.length !== 1) throw new Error('Paste a configuration containing one MCP server.');
      const [name, raw] = entries[0];
      const server = raw as { url?: unknown; command?: unknown; args?: unknown; env?: Record<string, unknown>; headers?: Record<string, unknown> };
      if (typeof server?.url === 'string') {
        const headers = Object.entries(server.headers ?? {});
        if (headers.some(([, value]) => typeof value !== 'string')) throw new Error('HTTP headers must be strings.');
        setForm({ ...emptyForm, name, url: server.url, envRows: headers.map(([key, value]) => `${key}=${value}`) });
        setSaveError(null);
        return;
      }
      const command = Array.isArray(server?.command) ? server.command[0] : server?.command;
      if (typeof command !== 'string' || !command.trim()) throw new Error('Enter a server URL or local executable.');
      const args = server.args ?? (Array.isArray(server.command) ? server.command.slice(1) : []);
      const env = Object.entries(server.env ?? {});
      if (!Array.isArray(args) || args.some((arg) => typeof arg !== 'string' || /[\r\n]/.test(arg)) ||
          env.some(([, value]) => typeof value !== 'string')) {
        throw new Error('Arguments and environment values must be strings.');
      }
      setForm({ ...emptyForm, mode: 'stdio', name, command, args: args.join('\n'), envRows: env.map(([key, value]) => `${key}=${value}`) });
      setSaveError(null);
    } catch (cause) {
      setSaveError(cause instanceof SyntaxError ? 'Paste valid MCP JSON.' : String(cause));
    }
  };

  const handleTest = async (name: string) => {
    setTestResults((current) => ({ ...current, [name]: { text: 'Testing connection', pending: true } }));
    try {
      const count = await testMcpServer(name);
      setTestResults((current) => ({ ...current, [name]: { text: `Responded with ${count} ${count === 1 ? 'tool' : 'tools'}` } }));
    } catch (cause) {
      setTestResults((current) => ({ ...current, [name]: { text: String(cause) } }));
    }
    await refreshAll();
  };

  const toolGroups = tools.reduce<Record<string, McpToolDetail[]>>((acc, t) => {
    if (!acc[t.server]) acc[t.server] = [];
    acc[t.server].push(t);
    return acc;
  }, {});

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 32, color: 'var(--text-main)', fontFamily: F.sans }}>
      <Section title="MCP Servers">
        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', marginBottom: 12, gap: 12, flexWrap: 'wrap' }}>
          <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', fontFamily: F.sans, display: 'flex', alignItems: 'center', gap: 8 }}>
            {loadingServers ? <Loader /> : `${servers.length} server${servers.length === 1 ? '' : 's'}`}
          </div>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <button
              onClick={() => setFormOpen((v) => !v)}
              style={ghostButtonStyle()}
              onMouseEnter={hoverAccent}
              onMouseLeave={unhoverAccent}
            >
              <PhosphorIcon icon={Add01Icon} size={14} strokeWidth={1.5} color="currentColor" />
              Add server
            </button>
            <button
              onClick={handleReloadAll}
              disabled={loadingServers}
              style={{ ...ghostButtonStyle(), opacity: loadingServers ? 0.6 : 1 }}
              onMouseEnter={hoverAccent}
              onMouseLeave={unhoverAccent}
            >
              <PhosphorIcon icon={Rocket01Icon} size={14} strokeWidth={1.5} color="currentColor" />
              Reload all
            </button>
          </div>
        </div>

        {error && (
          <div style={{
            padding: '10px 14px', borderRadius: '6px', fontSize: 'var(--font-xs)', marginBottom: 10,
            background: 'color-mix(in srgb, var(--error) 8%, transparent)',
            border: '1px solid color-mix(in srgb, var(--error) 25%, transparent)',
            color: 'var(--error)',
          }}>
            {error}
          </div>
        )}

        <AnimatePresence>
          {formOpen && (
            <motion.div
              initial={{ height: 0, opacity: 0 }}
              animate={{ height: 'auto', opacity: 1 }}
              exit={{ height: 0, opacity: 0 }}
              transition={{ duration: 0.24, ease: [0.16, 1, 0.3, 1] }}
              style={{ overflow: 'hidden', marginBottom: 12 }}
            >
              <div style={{
                display: 'flex', flexDirection: 'column', gap: 16,
                padding: '16px 18px 18px', borderRadius: 10,
                background: 'var(--bg-base)', boxShadow: 'var(--dock-ring)',
              }}>
                <GhostInput label="name" value={form.name} onChange={(v) => setForm((f) => ({ ...f, name: v }))} placeholder="my-server" />
                <div className="haru-mcp-transport">Connection type
                  <Select
                    ariaLabel="Connection type"
                    ariaDescribedBy="haru-mcp-transport-help"
                    value={form.mode}
                    onChange={(value) => {
                      const mode = value === 'stdio' ? 'stdio' : 'http';
                      setForm((current) => ({ ...current, mode, envRows: [] }));
                    }}
                    options={[
                      { value: 'http', label: 'Hosted URL' },
                      { value: 'stdio', label: 'Local command (stdio)' },
                    ]}
                  />
                </div>
                <p className="haru-mcp-transport-help" id="haru-mcp-transport-help">
                  {form.mode === 'http' ? 'Paste the full MCP endpoint URL from your service.' : 'Enter the executable Aleph should launch on this computer.'}
                </p>
                {form.mode === 'http' ? (
                  <GhostInput label="Server URL" value={form.url} onChange={(url) => setForm((current) => ({ ...current, url }))} placeholder="https://example.com/mcp" />
                ) : (
                  <GhostInput label="Executable to launch" value={form.command} onChange={(v) => setForm((f) => ({ ...f, command: v }))} placeholder="npx" />
                )}
                <details>
                  <summary>Import server JSON</summary>
                  <label className="flex flex-col gap-2">MCP server configuration
                    <textarea className="w-full bg-[var(--bg-surface)] font-mono" rows={4}
                      value={jsonConfig} onChange={(event) => setJsonConfig(event.target.value)} />
                  </label>
                  <button type="button" style={ghostButtonStyle()} onClick={importServer}>Fill from JSON</button>
                </details>
                {form.mode === 'stdio' && <label className="flex flex-col gap-2">Arguments, one per line
                  <textarea className="w-full bg-[var(--bg-surface)] font-mono" rows={3}
                    value={form.args} onChange={(event) => setForm((current) => ({ ...current, args: event.target.value }))} />
                </label>}
                <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
                  <label style={{
                    fontSize: 'var(--font-3xs)', fontFamily: F.mono, fontWeight: 400,
                    color: 'var(--text-dim)', textTransform: 'uppercase' as const, letterSpacing: '0.1em',
                  }}>{form.mode === 'http' ? 'Request headers (optional)' : 'Environment variables (optional)'}</label>
                  <p style={{ color: 'var(--text-muted)', fontSize: 'var(--font-xs)' }}>
                    For credentials, enter <code>{form.mode === 'http' ? 'Authorization=Bearer ${env:MCP_TOKEN}' : 'API_KEY=${env:MY_API_KEY}'}</code> and set the variable before launching Aleph.
                    The reference is saved to <code>~/.haru/mcp.json</code>.
                  </p>
                  {form.envRows.map((row, i) => (
                    <div key={i} style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                      <input
                        value={row}
                        aria-label={`${form.mode === 'http' ? 'Request header' : 'Environment variable'} ${i + 1}`}
                        onChange={(e) => setForm((f) => ({ ...f, envRows: f.envRows.map((r, j) => (j === i ? e.target.value : r)) }))}
                        placeholder="KEY=VALUE"
                        style={{
                          flex: 1, background: 'var(--bg-deep)', border: '1px solid var(--border)',
                          borderRadius: 'var(--radius-input)', color: 'var(--text-main)', fontSize: 'var(--font-xs)', fontFamily: F.mono,
                          padding: '7px 10px', outline: 'none',
                        }}
                      />
                      <button
                        onClick={() => setForm((f) => ({ ...f, envRows: f.envRows.filter((_, j) => j !== i) }))}
                        aria-label="Remove variable"
                        style={{
                          background: 'none', border: 'none', cursor: 'pointer', padding: 6,
                          color: 'var(--text-dim)', display: 'flex', alignItems: 'center',
                        }}
                      >
                        <PhosphorIcon icon={Delete02Icon} size={14} strokeWidth={1.5} color="currentColor" />
                      </button>
                    </div>
                  ))}
                  <button
                    onClick={() => setForm((f) => ({ ...f, envRows: [...f.envRows, ''] }))}
                    style={{
                      alignSelf: 'flex-start', display: 'flex', alignItems: 'center', gap: 6,
                      background: 'none', border: 'none', cursor: 'pointer', padding: 0,
                      color: 'var(--text-muted)', fontSize: 'var(--font-xs)', fontFamily: F.sans,
                    }}
                  >
                    <PhosphorIcon icon={Add01Icon} size={13} strokeWidth={1.5} color="currentColor" />
                    Add variable
                  </button>
                </div>

                {saveError && (
                  <div style={{
                    padding: '8px 12px', borderRadius: '6px', fontSize: 'var(--font-xs)',
                    background: 'color-mix(in srgb, var(--error) 8%, transparent)',
                    border: '1px solid color-mix(in srgb, var(--error) 25%, transparent)',
                    color: 'var(--error)',
                  }}>
                    {saveError}
                  </div>
                )}

                <div style={{ display: 'flex', alignItems: 'center', gap: 8, justifyContent: 'flex-end' }}>
                  <button
                    onClick={() => { setFormOpen(false); setForm(emptyForm); setSaveError(null); }}
                    style={{ ...ghostButtonStyle(), border: 'none', background: 'none', color: 'var(--text-dim)' }}
                  >
                    Cancel
                  </button>
                  <motion.button
                    onClick={handleSave}
                    disabled={saving}
                    whileHover={{ scale: saving ? 1 : 1.015 }}
                    whileTap={{ scale: saving ? 1 : 0.985 }}
                    transition={easeSnappy}
                    style={{
                      padding: '8px 20px', borderRadius: 'var(--radius-input)', border: 'none',
                      background: 'var(--text-main)', color: 'var(--bg-base)',
                      fontSize: 'var(--font-xs)', fontFamily: F.sans, fontWeight: 400,
                      cursor: saving ? 'default' : 'pointer', opacity: saving ? 0.6 : 1,
                      display: 'flex', alignItems: 'center', gap: 6,
                    }}
                  >
                    {saving ? <Loader /> : 'Save server'}
                  </motion.button>
                </div>
              </div>
            </motion.div>
          )}
        </AnimatePresence>

        {!loadingServers && servers.length === 0 && !error && (
          <div style={{
            display: 'flex', flexDirection: 'column', alignItems: 'flex-start', gap: 14,
            padding: '24px 20px', borderRadius: 10,
            background: 'var(--bg-base)', boxShadow: 'var(--dock-ring)',
          }}>
            <PhosphorIcon icon={Plug01Icon} size={20} strokeWidth={1.5} color="var(--text-dim)" />
            <span style={{ fontSize: 'var(--font-sm)', color: 'var(--text-muted)', fontFamily: F.sans }}>
              No MCP servers configured. Add one to give agents external tools during sessions.
            </span>
            <button
              onClick={() => setFormOpen(true)}
              style={ghostButtonStyle()}
              onMouseEnter={hoverAccent}
              onMouseLeave={unhoverAccent}
            >
              <PhosphorIcon icon={Add01Icon} size={14} strokeWidth={1.5} color="currentColor" />
              Add server
            </button>
          </div>
        )}

        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          {servers.map((s) => {
            const logs = s.logs ?? [];
            const showLogs = logs.length > 0;
            return (
            <div key={s.name} style={{
              display: 'flex', flexDirection: 'column', gap: 8,
              padding: '12px 14px', borderRadius: 10,
              background: 'var(--bg-base)', boxShadow: 'var(--dock-ring)',
            }}>
              <div style={{ display: 'flex', alignItems: 'center', flexWrap: 'wrap', gap: 12 }}>
              <span style={statusDot(s.connected)} />
              <div style={{ flex: 1, minWidth: 0 }}>
                <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                  <span style={{ fontSize: 'var(--font-sm)', fontWeight: 500, color: 'var(--text-main)', fontFamily: F.mono }}>{s.name}</span>
                  <span style={chipStyle('var(--bg-active)', 'var(--text-muted)')}>{s.tool_count} tools</span>
                </div>
                <div style={{
                  fontSize: 'var(--font-xs)', color: 'var(--text-muted)', fontFamily: F.mono, marginTop: 2,
                  overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap',
                }}>
                  {s.connected ? 'Connected' : 'Disconnected'} · {s.url ?? (s.command || 'Local process')}
                </div>
              </div>
              <button type="button" style={ghostButtonStyle()} disabled={testResults[s.name]?.pending}
                onClick={() => void handleTest(s.name)}>
                {testResults[s.name]?.pending && <Loader />} Test connection
              </button>
              {testResults[s.name] && <span role="status" style={{ fontSize: 'var(--font-xs)' }}>{testResults[s.name].text}</span>}
              {showLogs && (
                <button
                  onClick={() => setLogsOpen((c) => ({ ...c, [s.name]: !c[s.name] }))}
                  style={{ ...ghostButtonStyle(), border: 'none', background: 'none', color: 'var(--text-dim)', padding: '6px 10px' }}
                  onMouseEnter={(e) => { e.currentTarget.style.color = 'var(--text-muted)'; }}
                  onMouseLeave={(e) => { e.currentTarget.style.color = 'var(--text-dim)'; }}
                >
                  <PhosphorIcon icon={Note01Icon} size={13} strokeWidth={1.5} color="currentColor" />
                  {logsOpen[s.name] ? 'Hide logs' : 'Logs'}
                </button>
              )}
              {s.connected && (
                <button
                  onClick={() => handleDisconnect(s.name)}
                  style={{ ...ghostButtonStyle(), border: 'none', background: 'none', color: 'var(--text-dim)', padding: '6px 10px' }}
                  onMouseEnter={(e) => { e.currentTarget.style.color = 'var(--text-muted)'; }}
                  onMouseLeave={(e) => { e.currentTarget.style.color = 'var(--text-dim)'; }}
                >
                  <PhosphorIcon icon={Unlink01Icon} size={13} strokeWidth={1.5} color="currentColor" />
                  Disconnect
                </button>
              )}
              <button
                onClick={() => handleRemove(s.name)}
                style={{ ...ghostButtonStyle(), border: 'none', background: 'none', color: 'var(--text-dim)', padding: '6px 10px' }}
                onMouseEnter={(e) => { e.currentTarget.style.color = 'var(--error)'; }}
                onMouseLeave={(e) => { e.currentTarget.style.color = 'var(--text-dim)'; }}
              >
                <PhosphorIcon icon={Delete02Icon} size={13} strokeWidth={1.5} color="currentColor" />
                Remove
              </button>
              </div>
              {!s.connected && s.error && <pre style={logBlockStyle('error')}>{s.error}</pre>}
              {showLogs && logsOpen[s.name] && <pre style={logBlockStyle('muted')}>{logs.join('\n')}</pre>}
            </div>
            );
          })}
        </div>
      </Section>

      <Section title="MCP Tools">
        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', marginBottom: 12, gap: 12 }}>
          <div style={{ fontSize: 'var(--font-xs)', color: 'var(--text-muted)', fontFamily: F.sans, display: 'flex', alignItems: 'center', gap: 8 }}>
            {loadingTools ? <Loader /> : `${tools.length} tool${tools.length === 1 ? '' : 's'} from ${Object.keys(toolGroups).length} connected server${Object.keys(toolGroups).length === 1 ? '' : 's'}`}
          </div>
          <button
            onClick={loadTools}
            disabled={loadingTools}
            style={{ ...ghostButtonStyle(), opacity: loadingTools ? 0.6 : 1 }}
            onMouseEnter={hoverAccent}
            onMouseLeave={unhoverAccent}
          >
            <PhosphorIcon icon={RefreshIcon} size={14} strokeWidth={1.5} color="currentColor" />
            Refresh
          </button>
        </div>

        {!loadingTools && tools.length === 0 && (
          <div style={{ color: 'var(--text-muted)', fontSize: 'var(--font-sm)', fontFamily: F.sans }}>
            No tools discovered yet. Connect an MCP server to see its tools here.
          </div>
        )}

        <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
          {Object.keys(toolGroups).map((server) => {
            const collapsed = collapsedGroups[server];
            return (
              <div key={server} style={{
                borderRadius: 10, background: 'var(--bg-base)',
                boxShadow: 'var(--dock-ring)', overflow: 'hidden',
              }}>
                <button
                  onClick={() => setCollapsedGroups((c) => ({ ...c, [server]: !c[server] }))}
                  style={{
                    width: '100%', display: 'flex', alignItems: 'center', gap: 10,
                    padding: '10px 14px', border: 'none', background: 'transparent',
                    cursor: 'pointer', textAlign: 'left',
                  }}
                >
                  <PhosphorIcon icon={BracketsIcon} size={14} strokeWidth={1.5} color="var(--accent)" />
                  <span style={{ flex: 1, fontSize: 'var(--font-sm)', fontWeight: 600, color: 'var(--text-main)', fontFamily: F.mono }}>{server}</span>
                  <span style={{ fontSize: 'var(--font-3xs)', fontFamily: F.mono, color: 'var(--text-dim)' }}>{toolGroups[server].length}</span>
                  <PhosphorIcon
                    icon={ArrowDown01Icon}
                    size={12}
                    strokeWidth={1.5}
                    color="var(--text-dim)"
                    style={collapsed ? { transition: 'transform 0.2s' } : { transform: 'rotate(180deg)', transition: 'transform 0.2s' }}
                  />
                </button>

                <AnimatePresence>
                  {!collapsed && (
                    <motion.div
                      initial={{ height: 0, opacity: 0 }}
                      animate={{ height: 'auto', opacity: 1 }}
                      exit={{ height: 0, opacity: 0 }}
                      transition={{ duration: 0.2, ease: [0.16, 1, 0.3, 1] }}
                    >
                      <div style={{ padding: '0 10px 10px', display: 'flex', flexDirection: 'column', gap: 4 }}>
                        {toolGroups[server].map((t) => {
                          const key = `${t.server}::${t.name}`;
                          const open = expandedTool === key;
                          return (
                            <div key={key}>
                              <button
                                onClick={() => setExpandedTool(open ? null : key)}
                                style={{
                                  width: '100%', display: 'flex', alignItems: 'center', gap: 10,
                                  padding: '7px 10px', border: 'none', background: 'transparent',
                                  borderRadius: '6px', cursor: 'pointer', textAlign: 'left',
                                  transition: 'background 0.15s',
                                }}
                                onMouseEnter={(e) => { e.currentTarget.style.background = 'var(--overlay-hover)'; }}
                                onMouseLeave={(e) => { e.currentTarget.style.background = 'transparent'; }}
                              >
                                <span style={{ fontSize: 'var(--font-xs)', color: 'var(--text-main)', fontFamily: F.mono }}>{t.name}</span>
                                <span style={{
                                  flex: 1, fontSize: 'var(--font-xs)', color: 'var(--text-dim)', minWidth: 0,
                                  overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap',
                                }}>
                                  {t.description || 'no description'}
                                </span>
                                <PhosphorIcon
                                  icon={ArrowDown01Icon}
                                  size={11}
                                  strokeWidth={1.5}
                                  color="var(--text-faint)"
                                  style={open ? { transform: 'rotate(180deg)', transition: 'transform 0.2s' } : { transition: 'transform 0.2s' }}
                                />
                              </button>
                              <AnimatePresence>
                                {open && (
                                  <motion.div
                                    initial={{ height: 0, opacity: 0 }}
                                    animate={{ height: 'auto', opacity: 1 }}
                                    exit={{ height: 0, opacity: 0 }}
                                    transition={{ duration: 0.18, ease: [0.16, 1, 0.3, 1] }}
                                    style={{ overflow: 'hidden' }}
                                  >
                                    <pre style={{
                                      margin: '2px 4px 8px', padding: 10, borderRadius: 'var(--radius-input)',
                                      background: 'var(--bg-deep)', border: '1px solid var(--border)',
                                      fontSize: 'var(--font-2xs)', fontFamily: F.mono, color: 'var(--text-muted)',
                                      whiteSpace: 'pre-wrap', wordBreak: 'break-word', maxHeight: 280, overflow: 'auto',
                                    }}>
                                      {JSON.stringify(t.input_schema ?? null, null, 2)}
                                    </pre>
                                  </motion.div>
                                )}
                              </AnimatePresence>
                            </div>
                          );
                        })}
                      </div>
                    </motion.div>
                  )}
                </AnimatePresence>
              </div>
            );
          })}
        </div>

        <div style={{ marginTop: 14, fontSize: 'var(--font-xs)', color: 'var(--text-dim)', fontFamily: F.sans }}>
          MCP tools become available to agents as{' '}
          <span style={{ fontFamily: F.mono, color: 'var(--text-muted)' }}>{'mcp__<server>__<tool>'}</span> during sessions.
        </div>
      </Section>
    </div>
  );
}
