import { useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { PhosphorIcon } from './PhosphorIcon';
import {
  PlusIcon as Add01Icon,
  ChatCircleDotsIcon as CommentAdd01Icon,
  DesktopIcon as ComputerIcon,
  CursorIcon as Cursor01Icon,
  CornersOutIcon as FullScreenIcon,
  ArrowsInSimpleIcon as MinimizeScreenIcon,
  MinusIcon as MinusSignIcon,
  PaintBrushIcon as PaintBoardIcon,
  ArrowClockwiseIcon as RefreshIcon,
  DeviceMobileIcon as SmartPhone01Icon,
} from '@phosphor-icons/react';
import { Loader } from '../packages/motion';
import { buildComponentDocument, componentPreviewDocument, type ComponentFile } from '../lib/api/components';
import { emitElementQuote } from '../lib/api/componentInspector';
import ComponentInspectorBar, { useComponentInspector } from './ComponentInspectorBar';

export interface ComponentDiagramProps {
  title: string;
  subtitle?: string;
  files: ComponentFile[];
  loading?: boolean;
  error?: string | null;
  onOpenInCanvas?: () => void;
  onReload?: () => void;
  onRequestChange?: (promptText: string) => void | Promise<void>;
}

const MIN_ZOOM = 0.5;
const MAX_ZOOM = 1.5;
const clampZoom = (z: number) => Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, Math.round(z * 100) / 100));

/** Bound the code-tab switcher; the rest stay reachable through the file list. */
const MAX_FILE_TABS = 30;

const barBtnStyle: React.CSSProperties = {
  display: 'inline-flex',
  alignItems: 'center',
  gap: 4,
  height: 22,
  padding: '0 6px',
  border: 'none',
  borderRadius: 6,
  background: 'transparent',
  color: 'var(--text-dim)',
  fontFamily: 'var(--font-sans)',
  fontSize: 'var(--font-3xs)',
  cursor: 'pointer',
};

/**
 * Mermaid-style inline interactive component stage for chat messages.
 * Supports live sandboxed preview over a dotted canvas, source code tabs,
 * viewport width switching, zoom controls, and fullscreen inspection.
 */
export default function ComponentDiagram({
  title,
  subtitle,
  files,
  loading = false,
  error = null,
  onOpenInCanvas,
  onReload,
  onRequestChange,
}: ComponentDiagramProps) {
  const [viewMode, setViewMode] = useState<'preview' | 'code'>('preview');
  const [device, setDevice] = useState<'desktop' | 'mobile'>('desktop');
  const [zoom, setZoom] = useState(1);
  const [full, setFull] = useState(false);
  const [requestOpen, setRequestOpen] = useState(false);
  const [requestText, setRequestText] = useState('');
  const [activePath, setActivePath] = useState<string>(() => files[0]?.path ?? '');
  const [previewState, setPreviewState] = useState<{ url?: string; err?: string }>({});
  const frameRef = useRef<HTMLIFrameElement | null>(null);
  const inspector = useComponentInspector(frameRef, previewState.url ?? null, (selection) => {
    emitElementQuote(title, subtitle, selection);
  }, {
    componentName: title,
    location: subtitle,
    files,
  });

  useEffect(() => {
    if (!files.length) return;
    if (!files.some((f) => f.path === activePath)) {
      setActivePath(files[0].path);
    }
  }, [activePath, files]);

  const html = useMemo(() => buildComponentDocument(files), [files]);

  useEffect(() => {
    if (!html) {
      setPreviewState(files.length ? { err: 'Component has no renderable HTML or TSX/JSX entry.' } : {});
      return;
    }
    let alive = true;
    setPreviewState({});
    void componentPreviewDocument(html)
      .then((url) => {
        if (alive) setPreviewState({ url });
      })
      .catch((cause) => {
        if (!alive) return;
        const msg = cause instanceof Error ? cause.message : String(cause);
        setPreviewState({ err: msg });
      });
    return () => {
      alive = false;
    };
  }, [html, files.length]);

  useEffect(() => {
    if (!full) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') setFull(false);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [full]);

  const selectedFile = files.find((f) => f.path === activePath) ?? files[0] ?? null;

  const canSendRequest = Boolean(onRequestChange && (requestText.trim() || inspector.lastQuoted));
  const submitRequest = () => {
    if (!onRequestChange || !canSendRequest) return;
    const selection = inspector.lastQuoted;
    const parts = [`Please update the component "${title}"${subtitle ? ` at ${subtitle}` : ''}.`];
    if (selection) {
      parts.push(
        `Selected element: \`${selection.selector}\`${selection.text ? ` ("${selection.text}")` : ''}`,
      );
    }
    if (requestText.trim()) parts.push(`Requested change: ${requestText.trim()}`);
    void onRequestChange(parts.join('\n\n'));
    setRequestText('');
    setRequestOpen(false);
  };

  const renderStage = (fullscreenMode: boolean) => {
    if (viewMode === 'code') {
      return (
        <div
          style={{
            display: 'flex',
            flexDirection: 'column',
            height: fullscreenMode ? '100%' : 'clamp(300px, 44vh, 480px)',
            background: 'var(--bg-deep)',
          }}
        >
          {files.length > 1 && (
            <div
              style={{
                display: 'flex',
                flexWrap: 'wrap',
                gap: 4,
                padding: '8px 12px',
                borderBottom: '1px solid var(--border-subtle)',
                background: 'var(--bg-surface)',
              }}
            >
              {files.slice(0, MAX_FILE_TABS).map((file) => {
                const active = file.path === selectedFile?.path;
                return (
                  <button
                    key={file.path}
                    type="button"
                    onClick={() => setActivePath(file.path)}
                    style={{
                      ...barBtnStyle,
                      fontFamily: 'var(--font-mono)',
                      background: active ? 'var(--overlay-active)' : 'transparent',
                      color: active ? 'var(--text-main)' : 'var(--text-faint)',
                    }}
                  >
                    {file.path}
                  </button>
                );
              })}
              {files.length > MAX_FILE_TABS && (
                <span
                  style={{
                    ...barBtnStyle,
                    cursor: 'default',
                    color: 'var(--text-faint)',
                    fontFamily: 'var(--font-mono)',
                  }}
                >
                  +{files.length - MAX_FILE_TABS} more
                </span>
              )}
            </div>
          )}
          <pre
            style={{
              margin: 0,
              flex: 1,
              overflow: 'auto',
              padding: fullscreenMode ? '20px 24px' : '14px 16px',
              color: 'var(--text-dim)',
              fontFamily: 'var(--font-mono)',
              fontSize: fullscreenMode ? 'var(--font-xs)' : 'var(--font-2xs)',
              lineHeight: 1.6,
              whiteSpace: 'pre-wrap',
              overflowWrap: 'anywhere',
            }}
          >
            {selectedFile?.content ?? 'No source files available.'}
          </pre>
        </div>
      );
    }

    const displayError = error ?? previewState.err;
    if (displayError) {
      return (
        <div
          role="alert"
          style={{
            margin: 16,
            padding: '10px 12px',
            borderRadius: 'var(--radius-sm)',
            background: 'color-mix(in srgb, var(--error) 10%, transparent)',
            color: 'var(--error)',
            fontSize: 'var(--font-xs)',
            fontFamily: 'var(--font-mono)',
            lineHeight: 1.5,
          }}
        >
          {displayError}
        </div>
      );
    }

    if (loading || !previewState.url) {
      return (
        <div
          role="status"
          style={{
            height: fullscreenMode ? '100%' : 'clamp(280px, 42vh, 460px)',
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'center',
            gap: 8,
            color: 'var(--text-faint)',
            fontSize: 'var(--font-xs)',
            backgroundColor: 'var(--bg-surface)',
            borderRadius: 'var(--radius-card)',
          }}
        >
          <Loader variant="dots" size={3} gap={2} />
          <span>Rendering component…</span>
        </div>
      );
    }

    return (
      <div
        style={{
          position: 'relative',
          width: '100%',
          height: fullscreenMode ? '100%' : 'clamp(300px, 44vh, 480px)',
          overflow: 'auto',
          display: 'flex',
          alignItems: 'stretch',
          justifyContent: 'center',
          padding: fullscreenMode ? 16 : device === 'mobile' ? 14 : 0,
          borderRadius: 'var(--radius-card)',
          backgroundColor: 'var(--bg-surface)',
          boxShadow: '0 1px 3px color-mix(in srgb, var(--bg-deep) 24%, transparent), inset 0 0 0 1px color-mix(in srgb, var(--border-subtle) 50%, transparent)',
          boxSizing: 'border-box',
        }}
      >
        <div
          style={{
            width: device === 'mobile' ? 390 : '100%',
            maxWidth: '100%',
            height: '100%',
            minHeight: 240,
            borderRadius: device === 'mobile' ? 10 : 12,
            overflow: 'hidden',
            background: 'var(--bg-base)',
            zoom,
            transition: 'width 0.18s ease',
          }}
        >
          <iframe
            ref={fullscreenMode ? (full ? frameRef : undefined) : full ? undefined : frameRef}
            onLoad={inspector.syncInspect}
            className="haru-component-chat-frame"
            title={`${title} component preview`}
            src={previewState.url}
            sandbox="allow-scripts"
            referrerPolicy="no-referrer"
            style={{ width: '100%', height: '100%', border: 'none', display: 'block', background: 'var(--bg-base)' }}
          />
        </div>

        <div
          style={{
            position: 'absolute',
            right: 8,
            bottom: 8,
            zIndex: 3,
            display: 'inline-flex',
            alignItems: 'center',
            gap: 2,
            padding: '2px 4px',
            borderRadius: 'var(--radius-sm)',
            background: 'color-mix(in srgb, var(--bg-panel) 84%, transparent)',
            backdropFilter: 'blur(6px)',
            opacity: 0.78,
          }}
        >
          <button
            type="button"
            title="Zoom out"
            aria-label="Component zoom out"
            onClick={() => setZoom((z) => clampZoom(z - 0.15))}
            style={barBtnStyle}
          >
            <PhosphorIcon icon={MinusSignIcon} size={13} strokeWidth={1.9} color="currentColor" />
          </button>
          <span
            style={{
              minWidth: 38,
              textAlign: 'center',
              fontFamily: 'var(--font-mono)',
              fontSize: 'var(--font-3xs)',
              color: 'var(--text-faint)',
            }}
          >
            {Math.round(zoom * 100)}%
          </span>
          <button
            type="button"
            title="Zoom in"
            aria-label="Component zoom in"
            onClick={() => setZoom((z) => clampZoom(z + 0.15))}
            style={barBtnStyle}
          >
            <PhosphorIcon icon={Add01Icon} size={13} strokeWidth={1.9} color="currentColor" />
          </button>
          <button
            type="button"
            title="Reset zoom"
            aria-label="Reset component zoom"
            onClick={() => setZoom(1)}
            style={barBtnStyle}
          >
            <PhosphorIcon icon={RefreshIcon} size={12} strokeWidth={1.8} color="currentColor" />
          </button>
        </div>
      </div>
    );
  };

  const renderToolbar = (closeFn?: () => void) => (
    <div
      style={{
        display: 'inline-flex',
        alignItems: 'center',
        gap: 4,
      }}
    >
      <span
        style={{
          display: 'inline-flex',
          alignItems: 'center',
          gap: 1,
          padding: 2,
          borderRadius: 'var(--radius-sm)',
          background: 'color-mix(in srgb, var(--bg-surface) 75%, transparent)',
        }}
        role="group"
        aria-label="Component view"
      >
        <button
          type="button"
          aria-pressed={viewMode === 'preview'}
          onClick={() => setViewMode('preview')}
          style={{
            ...barBtnStyle,
            background: viewMode === 'preview' ? 'var(--bg-panel)' : 'transparent',
            color: viewMode === 'preview' ? 'var(--text-main)' : 'var(--text-faint)',
            boxShadow: viewMode === 'preview' ? 'var(--dock-ring)' : undefined,
          }}
        >
          Preview
        </button>
        <button
          type="button"
          aria-pressed={viewMode === 'code'}
          onClick={() => setViewMode('code')}
          style={{
            ...barBtnStyle,
            background: viewMode === 'code' ? 'var(--bg-panel)' : 'transparent',
            color: viewMode === 'code' ? 'var(--text-main)' : 'var(--text-faint)',
            boxShadow: viewMode === 'code' ? 'var(--dock-ring)' : undefined,
          }}
        >
          Code
        </button>
      </span>

      {viewMode === 'preview' && (
        <button
          type="button"
          onClick={() => setDevice((d) => (d === 'desktop' ? 'mobile' : 'desktop'))}
          title={device === 'desktop' ? 'Switch to mobile view' : 'Switch to desktop view'}
          aria-label="Toggle component viewport"
          style={barBtnStyle}
        >
          <PhosphorIcon
            icon={device === 'desktop' ? ComputerIcon : SmartPhone01Icon}
            size={14}
            strokeWidth={1.8}
            color="currentColor"
          />
        </button>
      )}

      {onReload && (
        <button type="button" onClick={onReload} title="Reload component" aria-label="Reload component" style={barBtnStyle}>
          <PhosphorIcon icon={RefreshIcon} size={13} strokeWidth={1.8} color="currentColor" />
        </button>
      )}

      {onRequestChange && !closeFn && (
        <button
          type="button"
          onClick={() => setRequestOpen((open) => !open)}
          title="Request a change"
          aria-label="Request a change"
          aria-expanded={requestOpen}
          style={{
            ...barBtnStyle,
            background: requestOpen ? 'color-mix(in srgb, var(--accent) 16%, transparent)' : 'transparent',
            color: requestOpen ? 'var(--accent)' : 'var(--text-dim)',
          }}
        >
          <PhosphorIcon icon={CommentAdd01Icon} size={14} strokeWidth={1.8} color="currentColor" />
        </button>
      )}

      {viewMode === 'preview' && (
        <button
          type="button"
          onClick={inspector.toggleInspect}
          title={inspector.inspecting ? 'Stop selecting elements' : 'Select element to quote into composer'}
          aria-label="Select element in component"
          aria-pressed={inspector.inspecting}
          style={{
            ...barBtnStyle,
            background: inspector.inspecting ? 'color-mix(in srgb, var(--accent) 16%, transparent)' : 'transparent',
            color: inspector.inspecting ? 'var(--accent)' : 'var(--text-dim)',
          }}
        >
          <PhosphorIcon icon={Cursor01Icon} size={14} strokeWidth={1.85} color="currentColor" />
        </button>
      )}

      {onOpenInCanvas && (
        <button
          type="button"
          onClick={onOpenInCanvas}
          title="Open in Component Canvas"
          aria-label="Open in Component Canvas"
          style={barBtnStyle}
        >
          <PhosphorIcon icon={PaintBoardIcon} size={14} strokeWidth={1.8} color="currentColor" />
        </button>
      )}

      <button
        type="button"
        title={closeFn ? 'Close full screen' : 'Full screen'}
        aria-label={closeFn ? 'Close component full screen' : 'Open component full screen'}
        onClick={closeFn ?? (() => setFull(true))}
        style={barBtnStyle}
      >
        <PhosphorIcon
          icon={closeFn ? MinimizeScreenIcon : FullScreenIcon}
          size={14}
          strokeWidth={1.8}
          color="currentColor"
        />
      </button>
    </div>
  );

  return (
    <div
      style={{
        position: 'relative',
        margin: '16px 0 6px',
        background: 'transparent',
      }}
    >
      <div
        style={{
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          gap: 10,
          padding: '0 2px 8px',
          minWidth: 0,
        }}
      >
        <div
          style={{
            display: 'inline-flex',
            alignItems: 'center',
            gap: 6,
            minWidth: 0,
            fontSize: 'var(--font-xs)',
            color: 'var(--text-main)',
          }}
        >
          <PhosphorIcon icon={PaintBoardIcon} size={13} strokeWidth={1.8} color="var(--accent)" />
          <span style={{ overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap', fontWeight: 500 }}>{title}</span>
          {subtitle && (
            <span
              style={{
                fontFamily: 'var(--font-mono)',
                fontSize: 'var(--font-3xs)',
                color: 'var(--text-faint)',
                overflow: 'hidden',
                textOverflow: 'ellipsis',
                whiteSpace: 'nowrap',
              }}
            >
              {subtitle}
            </span>
          )}
        </div>
        {renderToolbar()}
      </div>

      {requestOpen && onRequestChange && (
        <div
          style={{
            display: 'flex',
            flexDirection: 'column',
            gap: 8,
            margin: '0 0 10px',
            padding: '10px 12px',
            borderRadius: 10,
            background: 'var(--bg-surface)',
            border: '1px solid var(--border-subtle)',
          }}
        >
          <span style={{ fontSize: 'var(--font-xs)', color: 'var(--text-main)', fontWeight: 500 }}>
            Request a change
            {inspector.lastQuoted && (
              <span style={{ marginLeft: 6, fontFamily: 'var(--font-mono)', color: 'var(--text-faint)' }}>
                {inspector.lastQuoted.selector}
              </span>
            )}
          </span>
          <textarea
            autoFocus
            value={requestText}
            onChange={(event) => setRequestText(event.target.value)}
            placeholder="Describe the change…"
            aria-label="Describe the change"
            rows={3}
            style={{
              width: '100%',
              resize: 'vertical',
              padding: '7px 9px',
              borderRadius: 'var(--radius-sm)',
              border: '1px solid var(--border-subtle)',
              background: 'var(--bg-base)',
              color: 'var(--text-main)',
              fontFamily: 'var(--font-sans)',
              fontSize: 'var(--font-xs)',
            }}
          />
          <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 6 }}>
            <button
              type="button"
              onClick={() => {
                setRequestOpen(false);
                setRequestText('');
              }}
              style={barBtnStyle}
            >
              Cancel
            </button>
            <button
              type="button"
              onClick={submitRequest}
              disabled={!canSendRequest}
              aria-label="Send change request"
              style={{
                ...barBtnStyle,
                padding: '0 10px',
                background: canSendRequest ? 'var(--accent)' : 'var(--bg-panel)',
                color: canSendRequest ? 'var(--accent-ink)' : 'var(--text-faint)',
                cursor: canSendRequest ? 'pointer' : 'not-allowed',
              }}
            >
              Send
            </button>
          </div>
        </div>
      )}

      {!full && renderStage(false)}

      {!full && <ComponentInspectorBar inspector={inspector} />}

      {full &&
        createPortal(
          <div
            role="dialog"
            aria-modal="true"
            aria-label={`${title} component preview`}
            style={{
              position: 'fixed',
              inset: 0,
              zIndex: 10001,
              display: 'flex',
              flexDirection: 'column',
              background: 'var(--bg-base)',
            }}
            onClick={() => setFull(false)}
          >
            <div
              style={{
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                gap: 8,
                padding: '8px 12px',
                borderBottom: '1px solid var(--border-subtle)',
                background: 'var(--bg-surface)',
              }}
              onClick={(event) => event.stopPropagation()}
            >
              <span style={{ fontSize: 'var(--font-xs)', fontWeight: 600, color: 'var(--text-main)' }}>
                {title}
                {subtitle && (
                  <span style={{ marginLeft: 8, fontFamily: 'var(--font-mono)', color: 'var(--text-faint)', fontWeight: 400 }}>
                    {subtitle}
                  </span>
                )}
              </span>
              {renderToolbar(() => setFull(false))}
            </div>
            <div style={{ flex: 1, minHeight: 0 }} onClick={(event) => event.stopPropagation()}>
              {renderStage(true)}
            </div>
            <div onClick={(event) => event.stopPropagation()}>
              <ComponentInspectorBar inspector={inspector} />
            </div>
          </div>,
          document.body,
        )}
    </div>
  );
}
