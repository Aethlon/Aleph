import { useEffect, useRef, useState } from 'react';
import { useHaruStore } from '../../../store/haruStore';
import { useStore } from '../../../store';
import { open as openDialog } from '@tauri-apps/plugin-dialog';
import { PhosphorIcon } from '../../PhosphorIcon';
import {
  FolderIcon as Folder01Icon,
} from '@phosphor-icons/react';
import { getIndexIgnore, saveIndexIgnore } from '../../../lib/api/indexer';
import { F } from '../../../packages/settings/shared';

/* -------------------------------------------------------------------------------
   Project Tab - Workspace & Session Root Management
   ------------------------------------------------------------------------------- */

function phaseLabel(phase: string): string {
  switch (phase) {
    case 'Scanning project':
      return 'scanning project';
    case 'Building symbols':
      return 'building symbols';
    case 'Updating importance':
      return 'updating importance';
    case 'Building graph':
      return 'building graph';
    case 'Idle':
      return 'idle';
    default:
      return phase.toLowerCase();
  }
}

export default function ProjectTab() {
  const currentProject = useHaruStore((s) => s.currentProject);
  const projects = useHaruStore((s) => s.projects);
  const selectProject = useHaruStore((s) => s.selectProject);
  const addProject = useHaruStore((s) => s.addProject);
  const indexingStatus = useHaruStore((s) => s.indexingStatus);
  const indexPhase = useHaruStore((s) => s.indexPhase);
  const indexerDetail = useHaruStore((s) => s.indexerDetail);
  const startIndexing = useHaruStore((s) => s.startIndexing);
  const stopIndexing = useHaruStore((s) => s.stopIndexing);
  const refreshIndexingStatus = useHaruStore((s) => s.refreshIndexingStatus);

  const currentDir = useStore((s) => s.currentDir);

  const ignoreDir = currentDir || currentProject?.path || '';
  const [ignoreContent, setIgnoreContent] = useState('');
  const [ignoreLoading, setIgnoreLoading] = useState(false);
  const [ignoreSaving, setIgnoreSaving] = useState(false);
  const [ignoreError, setIgnoreError] = useState<string | null>(null);
  const [ignoreSaved, setIgnoreSaved] = useState(false);
  const savedTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    if (!ignoreDir) return;
    let cancelled = false;
    setIgnoreLoading(true);
    setIgnoreError(null);
    getIndexIgnore(ignoreDir)
      .then((res) => {
        if (cancelled) return;
        setIgnoreContent(res?.exists ? res.content ?? '' : '');
      })
      .catch((e) => {
        if (cancelled) return;
        setIgnoreError((e as Error)?.message || String(e));
        setIgnoreContent('');
      })
      .finally(() => {
        if (!cancelled) setIgnoreLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [ignoreDir]);

  useEffect(() => () => {
    if (savedTimerRef.current) clearTimeout(savedTimerRef.current);
  }, []);

  const handleSaveIgnore = async () => {
    if (!ignoreDir) return;
    setIgnoreSaving(true);
    setIgnoreError(null);
    try {
      await saveIndexIgnore(ignoreDir, ignoreContent);
      setIgnoreSaved(true);
      if (savedTimerRef.current) clearTimeout(savedTimerRef.current);
      savedTimerRef.current = setTimeout(() => setIgnoreSaved(false), 3000);
    } catch (e) {
      setIgnoreError((e as Error)?.message || String(e));
    } finally {
      setIgnoreSaving(false);
    }
  };

  const handleBrowseProject = async () => {
    try {
      const sel = await openDialog({ directory: true, multiple: false, title: 'Select Project Root' });
      if (sel && typeof sel === 'string') {
        const existing = projects.find((p) => p.path === sel);
        const proj = existing || (await addProject(sel));
        await selectProject(proj);
      }
    } catch (e) {
      console.error('Failed to select root directory:', e);
    }
  };

  const cachedFiles = indexerDetail?.cached_files ?? 0;
  const queuedFiles = indexerDetail?.queued_files ?? 0;
  const totalFiles = cachedFiles + queuedFiles;
  const progressPct = totalFiles > 0
    ? Math.min(100, Math.max(0, Math.round((cachedFiles / totalFiles) * 100)))
    : 0;

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 20, maxWidth: 680 }}>
      {/* Header */}
      <div>
        <h2 style={{ fontSize: 'var(--font-lg)', fontFamily: F.sans, fontWeight: 500, color: 'var(--text-main)', margin: '0 0 4px' }}>
          Project & Session Settings
        </h2>
        <p style={{ fontSize: 'var(--font-xs)', fontFamily: F.sans, color: 'var(--text-muted)', margin: 0 }}>
          Manage your active project root folder, code indexing, and parallel session workspaces.
        </p>
      </div>

      {/* Active Project Card */}
      <div style={{
        padding: 16, borderRadius: 10,
        background: 'var(--bg-base)',
        boxShadow: 'var(--dock-ring)',
        display: 'flex', flexDirection: 'column', gap: 12,
      }}>
        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <PhosphorIcon icon={Folder01Icon} size={16} strokeWidth={1.5} color="var(--accent)" />
            <span style={{ fontSize: 'var(--font-md)', fontFamily: F.sans, fontWeight: 500, color: 'var(--text-main)' }}>
              {currentProject?.name || 'Current Session Workspace'}
            </span>
          </div>
          <button
            onClick={handleBrowseProject}
            style={{
              padding: '6px 12px', borderRadius: '6px',
              border: '1px solid var(--border)',
              background: 'var(--bg-hover)',
              color: 'var(--text-main)', fontSize: 'var(--font-xs)', fontFamily: F.sans,
              cursor: 'pointer', transition: 'all 0.15s ease',
            }}
          >
            Change Root Directory...
          </button>
        </div>

        <div style={{ fontSize: 'var(--font-xs)', fontFamily: F.mono, color: 'var(--text-dim)', wordBreak: 'break-all', background: 'var(--bg-deep)', padding: '6px 10px', borderRadius: '6px' }}>
          {currentDir || currentProject?.path || 'No root directory selected'}
        </div>
      </div>

      {/* Code Indexing Section */}
      <div style={{
        padding: 16, borderRadius: 10,
        background: 'var(--bg-base)',
        boxShadow: 'var(--dock-ring)',
        display: 'flex', flexDirection: 'column', gap: 12,
      }}>
        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}>
          <div>
            <span style={{ fontSize: 'var(--font-sm)', fontFamily: F.sans, fontWeight: 500, color: 'var(--text-main)' }}>
              Code Indexer Status
            </span>
            <div style={{ fontSize: 'var(--font-2xs)', fontFamily: F.sans, color: 'var(--text-muted)', marginTop: 2 }}>
              Status: <span style={{ color: indexingStatus === 'indexing' || indexingStatus === 'starting' ? 'var(--success)' : indexingStatus === 'error' ? 'var(--error)' : 'var(--accent-2)', fontWeight: 500 }}>{indexingStatus}</span>
              <span style={{ opacity: 0.6 }}> · {phaseLabel(indexPhase)}</span>
            </div>
          </div>
          <div style={{ display: 'flex', gap: 6 }}>
            <button
              onClick={() => startIndexing()}
              style={{
                padding: '4px 10px', borderRadius: '6px',
                border: '1px solid color-mix(in srgb, var(--success) 30%, transparent)',
                background: 'color-mix(in srgb, var(--success) 10%, transparent)',
                color: 'var(--success)', fontSize: 'var(--font-2xs)', fontFamily: F.sans,
                cursor: 'pointer',
              }}
            >
              Start Indexer
            </button>
            <button
              onClick={() => stopIndexing()}
              style={{
                padding: '4px 10px', borderRadius: '6px',
                border: '1px solid var(--border)',
                background: 'var(--bg-hover)',
                color: 'var(--text-muted)', fontSize: 'var(--font-2xs)', fontFamily: F.sans,
                cursor: 'pointer',
              }}
            >
              Stop
            </button>
            <button
              onClick={() => refreshIndexingStatus()}
              style={{
                padding: '4px 10px', borderRadius: '6px',
                border: '1px solid var(--border)',
                background: 'var(--bg-hover)',
                color: 'var(--text-muted)', fontSize: 'var(--font-2xs)', fontFamily: F.sans,
                cursor: 'pointer',
              }}
            >
              Refresh
            </button>
          </div>
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
          <div style={{
            flex: 1, height: 4, borderRadius: 2,
            background: 'var(--overlay-hover)',
            overflow: 'hidden',
          }}>
            <div style={{
              width: `${progressPct}%`,
              height: '100%',
              background: 'var(--accent)',
              borderRadius: 2,
              transition: 'width 0.3s ease',
            }} />
          </div>
          <span style={{ fontSize: 'var(--font-3xs)', fontFamily: F.mono, color: 'var(--text-dim)', whiteSpace: 'nowrap' }}>
            {totalFiles > 0 ? `${cachedFiles}/${totalFiles} (${progressPct}%)` : 'no files'}
          </span>
        </div>

        {indexerDetail && (
          <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8, fontSize: 'var(--font-2xs)', fontFamily: F.sans, color: 'var(--text-muted)' }}>
            <div>Cached Files: <strong style={{ color: 'var(--text-main)' }}>{indexerDetail.cached_files}</strong></div>
            <div>Queued Files: <strong style={{ color: 'var(--text-main)' }}>{indexerDetail.queued_files}</strong></div>
            {indexerDetail.active_file && (
              <div style={{ gridColumn: '1 / -1', fontFamily: F.mono, fontSize: 'var(--font-3xs)', color: 'var(--text-dim)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
                Indexing: {indexerDetail.active_file}
              </div>
            )}
          </div>
        )}
      </div>

      {/* Index Ignore Section */}
      <div style={{
        padding: 16, borderRadius: 10,
        background: 'var(--bg-base)',
        boxShadow: 'var(--dock-ring)',
        display: 'flex', flexDirection: 'column', gap: 12,
      }}>
        <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}>
          <div>
            <span style={{ fontSize: 'var(--font-sm)', fontFamily: F.sans, fontWeight: 500, color: 'var(--text-main)' }}>
              Index Ignore
            </span>
            <div style={{ fontSize: 'var(--font-2xs)', fontFamily: F.sans, color: 'var(--text-muted)', marginTop: 2 }}>
              one gitignore-style pattern per line - excluded from indexing
            </div>
          </div>
          <button
            onClick={() => startIndexing()}
            disabled={!ignoreDir}
            style={{
              padding: '4px 10px', borderRadius: '6px',
              border: '1px solid color-mix(in srgb, var(--success) 30%, transparent)',
              background: 'color-mix(in srgb, var(--success) 10%, transparent)',
              color: 'var(--success)', fontSize: 'var(--font-2xs)', fontFamily: F.sans,
              cursor: ignoreDir ? 'pointer' : 'default',
              opacity: ignoreDir ? 1 : 0.4,
            }}
          >
            Re-index
          </button>
        </div>

        {ignoreLoading ? (
          <div style={{ fontSize: 'var(--font-2xs)', fontFamily: F.sans, color: 'var(--text-muted)' }}>
            loading ignore file...
          </div>
        ) : (
          <textarea
            value={ignoreContent}
            aria-label="Index ignore patterns"
            onChange={(e) => setIgnoreContent(e.target.value)}
            rows={6}
            spellCheck={false}
            placeholder={'node_modules\nbuild\ndist\n*.log'}
            style={{
              width: '100%',
              boxSizing: 'border-box',
              resize: 'vertical',
              background: 'var(--bg-deep)',
              border: '1px solid var(--border)',
              borderRadius: '6px',
              color: 'var(--text-main)',
              fontSize: 'var(--font-xs)',
              fontFamily: F.mono,
              padding: '8px 10px',
              outline: 'none',
              lineHeight: 1.5,
            }}
          />
        )}

        <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
          <button
            onClick={() => void handleSaveIgnore()}
            disabled={!ignoreDir || ignoreLoading || ignoreSaving}
            style={{
              padding: '5px 14px', borderRadius: '6px',
              border: '1px solid var(--border)',
              background: 'var(--bg-hover)',
              color: 'var(--text-main)', fontSize: 'var(--font-xs)', fontFamily: F.sans,
              cursor: ignoreDir && !ignoreLoading && !ignoreSaving ? 'pointer' : 'default',
              opacity: ignoreDir && !ignoreLoading && !ignoreSaving ? 1 : 0.5,
            }}
          >
            {ignoreSaving ? 'Saving...' : 'Save'}
          </button>
          {ignoreSaved && (
            <span style={{ fontSize: 'var(--font-2xs)', fontFamily: F.sans, color: 'var(--success)' }}>
              saved - run Re-index to apply
            </span>
          )}
          {ignoreError && (
            <span style={{ fontSize: 'var(--font-2xs)', fontFamily: F.sans, color: 'var(--error)', overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }} title={ignoreError}>
              {ignoreError}
            </span>
          )}
        </div>
      </div>
    </div>
  );
}
