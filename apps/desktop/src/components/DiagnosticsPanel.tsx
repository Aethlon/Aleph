import { useEffect, useMemo, useState, useCallback, useRef } from 'react';
import { motion } from 'framer-motion';
import { Virtuoso } from 'react-virtuoso';
import { listen } from '../lib/transport';
import { PhosphorIcon } from './PhosphorIcon';
import {
  ArrowClockwiseIcon as Refresh01Icon,
} from '@phosphor-icons/react';
import { getAllDiagnostics, clearDiagnostics, type Diagnostic, type DiagnosticGroup, type DiagnosticSummary } from '../lib/api/diagnostics';
import { getDiagnosticSummary } from '../lib/api/diagnostics';
import { useStore } from '../store';
import '../styles/diagnostics.css';

type SeverityFilter = 'Error' | 'Warning' | 'Info' | 'Hint';

const SEVERITY_ORDER: SeverityFilter[] = ['Error', 'Warning', 'Info', 'Hint'];
const SEVERITY_ICONS: Record<string, { icon: string; className: string }> = {
  Error:   { icon: 'X',  className: 'error' },
  Warning: { icon: '!',  className: 'warning' },
  Info:    { icon: 'i',  className: 'info' },
  Hint:    { icon: '?',  className: 'hint' },
};

function severityRank(s: string): number {
  if (s === 'Error') return 0;
  if (s === 'Warning') return 1;
  if (s === 'Info') return 2;
  return 3;
}

/** Flattened file-header / diagnostic pairs so the whole list is virtualized —
 *  a 5,000-diagnostic workspace must not render 5,000 rows. */
type DiagRow =
  | { kind: 'file'; group: DiagnosticGroup }
  | { kind: 'diag'; path: string; diag: Diagnostic; idx: number };

export default function DiagnosticsPanel() {
  const [groups, setGroups] = useState<DiagnosticGroup[]>([]);
  const [summary, setSummary] = useState<DiagnosticSummary | null>(null);
  const [activeFilters, setActiveFilters] = useState<Set<SeverityFilter>>(new Set(SEVERITY_ORDER));
  const [expandedFiles, setExpandedFiles] = useState<Set<string>>(new Set());
  const [selectedDiag, setSelectedDiag] = useState<Diagnostic | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const [loadError, setLoadError] = useState<string | null>(null);
  const notifiedError = useRef<string | null>(null);
  const openFile = useStore((s) => s.openFile);

  const fetchData = useCallback(async () => {
    setRefreshing(true);
    try {
      const [g, s] = await Promise.all([
        getAllDiagnostics(),
        getDiagnosticSummary(),
      ]);
      setGroups(g);
      setSummary(s);
      setLoadError(null);
      notifiedError.current = null;
    } catch (e) {
      // `diagnostics-updated` fires per file, so dedupe: only the first
      // failure of an episode reaches the user.
      const detail = e instanceof Error ? e.message : String(e);
      setLoadError(`Could not read diagnostics — ${detail}`);
      if (notifiedError.current !== detail) {
        notifiedError.current = detail;
        useStore.getState().addNotification(`Diagnostics failed to load — ${detail}`, 'error');
      }
    } finally {
      setRefreshing(false);
    }
  }, []);

  // Event-driven refresh: the backend pushes `diagnostics-updated` whenever
  // the LSP publishes new diagnostics or a manual push/clear happens (see
  // `zed_diagnostics::tauri_adapter` + `lsp::mod::convert_publish_diagnostics`).
  // Debounced so a burst of per-file LSP updates collapses into one refetch,
  // instead of the previous fixed 2s poll (which was both slower to react
  // and did unnecessary work when nothing had changed).
  useEffect(() => {
    fetchData();
    let debounceTimer: ReturnType<typeof setTimeout> | null = null;
    let unlisten: (() => void) | undefined;
    listen('diagnostics-updated', () => {
      if (debounceTimer) clearTimeout(debounceTimer);
      debounceTimer = setTimeout(fetchData, 80);
    }).then((fn) => { unlisten = fn; }).catch(() => {});
    return () => {
      if (debounceTimer) clearTimeout(debounceTimer);
      unlisten?.();
    };
  }, [fetchData]);

  const jumpToDiagnostic = useCallback((diag: Diagnostic) => {
    setSelectedDiag(diag);
    void openFile(diag.file_path).then(() => {
      // MonacoEditor mounts asynchronously after the tab becomes active;
      // dispatch a goto request the editor listens for once ready.
      window.dispatchEvent(new CustomEvent('haru:goto-line', {
        detail: { path: diag.file_path, line: diag.line + 1, column: diag.character + 1 },
      }));
    });
  }, [openFile]);

  const toggleFilter = (sev: SeverityFilter) => {
    setActiveFilters(prev => {
      const next = new Set(prev);
      if (next.has(sev)) {
        if (next.size > 1) next.delete(sev);
      } else {
        next.add(sev);
      }
      return next;
    });
  };

  const toggleFile = (path: string) => {
    setExpandedFiles(prev => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  };

  const filteredGroups = useMemo(
    () => groups
      .map(g => ({
        ...g,
        diagnostics: g.diagnostics.filter(d => activeFilters.has(d.severity as SeverityFilter)),
      }))
      .filter(g => g.diagnostics.length > 0)
      .sort((a, b) => severityRank(a.diagnostics[0].severity) - severityRank(b.diagnostics[0].severity)),
    [groups, activeFilters],
  );

  const allDiags = useMemo(
    () => filteredGroups.reduce((n, g) => n + g.diagnostics.length, 0),
    [filteredGroups],
  );

  const rows = useMemo<DiagRow[]>(() => {
    const out: DiagRow[] = [];
    for (const group of filteredGroups) {
      out.push({ kind: 'file', group });
      if (!expandedFiles.has(group.file_path)) continue;
      const sorted = [...group.diagnostics].sort((a, b) => a.line - b.line || a.character - b.character);
      sorted.forEach((diag, idx) => out.push({ kind: 'diag', path: group.file_path, diag, idx }));
    }
    return out;
  }, [filteredGroups, expandedFiles]);

  const renderRow = useCallback((_index: number, row: DiagRow) => {
    if (row.kind === 'file') {
      const isExpanded = expandedFiles.has(row.group.file_path);
      return (
        <div
          className="diagnostics-file-header"
          onClick={() => toggleFile(row.group.file_path)}
          style={{ borderBottom: '1px solid var(--border-subtle)' }}
        >
          <svg className="file-icon" viewBox="0 0 16 16" fill="currentColor">
            <path d="M2 1.5A1.5 1.5 0 013.5 0h5.879a1.5 1.5 0 011.06.44l3.122 3.12A1.5 1.5 0 0114 4.622V14.5a1.5 1.5 0 01-1.5 1.5h-9A1.5 1.5 0 012 14.5V1.5z" />
          </svg>
          <span
            className="file-path"
            title="Open file"
            onClick={(e) => { e.stopPropagation(); void openFile(row.group.file_path); }}
            style={{ cursor: 'pointer' }}
          >
            {row.group.file_path}
          </span>
          <span className="file-count">{row.group.diagnostics.length}</span>
          <motion.span
            animate={{ rotate: isExpanded ? 90 : 0 }}
            transition={{ duration: 0.12 }}
            style={{ display: 'flex', color: 'var(--text-faint)', fontSize: 'var(--font-3xs)' }}
          >
            ?
          </motion.span>
        </div>
      );
    }
    const sev = SEVERITY_ICONS[row.diag.severity] || SEVERITY_ICONS['Info'];
    const isSelected = selectedDiag === row.diag;
    return (
      <div
        className="diagnostics-entry"
        onClick={() => jumpToDiagnostic(row.diag)}
        title="Click to open in editor"
        style={{
          background: isSelected ? 'var(--accent-glow)' : undefined,
          cursor: 'pointer',
        }}
      >
        <span className={`severity-icon ${sev.className}`}>{sev.icon}</span>
        <span className="entry-location">Ln {row.diag.line + 1}</span>
        <span className="entry-message">{row.diag.message}</span>
        {row.diag.source && <span className="entry-source">{row.diag.source}</span>}
      </div>
    );
  }, [expandedFiles, openFile, selectedDiag, jumpToDiagnostic]);

  return (
    <div className="diagnostics-panel">
      {/* Toolbar */}
      <div className="diagnostics-toolbar">
        {SEVERITY_ORDER.map(sev => (
          <button
            key={sev}
            className={`diagnostics-filter-toggle ${activeFilters.has(sev) ? 'active' : ''}`}
            onClick={() => toggleFilter(sev)}
            style={{
              color: activeFilters.has(sev)
                ? SEVERITY_ICONS[sev].className === 'error' ? 'var(--error)'
                  : SEVERITY_ICONS[sev].className === 'warning' ? 'var(--warning)'
                  : SEVERITY_ICONS[sev].className === 'info' ? 'var(--info)'
                  : 'var(--text-faint)'
                : undefined,
            }}
          >
            {sev}
          </button>
        ))}
        <button
          className="diagnostics-refresh-btn"
          onClick={fetchData}
          title="Refresh diagnostics"
          style={{ display: 'flex', alignItems: 'center', marginLeft: 'auto' }}
        >
          <motion.span
            animate={refreshing ? { rotate: 360 } : { rotate: 0 }}
            transition={refreshing ? { duration: 0.6, repeat: Infinity, ease: 'linear' } : { duration: 0 }}
            style={{ display: 'flex' }}
          >
            <PhosphorIcon icon={Refresh01Icon} size={12} strokeWidth={1.5} />
          </motion.span>
        </button>
        <button className="diagnostics-clear-btn" onClick={async () => { await clearDiagnostics(); fetchData(); }}>
          Clear
        </button>
      </div>

      {/* Summary bar */}
      {summary && (
        <div className="diagnostics-summary-bar">
          {summary.error_count > 0 && (
            <span className="diagnostics-summary-item errors">
              <span style={{ fontWeight: 700 }}>{summary.error_count}</span> error{summary.error_count !== 1 ? 's' : ''}
            </span>
          )}
          {summary.warning_count > 0 && (
            <span className="diagnostics-summary-item warnings">
              <span style={{ fontWeight: 700 }}>{summary.warning_count}</span> warning{summary.warning_count !== 1 ? 's' : ''}
            </span>
          )}
          {summary.info_count > 0 && (
            <span className="diagnostics-summary-item info">
              <span style={{ fontWeight: 700 }}>{summary.info_count}</span> info
            </span>
          )}
          {summary.hint_count > 0 && (
            <span className="diagnostics-summary-item hints">
              <span style={{ fontWeight: 700 }}>{summary.hint_count}</span> hint{summary.hint_count !== 1 ? 's' : ''}
            </span>
          )}
          {allDiags === 0 && <span>No problems</span>}
        </div>
      )}

      {/* Diagnostics list */}
      <div className="diagnostics-list">
        {loadError && (
          <div className="diagnostics-empty" style={{ height: 'auto', flexDirection: 'column', gap: 8, padding: 16, fontStyle: 'normal' }}>
            <span style={{ color: 'var(--error)', textAlign: 'center', wordBreak: 'break-word' }}>{loadError}</span>
            <button className="diagnostics-clear-btn" onClick={fetchData}>Retry</button>
          </div>
        )}

        {!loadError && rows.length === 0 && groups.length === 0 && (
          <div className="diagnostics-empty">No problems in workspace</div>
        )}
        {!loadError && rows.length === 0 && groups.length > 0 && (
          <div className="diagnostics-empty" style={{ display: 'flex', flexDirection: 'column', gap: 6, alignItems: 'center' }}>
            <span>No problems for the selected severities</span>
            <button
              className="diagnostics-clear-btn"
              onClick={() => setActiveFilters(new Set(SEVERITY_ORDER))}
            >
              Show all severities
            </button>
          </div>
        )}

        {!loadError && rows.length > 0 && (
          <Virtuoso
            data={rows}
            computeItemKey={(_, row) =>
              row.kind === 'file'
                ? `f:${row.group.file_path}`
                : `d:${row.path}:${row.diag.line}:${row.diag.character}:${row.idx}`
            }
            itemContent={renderRow}
            style={{ height: '100%' }}
          />
        )}
      </div>
    </div>
  );
}
