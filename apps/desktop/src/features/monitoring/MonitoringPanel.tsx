// Resource monitor - the UI consumer for the backend's existing metrics stream.
//
// `sys-metrics` is emitted once a second by the Rust process and `resource-alert`
// is raised by the limiter when memory pressure crosses a threshold. Both were
// previously declared in the frontend event map with no listener; this panel is
// that listener.
import { useCallback, useEffect, useState } from 'react';
import { listen } from '@tauri-apps/api/event';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  WarningCircleIcon as AlertCircleIcon,
  CpuIcon,
  DatabaseIcon as Database02Icon,
  ArrowClockwiseIcon as RefreshIcon,
  StackIcon as ServerStack01Icon,
} from '@phosphor-icons/react';
import { getResourceSummary, type ResourceSummary } from '../../lib/api/system';
import { SYSTEM } from '../../lib/agent/stream/event-names';
import type { SystemMetrics } from '../../store/types';
import { Loader } from '../../packages/motion';
import './monitoring.css';

interface ResourceAlert {
  level: 'warning' | 'critical' | string;
  message: string;
  free_memory_mb?: number;
  memory_usage_pct?: number;
}

function pct(part: number, whole: number): number {
  return whole > 0 ? Math.min(100, Math.max(0, Math.round((part / whole) * 100))) : 0;
}

export default function MonitoringPanel() {
  const [metrics, setMetrics] = useState<SystemMetrics | null>(null);
  const [summary, setSummary] = useState<ResourceSummary | null>(null);
  const [alerts, setAlerts] = useState<ResourceAlert[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      setSummary(await getResourceSummary());
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  useEffect(() => {
    let disposed = false;
    const subs: Array<() => void> = [];
    void listen<SystemMetrics>(SYSTEM.METRICS, (event) => {
      if (!disposed) setMetrics(event.payload);
    }).then((un) => { if (disposed) un(); else subs.push(un); }).catch(() => {});
    void listen<ResourceAlert>(SYSTEM.RESOURCE_ALERT, (event) => {
      if (disposed) return;
      setAlerts((prev) => [event.payload, ...prev].slice(0, 5));
    }).then((un) => { if (disposed) un(); else subs.push(un); }).catch(() => {});
    return () => {
      disposed = true;
      for (const un of subs) un();
    };
  }, []);

  const memoryPct = metrics ? pct(metrics.memory, metrics.totalMemory) : 0;
  const cpuPct = metrics ? Math.round(metrics.cpu) : 0;

  return (
    <div className="haru-monitor">
      <header className="haru-monitor-header">
        <span className="haru-monitor-title">
          <PhosphorIcon icon={ServerStack01Icon} size={15} strokeWidth={1.6} color="var(--accent)" />
          Resource monitor
        </span>
        <span className="haru-monitor-live">
          <span className="haru-monitor-dot" />
          live
        </span>
        <span className="haru-monitor-spacer" />
        <button className="haru-monitor-refresh" onClick={() => void refresh()} disabled={loading} title="Refresh session summary">
          {loading ? <Loader variant="dots" size={3} gap={2} /> : <PhosphorIcon icon={RefreshIcon} size={14} strokeWidth={1.6} />}
        </button>
      </header>

      {error && <div className="haru-monitor-error" role="alert">Resource report failed: {error}</div>}

      <div className="haru-monitor-grid">
        <section className="haru-monitor-card">
          <div className="haru-monitor-card-head">
            <PhosphorIcon icon={CpuIcon} size={15} strokeWidth={1.6} color="var(--info)" />
            <span>CPU</span>
            <b>{metrics ? `${cpuPct}%` : '—'}</b>
          </div>
          <div className="haru-monitor-bar" aria-hidden="true">
            <i style={{ width: `${cpuPct}%`, background: 'var(--info)' }} />
          </div>
          <span className="haru-monitor-note">
            {metrics ? 'Global CPU, sampled every second' : 'Waiting for the backend metrics stream'}
          </span>
        </section>

        <section className="haru-monitor-card">
          <div className="haru-monitor-card-head">
            <PhosphorIcon icon={Database02Icon} size={15} strokeWidth={1.6} color="var(--accent)" />
            <span>Memory</span>
            <b>{metrics ? `${memoryPct}%` : '—'}</b>
          </div>
          <div className="haru-monitor-bar" aria-hidden="true">
            <i style={{ width: `${memoryPct}%`, background: memoryPct > 90 ? 'var(--error)' : 'var(--accent)' }} />
          </div>
          <span className="haru-monitor-note">
            {metrics ? `${metrics.memory.toLocaleString()} MB of ${metrics.totalMemory.toLocaleString()} MB` : 'Waiting for the backend metrics stream'}
          </span>
        </section>

        <section className="haru-monitor-card">
          <div className="haru-monitor-card-head">
            <PhosphorIcon icon={ServerStack01Icon} size={15} strokeWidth={1.6} color="var(--success)" />
            <span>Sessions</span>
            <b>{summary ? summary.total_sessions : '—'}</b>
          </div>
          <div className="haru-monitor-bar" aria-hidden="true">
            <i style={{ width: `${summary?.session_count_warn ? 100 : 20}%`, background: summary?.session_count_warn ? 'var(--warning)' : 'var(--success)' }} />
          </div>
          <span className="haru-monitor-note">
            {summary
              ? `${summary.total_memory_mb.toLocaleString()} MB in tracked sessions${summary.session_count_warn ? ' · over the session warning limit' : ''}`
              : 'Session summary unavailable'}
          </span>
        </section>
      </div>

      {summary && summary.idle_sessions.length > 0 && (
        <section className="haru-monitor-section">
          <div className="haru-monitor-section-title">Idle sessions</div>
          <div className="haru-monitor-idle">
            {summary.idle_sessions.map((id) => (
              <span key={id} className="haru-monitor-idle-chip" title={id}>{id.slice(0, 12)}</span>
            ))}
          </div>
        </section>
      )}

      <section className="haru-monitor-section">
        <div className="haru-monitor-section-title">Alerts</div>
        {alerts.length === 0 ? (
          <div className="haru-monitor-empty">No memory-pressure alerts in this session.</div>
        ) : (
          <div className="haru-monitor-alerts">
            {alerts.map((alert, i) => (
              <div key={`${alert.message}:${i}`} className="haru-monitor-alert" data-level={alert.level}>
                <PhosphorIcon icon={AlertCircleIcon} size={13} strokeWidth={1.6} color="currentColor" />
                <span>{alert.message}</span>
              </div>
            ))}
          </div>
        )}
      </section>
    </div>
  );
}
