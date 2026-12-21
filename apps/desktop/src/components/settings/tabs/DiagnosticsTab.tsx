import { useEffect, useState, type CSSProperties, type MouseEvent, type ReactNode } from 'react';
import { Section, F, errorText as errText } from '../../../packages/settings/shared';
import { useStore } from '../../../store';
import { useHaruStore } from '../../../store/haruStore';
import { useLspStore } from '../../../lib/lsp/lspStore';
import {
  getRecentLogs,
  clearFrontendErrors,
  getLogFilePath,
  type LogPathInfo,
} from '../../../lib/api/logging';
import {
  getRecentFrontendErrors,
  clearRecentFrontendErrors,
} from '../../../lib/crashRecovery';

const SECRET_PATTERNS: RegExp[] = [
  /sk-[A-Za-z0-9]{16,}/g,
  /ghp_[A-Za-z0-9]{16,}/g,
  /AKIA[0-9A-Z]{16}/g,
  /Bearer\s+[A-Za-z0-9\-._~+/]+=*/g,
];

function sanitizeSecrets(line: string): string {
  let out = line;
  for (const re of SECRET_PATTERNS) out = out.replace(re, '[REDACTED]');
  return out;
}

type UAData = Navigator & {
  userAgentData?: { platform?: string; brands?: { brand: string; version: string }[] };
};

function platformShort(): string {
  try {
    const uad = (navigator as UAData).userAgentData;
    if (uad?.platform) {
      const chromium = uad.brands?.find((b) => /chromium/i.test(b.brand))?.version ?? '';
      return chromium ? `${uad.platform} · Chromium ${chromium}` : uad.platform;
    }
  } catch { /* ignore */ }
  const ua = navigator.userAgent;
  const os = /Windows/.test(ua) ? 'Windows'
    : /Macintosh|Mac OS/.test(ua) ? 'macOS'
    : /Linux/.test(ua) ? 'Linux'
    : 'Unknown OS';
  const browserMatch = ua.match(/(?:Edg|Chrome|Firefox)\/(\d+)/);
  const browser = /Edg\//.test(ua) ? 'Edge' : /Chrome\//.test(ua) ? 'Chromium' : /Firefox\//.test(ua) ? 'Firefox' : /Safari\//.test(ua) ? 'WebKit' : 'WebView';
  return browserMatch ? `${os} · ${browser} ${browserMatch[1]}` : `${os} · ${browser}`;
}

function formatUptime(ms: number): string {
  const total = Math.floor(ms / 1000);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  return `${h}h ${String(m).padStart(2, '0')}m ${String(s).padStart(2, '0')}s`;
}

function basename(p?: string | null): string {
  if (!p) return '(no project)';
  return p.replace(/[\\/]+$/, '').split(/[\\/]/).pop() || p;
}

const btnStyle: CSSProperties = {
  padding: '7px 14px',
  borderRadius: '6px',
  border: '1px solid var(--border)',
  background: 'var(--bg-card)',
  color: 'var(--text-main)',
  fontSize: 'var(--font-xs)',
  fontFamily: F.sans,
  fontWeight: 500,
  cursor: 'pointer',
  transition: 'all 0.15s ease',
  boxShadow: 'var(--dock-ring)',
};

const btnPrimaryStyle: CSSProperties = {
  ...btnStyle,
  background: 'var(--accent)',
  borderColor: 'var(--accent)',
  color: 'var(--bg-base)',
};

function hoverAccent(e: MouseEvent<HTMLButtonElement>) {
  e.currentTarget.style.borderColor = 'var(--accent)';
}
function unhoverAccent(e: MouseEvent<HTMLButtonElement>) {
  e.currentTarget.style.borderColor = 'var(--border)';
}

function Row({ label, value }: { label: string; value: ReactNode }) {
  return (
    <div style={{
      display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 12,
      padding: '9px 12px', borderRadius: 'var(--radius-input)',
      background: 'var(--bg-base)', boxShadow: 'var(--dock-ring)',
    }}>
      <span style={{ fontSize: 'var(--font-xs)', fontFamily: F.sans, color: 'var(--text-muted)' }}>{label}</span>
      <span style={{ fontSize: 'var(--font-xs)', fontFamily: 'var(--font-mono)', color: 'var(--text-main)' }}>{value}</span>
    </div>
  );
}

export default function DiagnosticsTab() {
  const addNotification = useStore((s) => s.addNotification);
  const currentProject = useHaruStore((s) => s.currentProject);

  const [appVersion, setAppVersion] = useState('…');
  const [uptimeMs, setUptimeMs] = useState(() => performance.now());
  const [backendLines, setBackendLines] = useState<string[]>([]);
  const [feSnapshot, setFeSnapshot] = useState(() => getRecentFrontendErrors().slice());
  const [logPath, setLogPath] = useState<LogPathInfo | null>(null);
  const [tailLoading, setTailLoading] = useState(false);

  useEffect(() => {
    import('@tauri-apps/api/app').then((m) => m.getVersion()).then(setAppVersion).catch(() => setAppVersion('unknown'));
    getLogFilePath()
      .then(setLogPath)
      .catch((e) => addNotification(`Could not resolve the log file path — ${errText(e)}`, 'error'));
  }, [addNotification]);

  useEffect(() => {
    const t = setInterval(() => setUptimeMs(performance.now()), 1000);
    return () => clearInterval(t);
  }, []);

  useEffect(() => {
    const t = setInterval(() => setFeSnapshot(getRecentFrontendErrors().slice()), 1500);
    return () => clearInterval(t);
  }, []);

  const refreshTail = () => {
    setTailLoading(true);
    getRecentLogs(80)
      .then(setBackendLines)
      .catch(() => setBackendLines(['<failed to read today\'s log file>']))
      .finally(() => setTailLoading(false));
  };

  useEffect(() => { refreshTail(); }, []);

  const feErrorCount = feSnapshot.length;
  const feErrors = feSnapshot.slice(-50).reverse();
  const tail = backendLines.slice(-80);

  const clearFeErrors = () => {
    clearRecentFrontendErrors();
    setFeSnapshot([]);
    clearFrontendErrors()
      .then(() => addNotification('Frontend error logs cleared', 'success'))
      .catch((e) => addNotification(`Could not clear the backend error log — ${errText(e)}`, 'error'));
  };

  const openLogsFolder = async () => {
    try {
      const info = await getLogFilePath();
      const opener = await import('@tauri-apps/plugin-opener');
      try {
        await opener.revealItemInDir(info.file);
      } catch {
        await opener.revealItemInDir(info.dir);
      }
    } catch (e) {
      addNotification(`Could not open logs folder: ${String(e)}`, 'error');
    }
  };

  const buildDiagnosticBundle = async (): Promise<string> => {
    const haru = useHaruStore.getState();
    const lsp = useLspStore.getState();
    const ring = getRecentFrontendErrors();
    let backendTail: string[] = [];
    try {
      backendTail = (await getRecentLogs(30)).slice(-30);
    } catch { /* ignore */ }

    const lines: string[] = [
      '# Aleph Diagnostic Bundle',
      '',
      `- App version: v${appVersion}`,
      `- Platform: ${platformShort()}`,
      `- Uptime: ${formatUptime(performance.now())}`,
      `- Project: ${basename(haru.currentProject?.path)}`,
      `- Indexing status: ${haru.indexingStatus}`,
      `- LSP servers: ${
        lsp.serverStatuses.size
          ? Array.from(lsp.serverStatuses.values()).map((st) => `${st.extension}(${st.running ? 'running' : st.status})`).join(', ')
          : 'none started'
      }`,
      `- Frontend errors captured: ${ring.length}`,
      '',
      '## Recent frontend errors (last 15)',
      ...(ring.slice(-15).reverse().map(
        (e, i) => `${i + 1}. [${e.kind}] ${sanitizeSecrets(e.message)} @ ${e.url ?? '?'}:${e.line ?? 0}`
      )),
      '',
      '## Backend log tail (last 30 lines)',
      ...backendTail.map((l) => sanitizeSecrets(l)),
    ];
    return lines.join('\n');
  };

  const copyBundle = async () => {
    try {
      const bundle = await buildDiagnosticBundle();
      await navigator.clipboard.writeText(bundle);
      addNotification('Diagnostic bundle copied to clipboard', 'success');
    } catch (e) {
      addNotification(`Failed to copy diagnostic bundle: ${String(e)}`, 'error');
    }
  };

  return (
    <div style={{ color: 'var(--text-main)', fontFamily: 'var(--font-sans)' }}>
      <Section title="Runtime">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 6, maxWidth: 640 }}>
          <Row label="App version" value={`v${appVersion}`} />
          <Row label="Platform" value={platformShort()} />
          <Row label="Session uptime" value={formatUptime(uptimeMs)} />
          <Row label="Current project" value={basename(currentProject?.path)} />
        </div>
      </Section>

      <Section title="Frontend Errors">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10, maxWidth: 640 }}>
          <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}>
            <span style={{ fontSize: 'var(--font-2xs)', fontFamily: F.mono, color: 'var(--text-dim)', letterSpacing: '0.05em' }}>
              last {Math.min(feErrors.length, 50)} of {feErrorCount} captured this session
            </span>
            <button onClick={clearFeErrors} style={btnStyle}
              onMouseEnter={hoverAccent} onMouseLeave={unhoverAccent}>
              Clear
            </button>
          </div>
          {feErrors.length === 0 ? (
            <div style={{
              padding: '14px 12px', borderRadius: 'var(--radius-input)',
              background: 'var(--bg-base)', boxShadow: 'var(--dock-ring)',
              fontSize: 'var(--font-xs)', fontFamily: F.sans, color: 'var(--text-dim)',
            }}>
              No frontend errors captured this session.
            </div>
          ) : (
            <div style={{
              maxHeight: 240, overflowY: 'auto', display: 'flex', flexDirection: 'column', gap: 4,
              scrollbarWidth: 'thin', scrollbarColor: 'var(--border) transparent',
            }}>
              {feErrors.map((e, i) => (
                <div key={`${i}-${e.message.slice(0, 40)}`} style={{
                  display: 'flex', alignItems: 'flex-start', gap: 8,
                  padding: '7px 10px', borderRadius: '6px',
                  background: 'var(--bg-base)', boxShadow: 'var(--dock-ring)',
                }}>
                  <span aria-hidden style={{
                    flexShrink: 0, width: 7, height: 7, borderRadius: 4, marginTop: 4,
                    background: e.kind === 'unhandledrejection'
                      ? 'var(--warning)'
                      : 'var(--error)',
                  }} />
                  <span style={{
                    flex: 1, minWidth: 0,
                    fontSize: 'var(--font-xs)', fontFamily: F.sans, color: 'var(--text-main)',
                    overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap',
                  }} title={e.message}>{e.message}</span>
                  <span style={{
                    flexShrink: 0, fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono)', color: 'var(--text-dim)',
                    overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', maxWidth: 180,
                  }}>{(e.url ?? '').split('/').pop()}:{e.line ?? 0}</span>
                </div>
              ))}
            </div>
          )}
        </div>
      </Section>

      <Section title="Backend Log Tail">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 10, maxWidth: 640 }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <button onClick={refreshTail} style={btnStyle} disabled={tailLoading}
              onMouseEnter={hoverAccent} onMouseLeave={unhoverAccent}>
              {tailLoading ? 'Refreshing…' : 'Refresh'}
            </button>
            <button onClick={openLogsFolder} disabled={!logPath} style={{
              ...btnStyle,
              cursor: logPath ? 'pointer' : 'not-allowed',
              opacity: logPath ? 1 : 0.5,
            }}
              title={logPath ? 'Reveal the log directory' : 'No log file resolved yet'}
              onMouseEnter={hoverAccent} onMouseLeave={unhoverAccent}>
              Open logs folder
            </button>
            <span style={{ fontSize: 'var(--font-2xs)', fontFamily: 'var(--font-mono)', color: 'var(--text-dim)' }}>
              {logPath?.file ?? '~/.haru/logs/'}
            </span>
          </div>
          <div style={{
            maxHeight: 280, overflowY: 'auto',
            background: 'var(--bg-deep)', border: '1px solid var(--border)', borderRadius: 'var(--radius-input)',
            padding: '10px 12px',
            fontFamily: 'var(--font-mono)', fontSize: 'var(--font-2xs)', lineHeight: 1.55,
            color: 'var(--text-muted)', whiteSpace: 'pre-wrap', wordBreak: 'break-word',
            scrollbarWidth: 'thin', scrollbarColor: 'var(--border) transparent',
          }}>
            {tail.length === 0
              ? <span style={{ color: 'var(--text-dim)' }}>No log output yet.</span>
              : tail.map((l, i) => <div key={i}>{sanitizeSecrets(l)}</div>)}
          </div>
        </div>
      </Section>

      <Section title="Diagnostic Bundle">
        <div style={{ display: 'flex', flexDirection: 'column', gap: 8, maxWidth: 640 }}>
          <span style={{ fontSize: 'var(--font-xs)', fontFamily: F.sans, fontWeight: 300, color: 'var(--text-muted)', lineHeight: 1.6 }}>
            Copies a markdown snapshot to your clipboard: runtime info, LSP/indexing state, the last 15
            frontend errors and last 30 backend log lines. Anything resembling an API key or bearer
            token is redacted before copying.
          </span>
          <div>
            <button onClick={copyBundle} style={btnPrimaryStyle}>
              Copy diagnostic bundle
            </button>
          </div>
        </div>
      </Section>
    </div>
  );
}
