// Ports panel - lists localhost ports HARU thinks belong to dev servers
// (filtered to common dev ranges by the backend, see
// backend/src/network/ports.rs::is_developer_port), enriched with the owning
// process so a stuck dev server can be identified and killed without leaving
// the IDE. Polled on an interval since the backend has no "port opened/closed"
// push event yet (unlike diagnostics) - a future improvement would add one.
import { useCallback, useEffect, useState, memo } from 'react';
import { PhosphorIcon } from './PhosphorIcon';
import {
  ArrowClockwiseIcon as Refresh01Icon,
  StopCircleIcon,
  PlugIcon as Plug01Icon,
} from '@phosphor-icons/react';
import { motion, AnimatePresence } from 'framer-motion';
import { detectLocalhostPortsDetailed, killPortOwner, openExternalUrl, type PortEntry } from '../lib/api/system';
import { useStore } from '../store';
import './ports-panel.css';

const POLL_MS = 5000;

export default memo(function PortsPanel() {
  const [ports, setPorts] = useState<PortEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [killing, setKilling] = useState<number | null>(null);
  const addNotification = useStore((s) => s.addNotification);

  const refresh = useCallback(async () => {
    setLoading(true);
    try {
      const entries = await detectLocalhostPortsDetailed();
      setPorts(entries);
      setLoadError(null);
    } catch (e) {
      // Polls every 5s, so this stays inline - a toast per poll would be noise.
      setLoadError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    refresh();
    const interval = setInterval(refresh, POLL_MS);
    return () => clearInterval(interval);
  }, [refresh]);

  const handleKill = useCallback(async (entry: PortEntry) => {
    if (entry.pid == null) return;
    setKilling(entry.pid);
    try {
      await killPortOwner(entry.pid);
      addNotification(`Stopped process on port ${entry.port}`, 'success');
      await refresh();
    } catch (e) {
      addNotification(`Failed to stop port ${entry.port}: ${String(e)}`, 'error');
    } finally {
      setKilling(null);
    }
  }, [addNotification, refresh]);

  return (
    <div className="ports-panel">
      <div className="ports-toolbar">
        <span className="ports-title">Ports</span>
        <span className="ports-count">{ports.length} listening</span>
        <button
          className="ports-refresh-btn"
          onClick={refresh}
          title="Refresh"
          style={{ marginLeft: 'auto' }}
        >
          <motion.span
            animate={loading ? { rotate: 360 } : { rotate: 0 }}
            transition={loading ? { duration: 0.6, repeat: Infinity, ease: 'linear' } : { duration: 0 }}
            style={{ display: 'flex' }}
          >
            <PhosphorIcon icon={Refresh01Icon} size={12} strokeWidth={1.5} />
          </motion.span>
        </button>
      </div>
      <div className="ports-list">
        {loadError && (
          <div className="ports-empty" style={{ flexDirection: 'column', gap: 8, color: 'var(--error)', fontStyle: 'normal' }}>
            <span style={{ wordBreak: 'break-word' }}>Could not read listening ports — {loadError}</span>
            <button
              onClick={refresh}
              style={{
                fontSize: 'var(--font-3xs)', fontFamily: 'var(--font-mono, monospace)', color: 'var(--text-muted)',
                background: 'var(--overlay-hover)', border: '1px solid var(--border-subtle)',
                borderRadius: 6, padding: '3px 12px', cursor: 'pointer',
              }}
            >
              Retry
            </button>
          </div>
        )}
        {!loadError && ports.length === 0 && !loading && (
          <div className="ports-empty">
            <PhosphorIcon icon={Plug01Icon} size={28} strokeWidth={1.2} style={{ opacity: 0.3 }} />
            <span>No dev servers detected on common ports</span>
          </div>
        )}
        <AnimatePresence initial={false}>
          {!loadError && ports.map((entry) => (
            <motion.div
              key={entry.port}
              initial={{ opacity: 0, height: 0 }}
              animate={{ opacity: 1, height: 'auto' }}
              exit={{ opacity: 0, height: 0 }}
              transition={{ duration: 0.15 }}
              className="ports-row"
            >
              <span className="ports-badge">{entry.port}</span>
              <span className="ports-process">
                {entry.process_name ?? 'unknown process'}
                {entry.pid != null && <span className="ports-pid"> · pid {entry.pid}</span>}
              </span>
              <a
                className="ports-open-link"
                href={`http://localhost:${entry.port}`}
                onClick={(e) => {
                  e.preventDefault();
                  void openExternalUrl(`http://localhost:${entry.port}`);
                }}
                title={`Open http://localhost:${entry.port}`}
              >
                localhost:{entry.port}
              </a>
              {entry.pid != null && (
                <button
                  className="ports-kill-btn"
                  onClick={() => handleKill(entry)}
                  disabled={killing === entry.pid}
                  title="Stop process"
                >
                  <PhosphorIcon icon={StopCircleIcon} size={13} strokeWidth={1.5} />
                </button>
              )}
            </motion.div>
          ))}
        </AnimatePresence>
      </div>
    </div>
  );
});
