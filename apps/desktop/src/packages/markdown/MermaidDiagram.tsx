import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import mermaid from 'mermaid';
import DOMPurify from 'dompurify';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { Loader } from '../motion';
import {
  PlusIcon as Add01Icon,
  CornersOutIcon as FullScreenIcon,
  ArrowsInSimpleIcon as MinimizeScreenIcon,
  MinusIcon as MinusSignIcon,
  ArrowClockwiseIcon as RefreshIcon,
} from '@phosphor-icons/react';
import './MermaidDiagram.css';

/**
 * A mermaid fence in the transcript. Diagrams are content, not a workspace:
 * this renders a compact, theme-aware card with copy/export, and leaves the
 * page's scroll behaviour alone. The old pan/zoom canvas turned every diagram
 * into a 400px dark viewport that fought the thread.
 */

let initialized = false;

/**
 * Read a theme token from the document. Fallbacks are token names too, never
 * colour literals: the Mermaid palette bridge stays inside the theme contract.
 */
function cssVar(name: string, ...fallbacks: string[]): string {
  if (typeof window === 'undefined') return '';
  const style = getComputedStyle(document.documentElement);
  for (const token of [name, ...fallbacks]) {
    const value = style.getPropertyValue(token).trim();
    if (value) return value;
  }
  return '';
}

function initMermaid() {
  if (initialized) return;
  mermaid.initialize({
    startOnLoad: false,
    // Diagram source is untrusted (LLM chat output): strict encoding, no
    // click handlers.
    securityLevel: 'strict',
    theme: 'base',
    themeVariables: {
      background: 'transparent',
      primaryColor: cssVar('--bg-hover', '--bg-surface'),
      primaryTextColor: cssVar('--text-main', '--text-muted'),
      primaryBorderColor: cssVar('--text-dim', '--text-muted'),
      lineColor: cssVar('--text-muted', '--text-dim'),
      secondaryColor: cssVar('--bg-hover', '--bg-surface'),
      tertiaryColor: cssVar('--bg-base', '--bg-surface'),
      edgeLabelBackground: cssVar('--bg-base', '--bg-surface'),
      clusterBkg: cssVar('--bg-surface', '--bg-base'),
      titleColor: cssVar('--text-main', '--text-muted'),
      nodeBorder: cssVar('--text-dim', '--text-muted'),
      mainBkg: cssVar('--bg-hover', '--bg-surface'),
      nodeTextColor: cssVar('--text-main', '--text-muted'),
      fontFamily: "'Inter', system-ui, sans-serif",
      // Mermaid runs parseInt over this; a var() measured as NaN and dropped
      // every label. Preserve the px size of the surrounding prose.
      fontSize: '14',
    },
    // Labels are measured and wrapped by mermaid itself. The SVG is sanitized
    // by mermaid's strict mode; DOMPurify is only needed for the Rust renderer
    // below, which bypasses that sanitizer (and whose labels are plain text).
    flowchart: { useMaxWidth: true, htmlLabels: true, curve: 'basis', padding: 16 },
    sequence: { useMaxWidth: true, messageAlign: 'center' },
    gantt: { useMaxWidth: true },
    er: { useMaxWidth: true },
  });
  initialized = true;
}

let renderCounter = 0;

/**
 * Cap the source fed to the mermaid parser. It is model output rendered in the
 * UI thread; a multi-megabyte graph would block the transcript for seconds.
 * Past the cap the card shows the error state instead.
 */
export const MAX_MERMAID_SOURCE_CHARS = 50_000;

function DiagramCanvas({ svg, fullscreen = false }: { svg: string; fullscreen?: boolean }) {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const innerRef = useRef<HTMLDivElement | null>(null);
  const dragRef = useRef<{ x: number; y: number; ox: number; oy: number } | null>(null);
  const panRaf = useRef<number | null>(null);
  const panPoint = useRef<{ x: number; y: number } | null>(null);
  const [view, setView] = useState({ x: 0, y: 0, scale: 1 });
  const viewRef = useRef(view);
  viewRef.current = view;

  const clamp = (value: number) => Math.min(5, Math.max(0.15, value));

  const fit = useCallback(() => {
    const host = hostRef.current;
    const inner = innerRef.current;
    if (!host || !inner) return;
    const hw = host.clientWidth;
    const hh = host.clientHeight;
    const sw = inner.offsetWidth || 1;
    const sh = inner.offsetHeight || 1;
    const scale = Math.min(1.2, (hw - 48) / sw, (hh - 48) / sh);
    setView({ scale, x: (hw - sw * scale) / 2, y: (hh - sh * scale) / 2 });
  }, []);

  useLayoutEffect(() => {
    const inner = innerRef.current;
    if (!inner) return;
    const el = inner.querySelector('svg');
    if (el) {
      const vb = el.viewBox?.baseVal;
      if (vb && vb.width > 0) {
        el.style.maxWidth = 'none';
        el.style.width = `${vb.width}px`;
        el.style.height = `${vb.height}px`;
      }
    }
    const frame = requestAnimationFrame(fit);
    return () => cancelAnimationFrame(frame);
  }, [svg, fit]);

  useEffect(() => {
    const host = hostRef.current;
    if (!host) return;
    let frame: number | null = null;
    let pending: WheelEvent | null = null;
    const apply = () => {
      frame = null;
      const event = pending;
      pending = null;
      if (!event) return;
      const rect = host.getBoundingClientRect();
      const px = event.clientX - rect.left;
      const py = event.clientY - rect.top;
      setView((v) => {
        const next = clamp(v.scale * Math.exp(-event.deltaY * 0.0008));
        return {
          scale: next,
          x: px - ((px - v.x) / v.scale) * next,
          y: py - ((py - v.y) / v.scale) * next,
        };
      });
    };
    const onWheel = (event: WheelEvent) => {
      event.preventDefault();
      pending = event;
      if (frame === null) frame = requestAnimationFrame(apply);
    };
    host.addEventListener('wheel', onWheel, { passive: false });
    return () => {
      host.removeEventListener('wheel', onWheel);
      if (frame !== null) cancelAnimationFrame(frame);
    };
  }, []);

  const zoomCenter = (factor: number) => {
    const host = hostRef.current;
    if (!host) return;
    const cx = host.clientWidth / 2;
    const cy = host.clientHeight / 2;
    setView((v) => {
      const next = clamp(v.scale * factor);
      return {
        scale: next,
        x: cx - ((cx - v.x) / v.scale) * next,
        y: cy - ((cy - v.y) / v.scale) * next,
      };
    });
  };

  return (
    <div
      ref={hostRef}
      className="haru-mermaid-canvas"
      style={{
        position: 'relative',
        width: '100%',
        height: fullscreen ? 'calc(100vh - 58px)' : 'clamp(320px, 46vh, 520px)',
        overflow: 'hidden',
        cursor: dragRef.current ? 'grabbing' : 'grab',
        userSelect: 'none',
        touchAction: 'none',
        borderRadius: fullscreen ? 0 : 7,
        backgroundColor: 'var(--bg-deep)',
        backgroundImage:
          'radial-gradient(circle, color-mix(in srgb, var(--text-main) 14%, transparent) 1px, transparent 1px)',
        backgroundSize: '18px 18px',
      }}
      onPointerDown={(event) => {
        if ((event.target as HTMLElement).closest('.haru-mermaid-canvas-bar')) return;
        event.preventDefault();
        hostRef.current?.setPointerCapture(event.pointerId);
        dragRef.current = {
          x: event.clientX,
          y: event.clientY,
          ox: viewRef.current.x,
          oy: viewRef.current.y,
        };
      }}
      onPointerMove={(event) => {
        const drag = dragRef.current;
        if (!drag) return;
        panPoint.current = { x: event.clientX, y: event.clientY };
        if (panRaf.current !== null) return;
        panRaf.current = requestAnimationFrame(() => {
          panRaf.current = null;
          const point = panPoint.current;
          const active = dragRef.current;
          if (!point || !active) return;
          setView((v) => ({
            ...v,
            x: active.ox + (point.x - active.x) * 0.72,
            y: active.oy + (point.y - active.y) * 0.72,
          }));
        });
      }}
      onPointerUp={() => {
        dragRef.current = null;
        if (panRaf.current !== null) {
          cancelAnimationFrame(panRaf.current);
          panRaf.current = null;
        }
      }}
      onPointerCancel={() => {
        dragRef.current = null;
        if (panRaf.current !== null) {
          cancelAnimationFrame(panRaf.current);
          panRaf.current = null;
        }
      }}
      onDoubleClick={fit}
    >
      <div
        ref={innerRef}
        style={{
          position: 'absolute',
          top: 0,
          left: 0,
          // `zoom` re-rasterizes the text at the new size; `scale()` blurs it.
          zoom: view.scale,
          transform: `translate(${view.x}px, ${view.y}px)`,
          willChange: 'transform',
        }}
        dangerouslySetInnerHTML={{ __html: svg }}
      />
      <div
        className="haru-mermaid-canvas-bar"
        style={{
          position: 'absolute',
          right: 8,
          bottom: 8,
          zIndex: 2,
          display: 'inline-flex',
          alignItems: 'center',
          gap: 2,
          padding: 3,
          borderRadius: 8,
          background: 'color-mix(in srgb, var(--bg-surface) 92%, transparent)',
          boxShadow: 'inset 0 0 0 1px color-mix(in srgb, var(--text-main) 9%, transparent)',
        }}
      >
        <button type="button" title="Zoom out" aria-label="Zoom out" onClick={() => zoomCenter(0.8)} style={btnStyle}>
          <PhosphorIcon icon={MinusSignIcon} size={13} strokeWidth={1.9} color="currentColor" />
        </button>
        <span style={{ minWidth: 38, textAlign: 'center', fontFamily: 'var(--font-mono)', fontSize: 'var(--font-3xs)', color: 'var(--text-faint)' }}>
          {Math.round(view.scale * 100)}%
        </span>
        <button type="button" title="Zoom in" aria-label="Zoom in" onClick={() => zoomCenter(1.25)} style={btnStyle}>
          <PhosphorIcon icon={Add01Icon} size={13} strokeWidth={1.9} color="currentColor" />
        </button>
        <button type="button" title="Fit" aria-label="Fit" onClick={fit} style={btnStyle}>
          <PhosphorIcon icon={RefreshIcon} size={12} strokeWidth={1.8} color="currentColor" />
        </button>
      </div>
    </div>
  );
}

interface MermaidDiagramProps {
  code: string;
  /** Kept for callers that render a diagram as a standalone document. */
  standalone?: boolean;
  /** Chat diagrams are compact widgets; documents open expanded. */
  variant?: 'chat' | 'document';
  showCopy?: boolean;
}

export default function MermaidDiagram({
  code,
  standalone = false,
}: MermaidDiagramProps) {
  const [svg, setSvg] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const expanded = true;
  const [isRendering, setIsRendering] = useState(false);
  const [source, setSource] = useState(false);
  const [full, setFull] = useState(false);

  const mountedRef = useRef(true);
  const prevCodeRef = useRef(code);
  const svgRef = useRef<string | null>(null);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const doRender = useCallback(async (codeToRender: string) => {
    if (!codeToRender?.trim() || !mountedRef.current) return;
    if (codeToRender.length > MAX_MERMAID_SOURCE_CHARS) {
      setError(`Diagram source is too large to render (limit ${MAX_MERMAID_SOURCE_CHARS.toLocaleString()} characters).`);
      setSvg(null);
      svgRef.current = null;
      return;
    }
    initMermaid();
    const id = `mmd-${++renderCounter}`;
    setIsRendering(true);
    try {
      let result = '';
      let fromBackend = false;
      try {
        const res = await mermaid.render(id, codeToRender.trim());
        result = res.svg;
      } catch {
        const { invoke } = await import('@tauri-apps/api/core');
        result = await invoke<string>('render_mermaid_svg', { code: codeToRender.trim() });
        fromBackend = true;
      }
      if (!mountedRef.current) return;

      // mermaid strict already encoded labels and dropped handlers. The Rust
      // renderer does not pass through that sanitizer, so scrub only its SVG —
      // DOMPurify drops XHTML inside <foreignObject>, which is where mermaid
      // puts every node label.
      const cleaned = fromBackend
        ? DOMPurify.sanitize(result, {
            ADD_TAGS: ['foreignObject'],
            ADD_ATTR: ['dominant-baseline'],
          })
            .replace(/background(?:-color)?:\s*(?:white|#[0-9a-fA-F]{3,8})\b/gi, 'background:transparent')
            .replace(/fill:\s*(?:white|#[0-9a-fA-F]{3,8})(?=\s*[;}"])/gi, 'fill:transparent')
            .replace(/fill="#[0-9a-fA-F]{3,8}"/g, 'fill="transparent"')
        : result;

      setSvg(cleaned);
      svgRef.current = cleaned;
      setError(null);
    } catch (e: unknown) {
      if (!mountedRef.current) return;
      const raw = e as { message?: unknown } | null;
      const msg = ((typeof raw?.message === 'string' && raw.message) || String(e))
        .replace(/\n\nParse error[\s\S]*/i, '')
        .slice(0, 200);
      setError(msg || 'Failed to render diagram');
      setSvg(null);
      svgRef.current = null;
    } finally {
      if (mountedRef.current) setIsRendering(false);
    }
  }, []);

  useEffect(() => {
    if (!code?.trim()) return;
    if (code === prevCodeRef.current && svgRef.current !== null) return;
    prevCodeRef.current = code;
    let cancelled = false;
    const timer = window.setTimeout(() => {
      if (!cancelled) void doRender(code);
    }, 60);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [code, doRender]);

  useEffect(() => {
    if (!full) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') setFull(false);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [full]);

  const diagram = error ? (
    <div
      role="alert"
      style={{
        padding: '8px 10px',
        borderRadius: 7,
        background: 'color-mix(in srgb, var(--error) 10%, transparent)',
        color: 'var(--error)',
        fontSize: 'var(--font-xs)',
        fontFamily: 'var(--font-mono)',
        lineHeight: 1.5,
      }}
    >
      {error}
    </div>
  ) : svg ? (
    <DiagramCanvas svg={svg} />
  ) : (
    <span style={{ color: 'var(--text-faint)', fontSize: 'var(--font-xs)' }}>
      {isRendering ? (
        <>
          <Loader variant="dots" size="xs" label="Rendering diagram" />
          <span aria-hidden="true"> Rendering diagram…</span>
        </>
      ) : (
        'Waiting for diagram…'
      )}
    </span>
  );

  const controls = (close?: () => void) => (
    <button
      type="button"
      title={close ? 'Close full screen' : 'Open full screen'}
      aria-label={close ? 'Close full screen' : 'Open full screen'}
      onClick={close ?? (() => setFull(true))}
      style={btnStyle}
    >
      <PhosphorIcon
        icon={close ? MinimizeScreenIcon : FullScreenIcon}
        size={14}
        strokeWidth={1.8}
        color="currentColor"
      />
    </button>
  );

  return (
    <div
      style={{
        position: 'relative',
        margin: '12px 0',
        border: '1px solid var(--border-subtle)',
        borderRadius: 10,
        background: 'var(--bg-surface)',
        overflow: 'hidden',
      }}
    >
      <div
        style={{
          position: 'absolute',
          top: 6,
          right: 6,
          zIndex: 3,
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'flex-end',
          gap: 4,
          padding: 2,
          borderRadius: 8,
          background: 'color-mix(in srgb, var(--bg-surface) 88%, transparent)',
          boxShadow: 'inset 0 0 0 1px color-mix(in srgb, var(--text-main) 8%, transparent)',
        }}
      >
        <span style={{ display: 'inline-flex', gap: 2, alignItems: 'center' }}>
          <span
            style={{
              display: 'inline-flex',
              alignItems: 'center',
              gap: 1,
              padding: 2,
              borderRadius: 7,
              background: 'color-mix(in srgb, var(--bg-deep) 55%, transparent)',
              boxShadow: 'inset 0 0 0 1px color-mix(in srgb, var(--text-main) 8%, transparent)',
              marginRight: 4,
            }}
            role="group"
            aria-label="Diagram view"
          >
            <button
              type="button"
              aria-pressed={!source}
              onClick={() => setSource(false)}
              style={{ ...btnStyle, background: !source ? 'color-mix(in srgb, var(--text-main) 10%, transparent)' : 'transparent', color: !source ? 'var(--text-main)' : 'var(--text-faint)' }}
            >
              Diagram
            </button>
            <button
              type="button"
              aria-pressed={source}
              onClick={() => setSource(true)}
              style={{ ...btnStyle, background: source ? 'color-mix(in srgb, var(--text-main) 10%, transparent)' : 'transparent', color: source ? 'var(--text-main)' : 'var(--text-faint)' }}
            >
              Code
            </button>
          </span>
          {controls()}
        </span>
      </div>

      {expanded && (
        <div
          style={{
            display: 'flex',
            alignItems: source ? 'stretch' : 'center',
            justifyContent: 'center',
            padding: standalone ? '1.5rem' : source ? 12 : 0,
            maxHeight: standalone ? '70vh' : 'none',
            overflow: source ? 'auto' : 'hidden',
          }}
          className="haru-mermaid-scroll"
        >
          {source ? (
            <pre
              style={{
                margin: 0,
                width: '100%',
                color: 'var(--text-dim)',
                fontFamily: 'var(--font-mono)',
                fontSize: 'var(--font-2xs)',
                lineHeight: 1.6,
                whiteSpace: 'pre-wrap',
                overflowWrap: 'anywhere',
              }}
            >
              {code.trim()}
            </pre>
          ) : (
            diagram
          )}
        </div>
      )}

      {full &&
        createPortal(
          <div
            role="dialog"
            aria-modal="true"
            aria-label="Diagram"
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
                justifyContent: 'flex-end',
                gap: 4,
                padding: '6px 10px',
                borderBottom: '1px solid var(--border-subtle)',
              }}
              onClick={(event) => event.stopPropagation()}
            >
              {controls(() => setFull(false))}
            </div>
            <div
              style={{
                flex: 1,
                minHeight: 0,
                overflow: 'auto',
                display: 'flex',
                alignItems: source ? 'stretch' : 'center',
                justifyContent: 'center',
                padding: 24,
              }}
              className="haru-mermaid-scroll"
              onClick={(event) => event.stopPropagation()}
            >
              {source ? (
                <pre
                  style={{
                    margin: 0,
                    width: '100%',
                    maxWidth: 1100,
                    color: 'var(--text-dim)',
                    fontFamily: 'var(--font-mono)',
                    fontSize: 'var(--font-sm)',
                    lineHeight: 1.6,
                    whiteSpace: 'pre-wrap',
                  }}
                >
                  {code.trim()}
                </pre>
              ) : svg ? (
                <div style={{ width: '100%', height: '100%', maxWidth: 1600 }}>
                  <DiagramCanvas svg={svg} fullscreen />
                </div>
              ) : (
                diagram
              )}
            </div>
          </div>,
          document.body,
        )}
    </div>
  );
}

const btnStyle: React.CSSProperties = {
  display: 'inline-flex',
  alignItems: 'center',
  gap: 4,
  padding: '3px 6px',
  border: 'none',
  borderRadius: 5,
  background: 'transparent',
  color: 'var(--text-dim)',
  fontFamily: 'var(--font-sans)',
  fontSize: 'var(--font-3xs)',
  cursor: 'pointer',
};
