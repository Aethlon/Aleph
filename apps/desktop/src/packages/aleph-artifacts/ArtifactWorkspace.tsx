import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  CaretDownIcon,
  CaretRightIcon,
  ClockCounterClockwiseIcon,
  DownloadSimpleIcon,
  EyeIcon,
  FloppyDiskIcon,
  LinkSimpleIcon,
  MagnifyingGlassIcon,
  PlusIcon,
  SquaresFourIcon,
  TrashIcon,
  WarningCircleIcon,
  XIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { Modal } from '../ui/primitives/Modal';
import {
  artifactCreate,
  artifactDelete,
  artifactExport,
  artifactGet,
  artifactLink,
  artifactList,
  artifactPatch,
  artifactRestore,
  artifactUpdate,
  artifactVersions,
  type ArtifactCreateInput,
  type ArtifactDetail,
  type ArtifactPatch,
  type ArtifactSummary,
  type ArtifactType,
  type ArtifactVersion,
} from '../../lib/api/artifacts';
import { TypeIcon } from './TypeIcon';
import CreateArtifactDialog from './CreateArtifactDialog';
import DocumentRenderer, { type DocumentViewMode } from './DocumentRenderer';
import CanvasRenderer from './CanvasRenderer';
import VisualizationRenderer from './VisualizationRenderer';
import SandboxRenderer from './SandboxRenderer';
import NotebookRenderer from './NotebookRenderer';
import WorkflowRenderer from './WorkflowRenderer';
import ExcalidrawView from '../excalidraw/ExcalidrawView';
import InspectorPanel from './InspectorPanel';
import VersionsPanel from './VersionsPanel';
import {
  ARTIFACT_TYPE_LABELS,
  ARTIFACT_TYPE_ORDER,
  artifactMode,
  formatRelativeTime,
  isReadOnlyArtifact,
} from './model';
import type { RendererProps } from './rendererTypes';
import './artifacts.css';

export interface ArtifactWorkspaceProps {
  /** Nullable: with no project the registry lists all artifacts. */
  projectDir?: string | null;
  /** Open directly on one artifact (inline opener / drawer surfaces). */
  initialArtifactId?: string | null;
  /** Hide the registry sidebar and close back to the host via onCloseDetail. */
  focusMode?: boolean;
  onCloseDetail?: () => void;
}

type ListStatus = 'loading' | 'ready' | 'error';
type DetailStatus = 'idle' | 'loading' | 'ready' | 'error';
type VersionsStatus = 'idle' | 'loading' | 'ready' | 'error';

function errorMessage(cause: unknown, fallback: string): string {
  if (cause instanceof Error && cause.message) return cause.message;
  if (typeof cause === 'string' && cause) return cause;
  return fallback;
}

export default function ArtifactWorkspace({
  projectDir = null,
  initialArtifactId = null,
  focusMode = false,
  onCloseDetail,
}: ArtifactWorkspaceProps) {
  const [artifacts, setArtifacts] = useState<ArtifactSummary[]>([]);
  const [listStatus, setListStatus] = useState<ListStatus>('loading');
  const [listError, setListError] = useState<string | null>(null);

  const [query, setQuery] = useState('');
  const [typeFilter, setTypeFilter] = useState<'all' | ArtifactType>('all');
  const [rendererFilter, setRendererFilter] = useState('all');
  const [scope, setScope] = useState<'project' | 'all'>(projectDir ? 'project' : 'all');

  const [selectedId, setSelectedId] = useState<string | null>(() => initialArtifactId ?? null);
  const [detail, setDetail] = useState<ArtifactDetail | null>(null);
  const [detailStatus, setDetailStatus] = useState<DetailStatus>('idle');
  const [detailError, setDetailError] = useState<string | null>(null);

  const [draftSource, setDraftSource] = useState('');
  const [draftTitle, setDraftTitle] = useState('');
  const [docView, setDocView] = useState<DocumentViewMode>('rendered');
  const [collapsedGroups, setCollapsedGroups] = useState<Set<ArtifactType>>(() => new Set());
  const [closing, setClosing] = useState(false);
  const closeTimer = useRef<number | null>(null);
  const [saving, setSaving] = useState(false);
  const [actionNotice, setActionNotice] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  const [inspectorOpen, setInspectorOpen] = useState(false);
  const [versionsOpen, setVersionsOpen] = useState(false);
  const [versions, setVersions] = useState<ArtifactVersion[]>([]);
  const [versionsStatus, setVersionsStatus] = useState<VersionsStatus>('idle');
  const [versionsError, setVersionsError] = useState<string | null>(null);
  const [restoringVersion, setRestoringVersion] = useState<number | null>(null);

  const [createOpen, setCreateOpen] = useState(false);
  const [deleteOpen, setDeleteOpen] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);

  const [exportOpen, setExportOpen] = useState(false);
  const [exportStatus, setExportStatus] = useState<'idle' | 'loading' | 'ready' | 'error'>('idle');
  const [exportText, setExportText] = useState('');
  const [exportError, setExportError] = useState<string | null>(null);
  const [exportCopied, setExportCopied] = useState(false);

  const [linkOpen, setLinkOpen] = useState(false);
  const [linkTargetId, setLinkTargetId] = useState('');
  const [linkRelation, setLinkRelation] = useState('related');
  const [linking, setLinking] = useState(false);
  const [linkError, setLinkError] = useState<string | null>(null);

  const listSeq = useRef(0);
  const detailSeq = useRef(0);
  const versionsSeq = useRef(0);
  const previousProjectRef = useRef(projectDir);

  const fetchList = useCallback(
    async (silent = false): Promise<ArtifactSummary[]> => {
      const seq = ++listSeq.current;
      if (!silent) setListStatus('loading');
      setListError(null);
      try {
        const dir = scope === 'project' && projectDir ? projectDir : undefined;
        const list = await artifactList({ dir });
        if (seq !== listSeq.current) return [];
        setArtifacts(list);
        setListStatus('ready');
        return list;
      } catch (cause) {
        if (seq !== listSeq.current) return [];
        setListError(errorMessage(cause, 'Could not load artifacts.'));
        setListStatus('error');
        return [];
      }
    },
    [projectDir, scope],
  );

  const loadDetail = useCallback(async (id: string, silent = false) => {
    const seq = ++detailSeq.current;
    if (!silent) setDetailStatus('loading');
    setDetailError(null);
    try {
      const next = await artifactGet(id);
      if (seq !== detailSeq.current) return;
      setDetail(next);
      setDetailStatus('ready');
    } catch (cause) {
      if (seq !== detailSeq.current) return;
      if (!silent) {
        setDetail(null);
        setDetailStatus('error');
      }
      setDetailError(errorMessage(cause, 'Could not load this artifact.'));
    }
  }, []);

  const loadVersions = useCallback(async (id: string, silent = false) => {
    const seq = ++versionsSeq.current;
    if (!silent) setVersionsStatus('loading');
    setVersionsError(null);
    try {
      const list = await artifactVersions(id);
      if (seq !== versionsSeq.current) return;
      setVersions(list);
      setVersionsStatus('ready');
    } catch (cause) {
      if (seq !== versionsSeq.current) return;
      if (!silent) setVersions([]);
      setVersionsError(errorMessage(cause, 'Could not load versions.'));
      setVersionsStatus('error');
    }
  }, []);

  // Project changes reset the scope; null project always lists all artifacts.
  useEffect(() => {
    if (previousProjectRef.current === projectDir) return;
    previousProjectRef.current = projectDir;
    setScope(projectDir ? 'project' : 'all');
  }, [projectDir]);

  useEffect(() => {
    void fetchList(false);
  }, [fetchList]);

  useEffect(() => {
    if (!initialArtifactId) return;
    if (closeTimer.current !== null) {
      window.clearTimeout(closeTimer.current);
      closeTimer.current = null;
    }
    setClosing(false);
    setInspectorOpen(false);
    setVersionsOpen(false);
    setLinkOpen(false);
    setDeleteOpen(false);
    setActionNotice(null);
    setActionError(null);
    setDetail(null);
    setDetailStatus('loading');
    setSelectedId(initialArtifactId);
  }, [initialArtifactId]);

  useEffect(() => {
    if (!selectedId) {
      detailSeq.current += 1;
      return;
    }
    void loadDetail(selectedId, false);
  }, [selectedId, loadDetail]);

  useEffect(() => {
    if (!detail) {
      setDraftSource('');
      setDraftTitle('');
      return;
    }
    setDraftSource(detail.source);
    setDraftTitle(detail.title);
    setDocView('rendered');
  }, [detail]);

  const detailId = detail?.id ?? null;
  useEffect(() => {
    if (!versionsOpen || !detailId) return;
    void loadVersions(detailId, false);
  }, [versionsOpen, detailId, loadVersions]);

  useEffect(() => {
    if (!exportOpen || !detailId) return;
    let cancelled = false;
    setExportStatus('loading');
    setExportText('');
    setExportError(null);
    setExportCopied(false);
    artifactExport(detailId)
      .then((text) => {
        if (cancelled) return;
        setExportText(text);
        setExportStatus('ready');
      })
      .catch((cause: unknown) => {
        if (cancelled) return;
        setExportError(errorMessage(cause, 'Could not export this artifact.'));
        setExportStatus('error');
      });
    return () => {
      cancelled = true;
    };
  }, [exportOpen, detailId]);

  const linkTargets = useMemo(
    () => artifacts.filter((artifact) => artifact.id !== detailId),
    [artifacts, detailId],
  );

  const renderers = useMemo(
    () => Array.from(new Set(artifacts.map((artifact) => artifact.renderer))).sort(),
    [artifacts],
  );

  const visibleArtifacts = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return [...artifacts]
      .sort((a, b) => b.updated_at_ms - a.updated_at_ms)
      .filter((artifact) => typeFilter === 'all' || artifact.type === typeFilter)
      .filter((artifact) => rendererFilter === 'all' || artifact.renderer === rendererFilter)
      .filter((artifact) => {
        if (!needle) return true;
        return (
          artifact.title.toLowerCase().includes(needle) ||
          artifact.renderer.toLowerCase().includes(needle) ||
          artifact.type.toLowerCase().includes(needle) ||
          artifact.id.toLowerCase().includes(needle)
        );
      });
  }, [artifacts, query, rendererFilter, typeFilter]);

  const groupedArtifacts = useMemo(() => {
    const byType = new Map<ArtifactType, ArtifactSummary[]>();
    for (const artifact of visibleArtifacts) {
      const bucket = byType.get(artifact.type);
      if (bucket) bucket.push(artifact);
      else byType.set(artifact.type, [artifact]);
    }
    return ARTIFACT_TYPE_ORDER.filter((type) => byType.has(type)).map((type) => ({
      type,
      items: byType.get(type) ?? [],
    }));
  }, [visibleArtifacts]);

  const toggleGroup = useCallback((type: ArtifactType) => {
    setCollapsedGroups((current) => {
      const next = new Set(current);
      if (next.has(type)) next.delete(type);
      else next.add(type);
      return next;
    });
  }, []);

  useEffect(() => {
    if (!linkOpen) return;
    setLinkError(null);
    setLinkRelation('related');
    setLinkTargetId((current) =>
      current && linkTargets.some((target) => target.id === current)
        ? current
        : linkTargets[0]?.id ?? '',
    );
  }, [linkOpen, linkTargets]);

  useEffect(() => {
    return () => {
      if (closeTimer.current !== null) window.clearTimeout(closeTimer.current);
    };
  }, []);

  const selectArtifact = useCallback(
    (id: string) => {
      if (closeTimer.current !== null) {
        window.clearTimeout(closeTimer.current);
        closeTimer.current = null;
      }
      setClosing(false);
      setInspectorOpen(false);
      setVersionsOpen(false);
      setLinkOpen(false);
      setDeleteOpen(false);
      setActionNotice(null);
      setActionError(null);
      if (id === selectedId) {
        void loadDetail(id, true);
      } else {
        // Drop the previous detail so the right pane never flashes the old
        // artifact while the newly selected one loads.
        setDetail(null);
        setDetailStatus('loading');
        setSelectedId(id);
      }
    },
    [loadDetail, selectedId],
  );

  const goBackToList = useCallback(() => {
    if (closing) return;
    setInspectorOpen(false);
    setVersionsOpen(false);
    setLinkOpen(false);
    setDeleteOpen(false);
    setActionNotice(null);
    setActionError(null);
    // Show the table immediately and let the previous detail slide out over it.
    setSelectedId(null);
    setClosing(true);
    closeTimer.current = window.setTimeout(() => {
      closeTimer.current = null;
      setClosing(false);
      setDetail(null);
      setDetailStatus('idle');
      setDetailError(null);
    }, 160);
  }, [closing]);

  const readOnly = isReadOnlyArtifact(detail);

  const saveSource = useCallback(async () => {
    if (!detail || readOnly) return;
    setSaving(true);
    setActionError(null);
    setActionNotice(null);
    try {
      await artifactUpdate(detail.id, {
        title: draftTitle.trim() || detail.title,
        source: draftSource,
      });
      setActionNotice('Saved.');
      await Promise.all([loadDetail(detail.id, true), fetchList(true)]);
    } catch (cause) {
      setActionError(errorMessage(cause, 'Could not save the artifact.'));
    } finally {
      setSaving(false);
    }
  }, [detail, draftSource, draftTitle, fetchList, loadDetail, readOnly]);

  const saveState = useCallback(
    async (nextState: Record<string, unknown>) => {
      if (!detail || readOnly) return;
      setSaving(true);
      setActionError(null);
      setActionNotice(null);
      try {
        await artifactPatch(detail.id, { state: nextState });
        setActionNotice('Saved.');
        await Promise.all([loadDetail(detail.id, true), fetchList(true)]);
      } catch (cause) {
        setActionError(errorMessage(cause, 'Could not save the artifact state.'));
      } finally {
        setSaving(false);
      }
    },
    [detail, fetchList, loadDetail, readOnly],
  );

  const applyPatch = useCallback(
    async (patch: ArtifactPatch) => {
      if (!detail || readOnly) return;
      setSaving(true);
      setActionError(null);
      setActionNotice(null);
      try {
        await artifactPatch(detail.id, patch);
        setActionNotice('Artifact updated.');
        await Promise.all([loadDetail(detail.id, true), fetchList(true)]);
      } catch (cause) {
        const message = errorMessage(cause, 'Could not patch the artifact.');
        setActionError(message);
        throw new Error(message);
      } finally {
        setSaving(false);
      }
    },
    [detail, fetchList, loadDetail, readOnly],
  );

  const createArtifact = useCallback(
    async (input: ArtifactCreateInput) => {
      const created = await artifactCreate(input);
      const nextList = await fetchList(true);
      const nextId =
        created?.id ??
        [...nextList].sort((a, b) => b.updated_at_ms - a.updated_at_ms)[0]?.id ??
        null;
      if (nextId) selectArtifact(nextId);
      setActionNotice('Artifact created.');
    },
    [fetchList, selectArtifact],
  );

  const confirmDelete = async () => {
    if (!detail || readOnly) return;
    setDeleting(true);
    setDeleteError(null);
    try {
      await artifactDelete(detail.id);
      setDeleteOpen(false);
      setSelectedId(null);
      setDetail(null);
      setDetailStatus('idle');
      setActionNotice('Artifact deleted.');
      await fetchList(true);
    } catch (cause) {
      setDeleteError(errorMessage(cause, 'Could not delete the artifact.'));
    } finally {
      setDeleting(false);
    }
  };

  const restoreVersion = async (version: number) => {
    if (!detail || readOnly) return;
    setRestoringVersion(version);
    setActionError(null);
    setActionNotice(null);
    try {
      await artifactRestore(detail.id, version);
      setActionNotice(`Restored version ${version}.`);
      await Promise.all([
        loadDetail(detail.id, true),
        fetchList(true),
        loadVersions(detail.id, true),
      ]);
    } catch (cause) {
      setActionError(errorMessage(cause, `Could not restore version ${version}.`));
    } finally {
      setRestoringVersion(null);
    }
  };

  const submitLink = async () => {
    if (!detail || !linkTargetId) return;
    setLinking(true);
    setLinkError(null);
    try {
      await artifactLink(detail.id, linkTargetId, linkRelation.trim() || undefined);
      setLinkOpen(false);
      setActionNotice('Linked artifact.');
      await Promise.all([loadDetail(detail.id, true), fetchList(true)]);
    } catch (cause) {
      setLinkError(errorMessage(cause, 'Could not link the artifact.'));
    } finally {
      setLinking(false);
    }
  };

  const copyExport = async () => {
    try {
      if (navigator.clipboard?.writeText) {
        await navigator.clipboard.writeText(exportText);
        setExportCopied(true);
        window.setTimeout(() => setExportCopied(false), 1600);
      }
    } catch {
      setExportError('Clipboard access is unavailable.');
    }
  };

  const downloadExport = () => {
    try {
      const blob = new Blob([exportText], { type: 'application/json' });
      const url = typeof URL.createObjectURL === 'function' ? URL.createObjectURL(blob) : '';
      if (!url) {
        setExportError('Downloads are unavailable in this environment.');
        return;
      }
      const anchor = document.createElement('a');
      const slug = (detail?.title ?? 'artifact').toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');
      anchor.href = url;
      anchor.download = `${slug || 'artifact'}.json`;
      document.body.appendChild(anchor);
      anchor.click();
      anchor.remove();
      URL.revokeObjectURL(url);
    } catch (cause) {
      setExportError(errorMessage(cause, 'Could not download the export.'));
    }
  };

  const rendererProps: RendererProps | null = detail
    ? {
        artifact: detail,
        source: draftSource,
        state: detail.state,
        readOnly,
        saving,
        onChangeSource: setDraftSource,
        onSaveSource: saveSource,
        onSaveState: saveState,
      }
    : null;

  const rendererKey = detail ? `${detail.id}:${detail.version}:${detail.updated_at_ms}` : 'none';

  const renderSurface = () => {
    if (!detail || !rendererProps) return null;
    switch (detail.type) {
      case 'document':
        return <DocumentRenderer {...rendererProps} view={docView} />;
      case 'canvas':
        return <CanvasRenderer key={rendererKey} {...rendererProps} />;
      case 'visualization':
        return <VisualizationRenderer {...rendererProps} />;
      case 'prototype':
        return <SandboxRenderer key={rendererKey} {...rendererProps} />;
      case 'notebook':
        return <NotebookRenderer key={rendererKey} {...rendererProps} />;
      case 'workflow':
        return <WorkflowRenderer key={rendererKey} {...rendererProps} />;
      case 'excalidraw':
        return (
          <ExcalidrawView
            key={rendererKey}
            // Older diagrams stored the scene in `state` and left `source`
            // empty; prefer the editable draft, then the saved scene.
            source={draftSource.trim() ? draftSource : detail.state}
            title={detail.title}
            artifactId={detail.id}
            variant="artifact"
          />
        );
      case 'tool':
      case 'custom':
        return <SandboxRenderer key={rendererKey} {...rendererProps} includeStateEditor />;
      default:
        return <SandboxRenderer key={rendererKey} {...rendererProps} includeStateEditor />;
    }
  };

  return (
    <div className="haru-artifact-root" data-testid="artifact-workspace">
      {!focusMode && selectedId && (
      <aside className="haru-artifact-sidebar" aria-label="Artifacts list">
        <div className="haru-artifact-sidebar-head">
          <div className="haru-artifact-sidebar-title-wrap">
            <PhosphorIcon icon={SquaresFourIcon} size={15} strokeWidth={1.8} color="currentColor" />
            <h2 className="haru-artifact-sidebar-title">Artifacts</h2>
            <span className="haru-artifact-sidebar-count">{visibleArtifacts.length}</span>
          </div>
          <button
            type="button"
            className="haru-artifact-icon-btn"
            aria-label="New artifact"
            title="New artifact"
            onClick={() => setCreateOpen(true)}
          >
            <PhosphorIcon icon={PlusIcon} size={16} strokeWidth={1.8} color="currentColor" />
          </button>
        </div>

        <label className="haru-artifact-search">
          <PhosphorIcon icon={MagnifyingGlassIcon} size={14} strokeWidth={1.7} color="currentColor" />
          <input
            type="search"
            aria-label="Search artifacts"
            placeholder="Search artifacts"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
          />
        </label>

        <div className="haru-artifact-sidebar-filters">
          <div className="haru-artifact-chip-row" role="group" aria-label="Filter by type">
            <button
              type="button"
              className={`haru-artifact-chip${typeFilter === 'all' ? ' is-active' : ''}`}
              aria-pressed={typeFilter === 'all'}
              onClick={() => setTypeFilter('all')}
            >
              All
            </button>
            {ARTIFACT_TYPE_ORDER.map((type) => (
              <button
                key={type}
                type="button"
                className={`haru-artifact-chip${typeFilter === type ? ' is-active' : ''}`}
                aria-pressed={typeFilter === type}
                onClick={() => setTypeFilter(type)}
              >
                {ARTIFACT_TYPE_LABELS[type]}
              </button>
            ))}
          </div>
          <div className="haru-artifact-filter-row">
            <label className="haru-artifact-filter">
              <span>Renderer</span>
              <select
                aria-label="Filter by renderer"
                value={rendererFilter}
                onChange={(event) => setRendererFilter(event.target.value)}
              >
                <option value="all">All renderers</option>
                {renderers.map((renderer) => (
                  <option key={renderer} value={renderer}>
                    {renderer}
                  </option>
                ))}
              </select>
            </label>
            {projectDir && (
              <label className="haru-artifact-filter">
                <span>Scope</span>
                <select
                  aria-label="Project scope"
                  value={scope}
                  onChange={(event) => setScope(event.target.value === 'all' ? 'all' : 'project')}
                >
                  <option value="project">This project</option>
                  <option value="all">All projects</option>
                </select>
              </label>
            )}
          </div>
        </div>

        <div className="haru-artifact-list-wrap">
          {listStatus === 'loading' && (
            <div className="haru-artifact-state" role="status" aria-label="Loading artifacts">
              <p className="haru-artifact-muted">Loading artifacts.</p>
            </div>
          )}

          {listStatus === 'error' && (
            <div className="haru-artifact-state" role="alert">
              <PhosphorIcon icon={WarningCircleIcon} size={22} strokeWidth={1.6} color="currentColor" />
              <strong>Could not load artifacts</strong>
              <p>{listError ?? 'The artifact backend is unavailable.'}</p>
              <button type="button" className="haru-artifact-btn" onClick={() => void fetchList(false)}>
                Retry
              </button>
            </div>
          )}

          {listStatus === 'ready' && artifacts.length === 0 && (
            <div className="haru-artifact-state">
              <strong>No artifacts yet</strong>
              <p>Create an artifact to start a document, canvas, prototype or notebook.</p>
            </div>
          )}

          {listStatus === 'ready' && artifacts.length > 0 && visibleArtifacts.length === 0 && (
            <div className="haru-artifact-state">
              <strong>No matching artifacts</strong>
              <p>Try another search or clear the type and renderer filters.</p>
            </div>
          )}

          {listStatus === 'ready' && visibleArtifacts.length > 0 && (
            <div className="haru-artifact-groups">
              {groupedArtifacts.map((group) => {
                const collapsed = collapsedGroups.has(group.type);
                const label = ARTIFACT_TYPE_LABELS[group.type];
                return (
                  <section className="haru-artifact-group" key={group.type}>
                    <button
                      type="button"
                      className="haru-artifact-group-head"
                      aria-expanded={!collapsed}
                      aria-label={`${label}, ${group.items.length}`}
                      onClick={() => toggleGroup(group.type)}
                    >
                      <PhosphorIcon
                        icon={collapsed ? CaretRightIcon : CaretDownIcon}
                        size={11}
                        strokeWidth={2}
                        color="currentColor"
                      />
                      <span className="haru-artifact-group-title">{label}</span>
                      <span className="haru-artifact-group-count">{group.items.length}</span>
                    </button>
                    {!collapsed && (
                      <div className="haru-artifact-group-list">
                        {group.items.map((artifact) => {
                          const selected = selectedId === artifact.id;
                          return (
                            <button
                              key={artifact.id}
                              type="button"
                              className={`haru-artifact-list-item${selected ? ' is-selected' : ''}`}
                              aria-current={selected ? 'true' : undefined}
                              onClick={() => selectArtifact(artifact.id)}
                            >
                              <span className="haru-artifact-list-icon" aria-hidden="true">
                                <TypeIcon type={artifact.type} size={15} />
                              </span>
                              <span className="haru-artifact-list-main">
                                <span className="haru-artifact-list-title-row">
                                  <span className="haru-artifact-list-title">{artifact.title}</span>
                                  {isReadOnlyArtifact(artifact) && (
                                    <span className="haru-artifact-badge haru-artifact-badge-muted haru-artifact-list-badge">
                                      Read-only
                                    </span>
                                  )}
                                </span>
                                <span className="haru-artifact-list-meta">
                                  {artifact.renderer} · v{artifact.version}
                                </span>
                              </span>
                              <span className="haru-artifact-list-tail">
                                {formatRelativeTime(artifact.updated_at_ms)}
                              </span>
                            </button>
                          );
                        })}
                      </div>
                    )}
                  </section>
                );
              })}
            </div>
          )}
        </div>
      </aside>
      )}

      <main className="haru-artifact-main">
        {!selectedId && (
          <section className="haru-artifact-index" aria-label="All artifacts">
            <div className="haru-artifact-index-head">
              <div>
                <h2 className="haru-artifact-index-title">Artifacts</h2>
                <p className="haru-artifact-muted">
                  {visibleArtifacts.length} of {artifacts.length}
                </p>
              </div>
              <button
                type="button"
                className="haru-artifact-btn haru-artifact-btn-primary"
                onClick={() => setCreateOpen(true)}
              >
                <PhosphorIcon icon={PlusIcon} size={14} strokeWidth={1.8} color="currentColor" />
                New artifact
              </button>
            </div>

            <div className="haru-artifact-index-tools">
              <label className="haru-artifact-search">
                <PhosphorIcon icon={MagnifyingGlassIcon} size={15} strokeWidth={1.7} color="currentColor" />
                <input
                  type="search"
                  aria-label="Search artifacts"
                  placeholder="Search artifacts"
                  value={query}
                  onChange={(event) => setQuery(event.target.value)}
                />
              </label>
              <label className="haru-artifact-filter">
                <span>Renderer</span>
                <select
                  aria-label="Filter by renderer"
                  value={rendererFilter}
                  onChange={(event) => setRendererFilter(event.target.value)}
                >
                  <option value="all">All renderers</option>
                  {renderers.map((renderer) => (
                    <option key={renderer} value={renderer}>
                      {renderer}
                    </option>
                  ))}
                </select>
              </label>
              {projectDir && (
                <label className="haru-artifact-filter">
                  <span>Scope</span>
                  <select
                    aria-label="Project scope"
                    value={scope}
                    onChange={(event) => setScope(event.target.value === 'all' ? 'all' : 'project')}
                  >
                    <option value="project">This project</option>
                    <option value="all">All projects</option>
                  </select>
                </label>
              )}
            </div>

            <div className="haru-artifact-chip-row" role="group" aria-label="Filter by type">
              <button
                type="button"
                className={`haru-artifact-chip${typeFilter === 'all' ? ' is-active' : ''}`}
                aria-pressed={typeFilter === 'all'}
                onClick={() => setTypeFilter('all')}
              >
                All
              </button>
              {ARTIFACT_TYPE_ORDER.map((type) => (
                <button
                  key={type}
                  type="button"
                  className={`haru-artifact-chip${typeFilter === type ? ' is-active' : ''}`}
                  aria-pressed={typeFilter === type}
                  onClick={() => setTypeFilter(type)}
                >
                  {ARTIFACT_TYPE_LABELS[type]}
                </button>
              ))}
            </div>

            {listStatus === 'loading' && (
              <div className="haru-artifact-state" role="status" aria-label="Loading artifacts">
                <p className="haru-artifact-muted">Loading artifacts.</p>
              </div>
            )}

            {listStatus === 'error' && (
              <div className="haru-artifact-state" role="alert">
                <PhosphorIcon icon={WarningCircleIcon} size={22} strokeWidth={1.6} color="currentColor" />
                <strong>Could not load artifacts</strong>
                <p>{listError ?? 'The artifact backend is unavailable.'}</p>
                <button type="button" className="haru-artifact-btn" onClick={() => void fetchList(false)}>
                  Retry
                </button>
              </div>
            )}

            {listStatus === 'ready' && artifacts.length === 0 && (
              <div className="haru-artifact-state">
                <strong>No artifacts yet</strong>
                <p>Create an artifact to start a document, canvas, prototype or notebook.</p>
                <button
                  type="button"
                  className="haru-artifact-btn haru-artifact-btn-primary"
                  onClick={() => setCreateOpen(true)}
                >
                  New artifact
                </button>
              </div>
            )}

            {listStatus === 'ready' && artifacts.length > 0 && visibleArtifacts.length === 0 && (
              <div className="haru-artifact-state">
                <strong>No matching artifacts</strong>
                <p>Try another search or clear the type and renderer filters.</p>
              </div>
            )}

            {listStatus === 'ready' && visibleArtifacts.length > 0 && (
              <table className="haru-artifact-table haru-artifact-index-table">
                <thead>
                  <tr>
                    <th scope="col">Name</th>
                    <th scope="col">Type</th>
                    <th scope="col">Renderer</th>
                    <th scope="col">Version</th>
                    <th scope="col">Updated</th>
                  </tr>
                </thead>
                <tbody>
                  {visibleArtifacts.map((artifact) => (
                    <tr key={artifact.id} onClick={() => selectArtifact(artifact.id)}>
                      <td>
                        <button
                          type="button"
                          className="haru-artifact-row-title"
                          onClick={(event) => {
                            event.stopPropagation();
                            selectArtifact(artifact.id);
                          }}
                        >
                          <span className="haru-artifact-list-icon" aria-hidden="true">
                            <TypeIcon type={artifact.type} size={15} />
                          </span>
                          <span className="haru-artifact-row-name">{artifact.title}</span>
                        </button>
                        {isReadOnlyArtifact(artifact) && (
                          <span className="haru-artifact-badge haru-artifact-badge-muted haru-artifact-row-badge">
                            Read-only
                          </span>
                        )}
                      </td>
                      <td>{ARTIFACT_TYPE_LABELS[artifact.type]}</td>
                      <td>{artifact.renderer}</td>
                      <td>v{artifact.version}</td>
                      <td>{formatRelativeTime(artifact.updated_at_ms)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </section>
        )}

        {selectedId && detailStatus === 'loading' && !detail && (
          <div className="haru-artifact-empty" role="status" aria-label="Loading artifact">
            <p className="haru-artifact-muted">Loading artifact.</p>
          </div>
        )}

        {selectedId && detailStatus === 'error' && !detail && (
          <div className="haru-artifact-empty" role="alert">
            <PhosphorIcon icon={WarningCircleIcon} size={24} strokeWidth={1.6} color="currentColor" />
            <h2>Could not open this artifact</h2>
            <p>{detailError ?? 'The artifact backend is unavailable.'}</p>
            <button type="button" className="haru-artifact-btn" onClick={() => void loadDetail(selectedId, false)}>
              Retry
            </button>
          </div>
        )}

        {detail && (selectedId || closing) && (
          <div
            className={`haru-artifact-detail${closing ? ' is-closing' : ''}`}
            key={detail.id}
            aria-hidden={closing ? true : undefined}
          >
            <header className="haru-artifact-header">
              <div className="haru-artifact-topbar-lead">
                <span className="haru-artifact-topbar-icon" aria-hidden="true">
                  <TypeIcon type={detail.type} size={15} />
                </span>
                <span className="haru-artifact-topbar-title">{detail.title}</span>
                <span className="haru-artifact-topbar-meta">
                  {ARTIFACT_TYPE_LABELS[detail.type]} · {detail.renderer} · v{detail.version}
                </span>
              </div>
              <div className="haru-artifact-header-actions">
                <button
                  type="button"
                  className="haru-artifact-icon-btn"
                  aria-label="Export"
                  title="Export"
                  onClick={() => setExportOpen(true)}
                >
                  <PhosphorIcon icon={DownloadSimpleIcon} size={15} strokeWidth={1.7} color="currentColor" />
                </button>
                <button
                  type="button"
                  className="haru-artifact-icon-btn"
                  aria-label="Link"
                  title={
                    linkTargets.length === 0
                      ? 'Create another artifact to link to it'
                      : 'Link another artifact'
                  }
                  onClick={() => setLinkOpen(true)}
                  disabled={linkTargets.length === 0}
                >
                  <PhosphorIcon icon={LinkSimpleIcon} size={15} strokeWidth={1.7} color="currentColor" />
                </button>
                <button
                  type="button"
                  className={`haru-artifact-icon-btn${inspectorOpen ? ' is-active' : ''}`}
                  aria-label="Patch / Inspect"
                  title="Patch / Inspect"
                  aria-pressed={inspectorOpen}
                  onClick={() => setInspectorOpen((open) => !open)}
                >
                  <PhosphorIcon icon={EyeIcon} size={15} strokeWidth={1.7} color="currentColor" />
                </button>
                <button
                  type="button"
                  className={`haru-artifact-icon-btn${versionsOpen ? ' is-active' : ''}`}
                  aria-label="Versions"
                  title="Versions"
                  aria-pressed={versionsOpen}
                  onClick={() => setVersionsOpen((open) => !open)}
                >
                  <PhosphorIcon
                    icon={ClockCounterClockwiseIcon}
                    size={15}
                    strokeWidth={1.7}
                    color="currentColor"
                  />
                </button>
                {!readOnly && (
                  <button
                    type="button"
                    className="haru-artifact-icon-btn haru-artifact-icon-btn-danger"
                    aria-label="Delete"
                    title="Delete"
                    onClick={() => {
                      setDeleteError(null);
                      setDeleteOpen(true);
                    }}
                  >
                    <PhosphorIcon icon={TrashIcon} size={15} strokeWidth={1.7} color="currentColor" />
                  </button>
                )}
                <span className="haru-artifact-topbar-divider" aria-hidden="true" />
                <button
                  type="button"
                  className="haru-artifact-icon-btn"
                  aria-label={onCloseDetail ? 'Close artifact' : 'Back to artifacts'}
                  title="Close"
                  onClick={onCloseDetail ?? goBackToList}
                >
                  <PhosphorIcon icon={XIcon} size={15} strokeWidth={1.8} color="currentColor" />
                </button>
              </div>
            </header>

            <div className="haru-artifact-tabbar">
              <div className="haru-artifact-tab-group" role="group" aria-label="Artifact view">
                {detail.type === 'document' ? (
                  <>
                    <button
                      type="button"
                      className={`haru-artifact-tab${docView === 'rendered' ? ' is-active' : ''}`}
                      aria-pressed={docView === 'rendered'}
                      onClick={() => setDocView('rendered')}
                    >
                      Rendered
                    </button>
                    <button
                      type="button"
                      className={`haru-artifact-tab${docView === 'code' ? ' is-active' : ''}`}
                      aria-pressed={docView === 'code'}
                      onClick={() => setDocView('code')}
                    >
                      Code
                    </button>
                  </>
                ) : (
                  <button type="button" className="haru-artifact-tab is-active" aria-pressed="true">
                    Preview
                  </button>
                )}
              </div>
              <div className="haru-artifact-tabbar-actions">
                {!readOnly && (
                  <button
                    type="button"
                    className="haru-artifact-btn haru-artifact-btn-primary"
                    onClick={() => void saveSource()}
                    disabled={saving}
                    title="Update artifact"
                  >
                    <PhosphorIcon icon={FloppyDiskIcon} size={14} strokeWidth={1.7} color="currentColor" />
                    {saving ? 'Saving.' : 'Save'}
                  </button>
                )}
              </div>
            </div>

            {(actionNotice || actionError) && (
              <div className="haru-artifact-status-bar">
                {actionError && (
                  <span className="haru-artifact-error" role="alert">
                    {actionError}
                  </span>
                )}
                {actionNotice && (
                  <span className="haru-artifact-muted" role="status">
                    {actionNotice}
                  </span>
                )}
              </div>
            )}

            <div className="haru-artifact-workspace-body">
              <div
                className={`haru-artifact-detail-scroll${
                  detail.type === 'excalidraw' ? ' is-full' : ''
                }`}
              >
                <div
                  className={`haru-artifact-detail-column${
                    detail.type === 'excalidraw' ? ' is-full' : ''
                  }`}
                >
                  {detail.type !== 'excalidraw' && (
                  <div className="haru-artifact-detail-heading">
                    {readOnly ? (
                      <h1 className="haru-artifact-title">{detail.title}</h1>
                    ) : (
                      <input
                        className="haru-artifact-title-input"
                        aria-label="Artifact title"
                        value={draftTitle}
                        onChange={(event) => setDraftTitle(event.target.value)}
                      />
                    )}
                    <div className="haru-artifact-detail-meta">
                      <span className="haru-artifact-detail-meta-item">
                        <TypeIcon type={detail.type} size={12} />
                        {ARTIFACT_TYPE_LABELS[detail.type]}
                      </span>
                      <span className="haru-artifact-detail-meta-item">{detail.renderer}</span>
                      <span className="haru-artifact-detail-meta-item">v{detail.version}</span>
                      <span className="haru-artifact-detail-meta-item">
                        Updated {formatRelativeTime(detail.updated_at_ms)}
                      </span>
                      <span className="haru-artifact-badge haru-artifact-badge-accent">
                        {artifactMode(detail) === 'programmable' ? 'Programmable' : 'Instant'}
                      </span>
                      {readOnly && (
                        <span className="haru-artifact-badge haru-artifact-badge-muted">Read-only</span>
                      )}
                    </div>
                  </div>
                  )}

                  <div className="haru-artifact-detail-surface" key={rendererKey}>
                    {renderSurface()}
                  </div>
                </div>
              </div>
              {(inspectorOpen || versionsOpen) && (
                <div className="haru-artifact-side">
                  {inspectorOpen && (
                    <InspectorPanel
                      artifact={detail}
                      readOnly={readOnly}
                      saving={saving}
                      onApplyPatch={applyPatch}
                    />
                  )}
                  {versionsOpen && (
                    <VersionsPanel
                      versions={versions}
                      status={versionsStatus}
                      error={versionsError}
                      readOnly={readOnly}
                      restoringVersion={restoringVersion}
                      onRestore={(version) => void restoreVersion(version)}
                      onRetry={() => void loadVersions(detail.id, false)}
                    />
                  )}
                </div>
              )}
            </div>
          </div>
        )}
      </main>

      <CreateArtifactDialog
        open={createOpen}
        onClose={() => setCreateOpen(false)}
        projectDir={projectDir}
        onCreate={createArtifact}
      />

      <Modal
        open={deleteOpen && Boolean(detail)}
        onClose={() => {
          if (!deleting) setDeleteOpen(false);
        }}
        title="Delete artifact"
        size="sm"
        ariaLabel="Delete artifact"
      >
        <p className="haru-artifact-dialog-copy">
          Delete “{detail?.title}” and its version history? This cannot be undone.
        </p>
        {deleteError && (
          <p className="haru-artifact-error" role="alert">
            {deleteError}
          </p>
        )}
        <div className="haru-artifact-dialog-actions">
          <button type="button" className="haru-artifact-btn" onClick={() => setDeleteOpen(false)} disabled={deleting}>
            Cancel
          </button>
          <button
            type="button"
            className="haru-artifact-btn haru-artifact-btn-danger"
            onClick={() => void confirmDelete()}
            disabled={deleting}
          >
            {deleting ? 'Deleting…' : 'Delete artifact'}
          </button>
        </div>
      </Modal>

      <Modal
        open={exportOpen}
        onClose={() => setExportOpen(false)}
        title="Export artifact"
        size="md"
        ariaLabel="Export artifact"
      >
        {exportStatus === 'loading' && <p className="haru-artifact-muted">Exporting…</p>}
        {exportStatus === 'error' && (
          <p className="haru-artifact-error" role="alert">
            {exportError}
          </p>
        )}
        {exportStatus === 'ready' && (
          <>
            <pre className="haru-artifact-code haru-artifact-export-code">{exportText}</pre>
            {exportError && (
              <p className="haru-artifact-error" role="alert">
                {exportError}
              </p>
            )}
            <div className="haru-artifact-dialog-actions">
              <button type="button" className="haru-artifact-btn" onClick={() => void copyExport()}>
                {exportCopied ? 'Copied' : 'Copy JSON'}
              </button>
              <button type="button" className="haru-artifact-btn haru-artifact-btn-primary" onClick={downloadExport}>
                Download JSON
              </button>
            </div>
          </>
        )}
      </Modal>

      <Modal
        open={linkOpen && Boolean(detail)}
        onClose={() => {
          if (!linking) setLinkOpen(false);
        }}
        title="Link artifact"
        size="sm"
        ariaLabel="Link artifact"
      >
        {linkTargets.length === 0 ? (
          <p className="haru-artifact-muted">Create another artifact before linking.</p>
        ) : (
          <form
            className="haru-artifact-create-form"
            onSubmit={(event) => {
              event.preventDefault();
              void submitLink();
            }}
          >
            <label className="haru-artifact-field">
              <span>Link to</span>
              <select
                aria-label="Link target"
                value={linkTargetId}
                onChange={(event) => setLinkTargetId(event.target.value)}
              >
                {linkTargets.map((target) => (
                  <option key={target.id} value={target.id}>
                    {target.title} ({ARTIFACT_TYPE_LABELS[target.type]})
                  </option>
                ))}
              </select>
            </label>
            <label className="haru-artifact-field">
              <span>Relation</span>
              <input
                type="text"
                aria-label="Link relation"
                value={linkRelation}
                onChange={(event) => setLinkRelation(event.target.value)}
              />
            </label>
            {linkError && (
              <p className="haru-artifact-error" role="alert">
                {linkError}
              </p>
            )}
            <div className="haru-artifact-dialog-actions">
              <button type="button" className="haru-artifact-btn" onClick={() => setLinkOpen(false)} disabled={linking}>
                Cancel
              </button>
              <button type="submit" className="haru-artifact-btn haru-artifact-btn-primary" disabled={linking || !linkTargetId}>
                {linking ? 'Linking…' : 'Link artifact'}
              </button>
            </div>
          </form>
        )}
      </Modal>

      <span className="haru-artifact-sr-only" aria-live="polite">
        {actionNotice ?? ''}
      </span>
    </div>
  );
}
