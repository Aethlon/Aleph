import { useCallback, useEffect, useMemo, useRef, useState, type RefObject } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { globalEventBus } from '../../lib/agent/stream/event-bus';
import {
  WarningCircleIcon as AlertCircleIcon,
  FrameCornersIcon as AspectRatioIcon,
  XIcon as Cancel01Icon,
  CheckCircleIcon as CheckmarkCircle02Icon,
  CodeIcon,
  ChatCircleDotsIcon as CommentAdd01Icon,
  DesktopIcon as ComputerIcon,
  CopyIcon as Copy01Icon,
  CursorIcon as Cursor01Icon,
  TrashIcon as Delete02Icon,
  CornersOutIcon as FullScreenIcon,
  ArrowsInSimpleIcon as MinimizeScreenIcon,
  MoonIcon as Moon02Icon,
  PaintBrushIcon as PaintBoardIcon,
  ArrowClockwiseIcon as RefreshIcon,
  DeviceMobileIcon as SmartPhone01Icon,
  SunIcon as Sun01Icon,
  DeviceTabletIcon as Tablet01Icon,
} from '@phosphor-icons/react';
import { copyText } from '../../components/chat/copy';
import { openInChat } from '../../lib/windowAgent';
import { Loader } from '../../packages/motion';
import { relativeTime } from '../../packages/agent-ui/shared/format';
import { emitElementQuote, type ComponentElementSelection } from '../../lib/api/componentInspector';
import ComponentInspectorBar, { useComponentInspector } from '../../components/ComponentInspectorBar';
import {
  buildComponentDocumentAsync,
  componentDelete,
  componentList,
  componentRead,
  componentPreviewDocument,
  invalidateComponentRead,
  type Component,
  type ComponentInfo,
} from '../../lib/api/components';
import './prototype-canvas.css';

const DEVICES = [
  { id: 'fill', label: 'Fill', width: null, icon: AspectRatioIcon },
  { id: 'desktop', label: 'Desktop (1440)', width: 1440, icon: ComputerIcon },
  { id: 'tablet', label: 'Tablet (768)', width: 768, icon: Tablet01Icon },
  { id: 'mobile', label: 'Mobile (390)', width: 390, icon: SmartPhone01Icon },
] as const;

const LIST_POLL_MS = 10_000;
const EVENT_COALESCE_MS = 250;
const MAX_LISTED_COMPONENTS = 200;
const MAX_CODE_FILES = 40;

/**
 * True only while this panel can actually be seen: the document is visible and
 * the panel intersects the viewport. The ADE keeps both surfaces mounted
 * (`display: none` on the inactive one), so `document.visibilityState` alone
 * would keep the fallback poll running for a hidden dock.
 */
function useSurfaceVisible(ref: RefObject<HTMLDivElement | null>): boolean {
  const [pageVisible, setPageVisible] = useState(
    () => typeof document === 'undefined' || document.visibilityState !== 'hidden',
  );
  const [onScreen, setOnScreen] = useState(true);

  useEffect(() => {
    const update = () => setPageVisible(document.visibilityState !== 'hidden');
    document.addEventListener('visibilitychange', update);
    return () => document.removeEventListener('visibilitychange', update);
  }, []);

  useEffect(() => {
    const element = ref.current;
    if (!element || typeof IntersectionObserver === 'undefined') return;
    const observer = new IntersectionObserver((entries) => {
      const entry = entries[entries.length - 1];
      if (entry) setOnScreen(entry.isIntersecting);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [ref]);

  return pageVisible && onScreen;
}

/**
 * Components — the agent's UI work, rendered as real interactive previews.
 *
 * Components live under `<project>/.haru/components/<id>/` (HTML/CSS/JS or
 * standalone React `.tsx`/`.jsx` files). This panel bundles and renders them in
 * a sandboxed localhost frame (`scripts` only, no `allow-same-origin`).
 */
export default function ComponentCanvas({
  root,
  targetId,
  targetNonce,
  variant = 'full',
  inspect,
  onElementSelect,
}: {
  root: string;
  targetId?: string | null;
  targetNonce?: number;
  /**
   * `embed` renders only the sandboxed preview stage for `targetId` - no
   * header, component list, delete or fullscreen chrome. It is the same
   * preview engine (same document build, same sandbox), used by prototype
   * flow artboards so a canvas is not a second implementation.
   */
  variant?: 'full' | 'embed';
  /** Embed only: element-picking mode, driven by the canvas inspect tool. */
  inspect?: boolean;
  /** Embed only: receive the sanitized selection instead of quoting it. */
  onElementSelect?: (selection: ComponentElementSelection) => void;
}) {
  const [items, setItems] = useState<ComponentInfo[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [component, setComponent] = useState<Component | null>(null);
  const [previewUrl, setPreviewUrl] = useState<string>();
  const [previewDocument, setPreviewDocument] = useState('');
  const [loading, setLoading] = useState(false);
  const [building, setBuilding] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [reloadKey, setReloadKey] = useState(0);
  const [device, setDevice] = useState<(typeof DEVICES)[number]['id']>('fill');
  const [viewMode, setViewMode] = useState<'preview' | 'files'>('preview');
  const [previewTheme, setPreviewTheme] = useState<'dark' | 'light'>('dark');
  const [full, setFull] = useState(false);
  const [copied, setCopied] = useState(false);
  const frameRef = useRef<HTMLIFrameElement | null>(null);
  const inspectorTargetName =
    items.find((item) => item.id === selectedId)?.name ??
    component?.info.name ??
    'Component';
  const inspectorLocation = selectedId ? `.haru/components/${selectedId}/` : undefined;
  const inspectorFiles = component && component.info.id === selectedId ? component.files : undefined;
  const inspector = useComponentInspector(
    frameRef,
    `${selectedId ?? ''}:${reloadKey}:${previewTheme}`,
    (selection) => {
      if (onElementSelect) onElementSelect(selection);
      else emitElementQuote(inspectorTargetName, inspectorLocation, selection);
    },
    {
      componentId: selectedId ?? undefined,
      componentName: inspectorTargetName,
      location: inspectorLocation,
      files: inspectorFiles,
    },
  );
  // Embed hosts (the prototype canvas) drive picking from their own tool state;
  // the full panel keeps its local toggle. No dependency array on purpose: the
  // hook resets `inspecting` when the preview reloads, and the host's tool is
  // still the source of truth after that reset.
  const setInspecting = inspector.setInspecting;
  useEffect(() => {
    if (inspect === undefined) return;
    setInspecting(inspect);
  });
  const [copiedFile, setCopiedFile] = useState<string | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [openFile, setOpenFile] = useState<string | null>(null);
  const copyTimer = useRef<number | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const surfaceVisible = useSurfaceVisible(rootRef);
  const selectedIdRef = useRef<string | null>(selectedId);
  selectedIdRef.current = selectedId;
  // The loaded component only counts while it belongs to the current target.
  const selected = component?.info.id === selectedId ? component : null;

  // Per-instance caches: re-selecting a component or switching the preview
  // theme back must not re-read files or rebuild the same backend document.
  // The file read itself is cached in `lib/api/components` (shared with the
  // Prototype workspace), so this only keeps the resolved preview URL per
  // component object + theme. A WeakMap is bounded by GC: a re-read produces a
  // new component object and a new entry.
  const previewCache = useRef(new WeakMap<Component, Map<string, string>>());
  const refreshInFlight = useRef<{ root: string; promise: Promise<void> } | null>(null);
  const listSeq = useRef(0);

  const refresh = useCallback((): Promise<void> => {
    const inFlight = refreshInFlight.current;
    if (inFlight && inFlight.root === root) return inFlight.promise;
    const seq = ++listSeq.current;
    const token: { root: string; promise: Promise<void> } = {
      root,
      promise: Promise.resolve(),
    };
    const run = (async () => {
      try {
        const list = await componentList(root);
        if (seq !== listSeq.current) return;
        setItems(list);
        setError(null);
        setSelectedId((current) =>
          current && list.some((item) => item.id === current) ? current : list[0]?.id ?? null,
        );
      } catch (cause) {
        if (seq !== listSeq.current) return;
        setError(cause instanceof Error ? cause.message : String(cause));
      } finally {
        if (refreshInFlight.current === token) refreshInFlight.current = null;
      }
    })();
    token.promise = run;
    refreshInFlight.current = token;
    return run;
  }, [root]);
  const refreshRef = useRef(refresh);
  refreshRef.current = refresh;

  // One listener set for the lifetime of the panel. A burst of saved/deleted
  // events coalesces into one trailing refresh, and only a change to the
  // selected component invalidates the preview read. Embed hosts pass an
  // explicit target and a nonce, so they skip the catalogue entirely.
  useEffect(() => {
    if (variant === 'embed') return;
    void refreshRef.current();
    const pendingIds = new Set<string>();
    let pendingUnknown = false;
    let timer: number | null = null;
    const flush = () => {
      timer = null;
      const selectedDirty =
        pendingUnknown || (selectedIdRef.current !== null && pendingIds.has(selectedIdRef.current));
      if (pendingUnknown) invalidateComponentRead(root);
      else for (const id of pendingIds) invalidateComponentRead(root, id);
      pendingIds.clear();
      pendingUnknown = false;
      if (selectedDirty) setReloadKey((value) => value + 1);
      void refreshRef.current();
    };
    const schedule = () => {
      if (timer !== null) return;
      timer = window.setTimeout(flush, EVENT_COALESCE_MS);
    };
    const onSaved = (ev?: { id?: string }) => {
      if (ev?.id) pendingIds.add(ev.id);
      else pendingUnknown = true;
      schedule();
    };
    const offSaved = globalEventBus.on<{ id?: string }>('component.saved', onSaved);
    const offDeleted = globalEventBus.on<{ id?: string }>('component.deleted', onSaved);
    return () => {
      if (timer !== null) window.clearTimeout(timer);
      offSaved();
      offDeleted();
    };
  }, [root, variant]);

  // Fallback poll for environments without the event bridge (web dev). It is
  // suspended while the dock/surface is hidden instead of doing work nobody
  // can see, and embed hosts (one per frame) never poll at all.
  useEffect(() => {
    if (variant === 'embed' || !surfaceVisible) return;
    const id = window.setInterval(() => void refreshRef.current(), LIST_POLL_MS);
    return () => window.clearInterval(id);
  }, [surfaceVisible, variant]);

  // One target-sync effect: an explicit nonce can force a target the list has
  // not reported yet; otherwise only a real catalogue entry is selected. Both
  // branches bail on the same value so a nonce bump cannot trigger a second read
  // - a nonce for the active target means its source may have changed, so that
  // one read is invalidated exactly once.
  const nonceRef = useRef(targetNonce);
  useEffect(() => {
    if (!targetId) return;
    const forced = targetNonce !== undefined;
    const nonceChanged = forced && targetNonce !== nonceRef.current;
    nonceRef.current = targetNonce;
    if (nonceChanged && targetId === selectedIdRef.current) {
      invalidateComponentRead(root, targetId);
      setReloadKey((value) => value + 1);
      return;
    }
    if (!forced && items.length > 0 && !items.some((item) => item.id === targetId)) return;
    setSelectedId((current) => (current === targetId ? current : targetId));
  }, [root, targetId, targetNonce, items]);

  useEffect(() => {
    setConfirming(false);
    setOpenFile(null);
  }, [selectedId]);

  // Read the selected component's files. Switching target or unmounting makes
  // the previous response stale, so a slow read can never overwrite a newer one.
  // The read cache lives in `lib/api/components` and is shared with the
  // Prototype workspace, so the same component is read once per revision.
  useEffect(() => {
    if (!selectedId) {
      setComponent(null);
      setError(null);
      setLoading(false);
      return;
    }
    let alive = true;
    setLoading(true);
    componentRead(root, selectedId)
      .then((next) => {
        if (!alive) return;
        setComponent(next);
        setError(null);
      })
      .catch((cause) => {
        if (alive) setError(cause instanceof Error ? cause.message : String(cause));
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [root, selectedId, reloadKey]);

  // Build the sandbox document off the render path and resolve its preview URL.
  // The build is async (worker for TSX), so selecting a 500 KB component keeps
  // the frame responsive; an aborted build belongs to a selection that moved on.
  useEffect(() => {
    if (!selected) {
      setPreviewDocument('');
      setPreviewUrl(undefined);
      setBuilding(false);
      return;
    }
    const controller = new AbortController();
    let alive = true;
    setBuilding(true);
    setPreviewUrl(undefined);
    buildComponentDocumentAsync(selected.files, {
      theme: previewTheme,
      signal: controller.signal,
    })
      .then((html) => {
        if (!alive || controller.signal.aborted) return;
        setPreviewDocument(html);
        if (!html) {
          setPreviewUrl(undefined);
          return;
        }
        let urls = previewCache.current.get(selected);
        const cached = urls?.get(previewTheme);
        if (cached) {
          setPreviewUrl(cached);
          return;
        }
        return componentPreviewDocument(html).then((url) => {
          if (!alive || controller.signal.aborted) return;
          if (!urls) {
            urls = new Map<string, string>();
            previewCache.current.set(selected, urls);
          }
          urls.set(previewTheme, url);
          setPreviewUrl(url);
        });
      })
      .catch((cause) => {
        if (alive && !controller.signal.aborted) {
          setError(cause instanceof Error ? cause.message : String(cause));
        }
      })
      .finally(() => {
        if (alive) setBuilding(false);
      });
    return () => {
      alive = false;
      controller.abort();
    };
  }, [selected, previewTheme]);

  useEffect(() => {
    if (!full) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') setFull(false);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [full]);

  useEffect(
    () => () => {
      if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
    },
    [],
  );

  const active = useMemo(
    () => items.find((item) => item.id === selectedId) ?? component?.info ?? null,
    [items, selectedId, component?.info],
  );
  const activeDevice = DEVICES.find((entry) => entry.id === device) ?? DEVICES[0];

  const reloadSelected = useCallback(() => {
    if (selectedId) invalidateComponentRead(root, selectedId);
    setReloadKey((value) => value + 1);
  }, [root, selectedId]);

  const copy = () => {
    if (!previewDocument) return;
    void copyText(previewDocument).then((ok) => {
      if (!ok) return;
      setCopied(true);
      if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
      copyTimer.current = window.setTimeout(() => setCopied(false), 1400);
    });
  };

  const copySingleFile = (path: string, content: string) => {
    void copyText(content).then((ok) => {
      if (!ok) return;
      setCopiedFile(path);
      window.setTimeout(() => setCopiedFile((cur) => (cur === path ? null : cur)), 1400);
    });
  };

  const requestDelete = () => {
    if (selectedId) setConfirming(true);
  };

  const confirmDelete = async () => {
    if (!selectedId) return;
    const id = selectedId;
    setConfirming(false);
    try {
      await componentDelete(root, id);
      invalidateComponentRead(root, id);
      setSelectedId(null);
      setComponent(null);
      await refresh();
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    }
  };

  const askForChanges = () => {
    if (!active) return;
    void openInChat({
      text: `Please update the component "${active.name}" in .haru/components/${active.id}/. What I want:\n\n- `,
      title: `${active.name} changes`,
      source: 'component',
    });
  };

  const askForComponent = () => {
    void openInChat({
      text: 'Build a UI component directly under .haru/components/<name>/ (clean modular files: index.html + styles.css + script.js, or <Name>.tsx + optional .css) so I can review it live in Components Canvas before wiring it into the app.\n\nComponent: ',
      title: 'Design a component',
      source: 'component',
    });
  };

  // Exactly one preview frame exists at a time: the inline stage is not kept
  // mounted underneath the full-screen overlay (two iframes meant two loads of
  // the same document), and the frame ref always points at the live one.
  const renderFrame = (fullscreenMode: boolean) => {
    if (fullscreenMode !== full) return null;
    return previewUrl ? (
      <iframe
        ref={frameRef}
        onLoad={inspector.syncInspect}
        key={`${selected?.info.id ?? 'empty'}:${reloadKey}:${previewTheme}`}
        title={selected ? `${selected.info.name} component` : 'Component'}
        src={previewUrl}
        sandbox="allow-scripts"
        referrerPolicy="no-referrer"
        className="pc-frame"
      />
    ) : (
      <p className="haw-right-muted">No preview entry.</p>
    );
  };

  // Artboard-embedded preview: the stage alone. The flow canvas owns the
  // frame, sizing and selection chrome; this keeps one preview engine (same
  // document build, same sandbox) for both the Canvas tab and flow artboards.
  if (variant === 'embed') {
    return (
      <div className="pc-root pc-embed" ref={rootRef}>
        {error && (
          <div className="pc-error" role="alert">
            <PhosphorIcon icon={AlertCircleIcon} size={12} strokeWidth={1.9} color="currentColor" />
            <span>{error}</span>
          </div>
        )}
        <div className="pc-canvas">
          <div className="pc-viewport">
            {loading || building ? (
              <div className="pc-loading" role="status">
                <Loader />
                {loading ? 'Loading component…' : 'Building preview…'}
              </div>
            ) : (
              renderFrame(false)
            )}
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="pc-root" ref={rootRef}>
      <header className="pc-head">
        <div className="pc-head-titles">
          <span className="pc-mark" aria-hidden="true">
            <PhosphorIcon icon={PaintBoardIcon} size={15} strokeWidth={1.7} color="currentColor" />
          </span>
          <div>
            <span className="pc-title">Components</span>
            <span className="pc-sub">
              {items.length > 0
                ? `${items.length} component${items.length === 1 ? '' : 's'} · .haru/components/`
                : 'Isolated component previews under .haru/components/'}
            </span>
          </div>
        </div>
        <div className="pc-head-actions">
          {selected && (
            <>
              <button
                type="button"
                className="pc-icon"
                title={`Preview theme: ${previewTheme}`}
                aria-label={`Switch preview to ${previewTheme === 'dark' ? 'light' : 'dark'} surface`}
                onClick={() => setPreviewTheme((t) => (t === 'dark' ? 'light' : 'dark'))}
              >
                <PhosphorIcon
                  icon={previewTheme === 'dark' ? Sun01Icon : Moon02Icon}
                  size={13}
                  strokeWidth={1.8}
                  color="currentColor"
                />
              </button>
              <button type="button" className="pc-icon" title="Copy bundle" aria-label="Copy document" onClick={copy}>
                <PhosphorIcon
                  icon={copied ? CheckmarkCircle02Icon : Copy01Icon}
                  size={13}
                  strokeWidth={1.8}
                  color="currentColor"
                />
              </button>
              <button
                type="button"
                className="pc-icon"
                title={full ? 'Exit full screen' : 'Full screen'}
                aria-label={full ? 'Exit full screen' : 'Full screen'}
                onClick={() => setFull((value) => !value)}
              >
                <PhosphorIcon
                  icon={full ? MinimizeScreenIcon : FullScreenIcon}
                  size={13}
                  strokeWidth={1.8}
                  color="currentColor"
                />
              </button>
              <button
                type="button"
                className="pc-icon"
                title="Reload component"
                aria-label="Reload component"
                onClick={reloadSelected}
              >
                <PhosphorIcon icon={RefreshIcon} size={13} strokeWidth={1.9} color="currentColor" />
              </button>
              <button
                type="button"
                className="pc-danger"
                title="Delete component…"
                aria-label="Delete component"
                onClick={requestDelete}
              >
                <PhosphorIcon icon={Delete02Icon} size={12} strokeWidth={1.8} color="currentColor" />
              </button>
            </>
          )}
          {!selected && (
            <button type="button" className="pc-icon" title="Refresh" aria-label="Refresh" onClick={() => void refresh()}>
              <PhosphorIcon icon={RefreshIcon} size={13} strokeWidth={1.9} color="currentColor" />
            </button>
          )}
        </div>
      </header>

      <div className="pc-body">
        <aside className="pc-list" aria-label="Components">
          {items.length === 0 ? (
            <div className="pc-list-empty">No components yet</div>
          ) : (
            <>
              {items.slice(0, MAX_LISTED_COMPONENTS).map((item) => (
                <button
                  key={item.id}
                  type="button"
                  className={`pc-item${item.id === selectedId ? ' is-active' : ''}`}
                  onClick={() => setSelectedId(item.id)}
                  title={item.name}
                >
                  <span className="pc-item-name">{item.name}</span>
                  {item.description && <span className="pc-item-desc">{item.description}</span>}
                  <span className="pc-item-meta">
                    {[relativeTime(item.updated_at), `${item.file_count} file${item.file_count === 1 ? '' : 's'}`]
                      .filter(Boolean)
                      .join(' · ')}
                  </span>
                </button>
              ))}
              {items.length > MAX_LISTED_COMPONENTS && (
                <div className="pc-list-empty">
                  {items.length - MAX_LISTED_COMPONENTS} more · ask the agent to clean up
                </div>
              )}
            </>
          )}
        </aside>

        <section className="pc-stage" data-device={activeDevice.width !== null || undefined}>
          {error && (
            <div className="pc-error" role="alert">
              <PhosphorIcon icon={AlertCircleIcon} size={12} strokeWidth={1.9} color="currentColor" />
              <span>{error}</span>
            </div>
          )}

          {confirming && selectedId && (
            <div className="pc-confirm" role="alertdialog" aria-label="Confirm component deletion">
              <div className="pc-confirm-title">
                Delete <strong>{active?.name ?? selectedId}</strong>?
              </div>
              <p className="pc-confirm-sub">
                Only files inside <code>.haru/components/{selectedId}/</code> are removed. A recoverable
                copy is kept under <code>.haru/components-trash/</code>.
              </p>
              <ul className="pc-confirm-files">
                {(selected?.files ?? []).map((file) => (
                  <li key={file.path}>{file.path}</li>
                ))}
                {!selected && <li>{active?.file_count ?? 0} file(s)</li>}
                {selected?.files.length === 0 && <li>No files</li>}
              </ul>
              <div className="pc-confirm-actions">
                <button type="button" className="pc-ask" onClick={() => setConfirming(false)}>
                  Cancel
                </button>
                <button type="button" className="pc-danger pc-danger-confirm" onClick={() => void confirmDelete()}>
                  <PhosphorIcon icon={Delete02Icon} size={12} strokeWidth={1.8} color="currentColor" />
                  Delete component
                </button>
              </div>
            </div>
          )}

          {active && (
            <div className="pc-stage-bar">
              <div className="pc-stage-copy">
                <span className="pc-stage-name">{active.name}</span>
                {active.description && <span className="pc-stage-desc">{active.description}</span>}
              </div>
              <div className="pc-mode-tabs" role="tablist" aria-label="Component view mode">
                <button
                  type="button"
                  role="tab"
                  aria-selected={viewMode === 'preview'}
                  className="pc-mode-tab"
                  data-active={viewMode === 'preview' || undefined}
                  onClick={() => setViewMode('preview')}
                >
                  Preview
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={viewMode === 'files'}
                  className="pc-mode-tab"
                  data-active={viewMode === 'files' || undefined}
                  onClick={() => setViewMode('files')}
                >
                  Files ({selected?.files.length ?? active.file_count})
                </button>
              </div>
              {viewMode === 'preview' && (
                <div className="pc-devices" role="group" aria-label="Preview width">
                  {DEVICES.map((entry) => (
                    <button
                      key={entry.id}
                      type="button"
                      className="pc-device"
                      data-active={device === entry.id || undefined}
                      aria-pressed={device === entry.id}
                      title={entry.label}
                      aria-label={entry.label}
                      onClick={() => setDevice(entry.id)}
                    >
                      <PhosphorIcon icon={entry.icon} size={12} strokeWidth={1.8} color="currentColor" />
                    </button>
                  ))}
                </div>
              )}
              {viewMode === 'preview' && (
                <button
                  type="button"
                  className="pc-ask"
                  data-active={inspector.inspecting || undefined}
                  aria-pressed={inspector.inspecting}
                  aria-label="Select element to quote into composer"
                  onClick={inspector.toggleInspect}
                  title={inspector.inspecting ? 'Stop selecting elements' : 'Select element to quote into composer'}
                >
                  <PhosphorIcon icon={Cursor01Icon} size={13} strokeWidth={1.85} color="currentColor" />
                </button>
              )}
              <button type="button" className="pc-ask" onClick={askForChanges} title="Ask the agent for changes">
                <PhosphorIcon icon={CommentAdd01Icon} size={12} strokeWidth={1.8} color="currentColor" />
                Ask for changes
              </button>
            </div>
          )}

          {active ? (
            viewMode === 'files' && selected ? (
              <div className="pc-code-pane">
                {selected.files.slice(0, MAX_CODE_FILES).map((file) => {
                  const isOpen = (openFile ?? selected.files[0]?.path) === file.path;
                  return (
                    <div key={file.path} className="pc-code-card" data-open={isOpen || undefined}>
                      <div className="pc-code-head">
                        <button
                          type="button"
                          className="pc-code-toggle"
                          aria-expanded={isOpen}
                          onClick={() => setOpenFile(isOpen ? null : file.path)}
                        >
                          <PhosphorIcon icon={CodeIcon} size={12} strokeWidth={1.8} />
                          <span className="pc-code-path">
                            .haru/components/{selected.info.id}/{file.path}
                          </span>
                        </button>
                        <button
                          type="button"
                          className="pc-icon"
                          aria-label={`Copy ${file.path}`}
                          onClick={() => copySingleFile(file.path, file.content)}
                        >
                          <PhosphorIcon
                            icon={copiedFile === file.path ? CheckmarkCircle02Icon : Copy01Icon}
                            size={12}
                            strokeWidth={1.8}
                          />
                        </button>
                      </div>
                      {isOpen && <pre className="pc-code-pre">{file.content}</pre>}
                    </div>
                  );
                })}
                {selected.files.length > MAX_CODE_FILES && (
                  <p className="pc-list-empty">
                    {selected.files.length - MAX_CODE_FILES} more files are not shown here.
                  </p>
                )}
              </div>
            ) : (
              <>
                <div className="pc-canvas">
                  <div
                    className="pc-viewport"
                    style={activeDevice.width !== null ? { width: `${activeDevice.width}px` } : undefined}
                  >
                    {loading || building ? (
                      <div className="pc-loading" role="status">
                        <Loader />
                        {loading ? 'Loading component…' : 'Building preview…'}
                      </div>
                    ) : (
                      renderFrame(false)
                    )}
                  </div>
                </div>
                {!full && active && <ComponentInspectorBar inspector={inspector} />}
              </>
            )
          ) : (
            <div className="pc-empty">
              <span className="pc-empty-icon" aria-hidden="true">
                <PhosphorIcon icon={PaintBoardIcon} size={26} strokeWidth={1.4} color="currentColor" />
              </span>
              <strong>Design before you wire it up</strong>
              <p>
                Components written directly into <code>.haru/components/</code> (HTML/CSS/JS or React TSX) render live
                here so you can inspect styling and interactions before wiring them into your app.
              </p>
              <button type="button" className="pc-ask pc-ask-primary" onClick={askForComponent}>
                <PhosphorIcon icon={CommentAdd01Icon} size={12} strokeWidth={1.8} color="currentColor" />
                Ask the agent for a component
              </button>
            </div>
          )}
        </section>
      </div>

      {full && selected && (
        <div className="pc-full" role="dialog" aria-label={`${selected.info.name} full screen`}>
          <div className="pc-full-bar">
            <span>{selected.info.name}</span>
            <div className="pc-full-actions">
              <button
                type="button"
                className="pc-ask"
                data-active={inspector.inspecting || undefined}
                aria-pressed={inspector.inspecting}
                aria-label="Select element to quote into composer"
                onClick={inspector.toggleInspect}
                title={inspector.inspecting ? 'Stop selecting elements' : 'Select element to quote into composer'}
              >
                <PhosphorIcon icon={Cursor01Icon} size={13} strokeWidth={1.85} color="currentColor" />
              </button>
              <button type="button" className="pc-icon" aria-label="Close full screen" onClick={() => setFull(false)}>
                <PhosphorIcon icon={Cancel01Icon} size={14} strokeWidth={2} color="currentColor" />
              </button>
            </div>
          </div>
          <div className="pc-full-stage">{renderFrame(true)}</div>
          <ComponentInspectorBar inspector={inspector} />
        </div>
      )}
    </div>
  );
}
