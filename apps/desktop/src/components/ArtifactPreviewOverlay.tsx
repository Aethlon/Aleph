/**
 * ArtifactPreviewOverlay.tsx
 * Full-screen artifact viewer — Document view only (rendered markdown).
 */
import * as React from 'react';
import { createPortal } from 'react-dom';
import { motion, AnimatePresence } from 'framer-motion';
import { PhosphorIcon } from './PhosphorIcon';
import {
  XIcon as Cancel01Icon,
  ChatCircleDotsIcon as CommentAdd01Icon,
  CopyIcon as Copy01Icon,
  CheckIcon as Tick01Icon,
  TrashIcon as Delete02Icon,
  SquareIcon,
} from '@phosphor-icons/react';
import { openInChat } from '../lib/windowAgent';
import { useArtifactStore, type Artifact } from '../store/artifactStore';
import { FONTS } from './agentic/constants';
import { parseMarkdownForArtifact } from './ArtifactMarkdown';

// ── helpers ───────────────────────────────────────────────────────────────────

function fmtBytes(b: number) {
  if (b < 1024) return `${b} B`;
  if (b < 1024 * 1024) return `${(b / 1024).toFixed(1)} KB`;
  return `${(b / (1024 * 1024)).toFixed(2)} MB`;
}

function fmtDate(ms: number) {
  if (!ms) return '—';
  const d = new Date(ms);
  return (
    d.toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: 'numeric' }) +
    '  ·  ' +
    d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' })
  );
}

function typeColor(t: Artifact['type']) {
  return t === 'plan'
    ? 'var(--accent-purple)'
    : t === 'design'
    ? 'var(--info)'
    : t === 'analysis'
    ? 'var(--success)'
    : 'var(--text-muted)';
}

// ── overlay ───────────────────────────────────────────────────────────────────

interface Props {
  artifact: Artifact;
  content: string | null;
  onClose: () => void;
}

function Overlay({ artifact, content, onClose }: Props) {
  const deleteArtifact = useArtifactStore((s) => s.deleteArtifact);
  const [copied, setCopied] = React.useState(false);
  const [confirmDel, setConfirmDel] = React.useState(false);
  const [isFullscreen, setIsFullscreen] = React.useState(true);

  // Escape key to close
  React.useEffect(() => {
    const h = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', h);
    return () => window.removeEventListener('keydown', h);
  }, [onClose]);

  const copy = React.useCallback(async () => {
    if (!content) return;
    await navigator.clipboard.writeText(content);
    setCopied(true);
    setTimeout(() => setCopied(false), 2000);
  }, [content]);

  const sendToChat = React.useCallback(() => {
    if (!content) return;
    void openInChat({
      text: `Open this ${artifact.type} artifact in the conversation and help me with it.\n\n# ${artifact.title}\n\n${content.slice(0, 24_000)}\n`,
      title: artifact.title,
      source: 'artifact',
    });
    onClose();
  }, [artifact, content, onClose]);

  const del = React.useCallback(async () => {
    if (!confirmDel) {
      setConfirmDel(true);
      setTimeout(() => setConfirmDel(false), 3000);
      return;
    }
    await deleteArtifact(artifact);
    onClose();
  }, [confirmDel, artifact, deleteArtifact, onClose]);

  const rendered = React.useMemo(
    () => (content === null ? null : parseMarkdownForArtifact(content)),
    [content],
  );

  const tc = typeColor(artifact.type);

  return (
    <div
      onClick={(e) => {
        if (e.target === e.currentTarget && !isFullscreen) onClose();
      }}
      style={{
        position: 'fixed',
        inset: 0,
        zIndex: 99999,
        display: 'flex',
        alignItems: 'center',
        justifyContent: 'center',
        background: 'var(--bg-deep)',
        backdropFilter: 'blur(20px)',
        WebkitBackdropFilter: 'blur(20px)',
        padding: isFullscreen ? 0 : '24px 20px',
        boxSizing: 'border-box',
        transition: 'padding 0.2s ease',
      }}
    >
      <motion.div
        initial={{ opacity: 0, scale: 0.98, y: 14 }}
        animate={{ opacity: 1, scale: 1, y: 0 }}
        exit={{ opacity: 0, scale: 0.97, y: 10 }}
        transition={{ duration: 0.22, ease: [0.16, 1, 0.3, 1] }}
        style={{
          position: 'relative',
          width: isFullscreen ? '100vw' : '100%',
          maxWidth: isFullscreen ? '100vw' : 860,
          height: isFullscreen ? '100vh' : 'calc(100vh - 48px)',
          maxHeight: isFullscreen ? '100vh' : 'calc(100vh - 48px)',
          display: 'flex',
          flexDirection: 'column',
          borderRadius: isFullscreen ? 0 : 14,
          background: 'var(--bg-panel, var(--bg-deep))',
          border: isFullscreen ? 'none' : '1px solid var(--border-strong, var(--border))',
          boxShadow: '0 48px 120px var(--bg-deep)',
          overflow: 'hidden',
          fontFamily: FONTS.sans,
          transition: 'all 0.2s ease',
        }}
      >
        {/* ── Header ── */}
        <div
          style={{
            flexShrink: 0,
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: 12,
            padding: '11px 18px',
            borderBottom: '1px solid var(--border, var(--border-subtle))',
            background: 'var(--bg-panel, var(--bg-deep))',
          }}
        >
          {/* Left: type badge + title */}
          <div style={{ display: 'flex', alignItems: 'center', gap: 10, minWidth: 0, flex: 1 }}>
            <span
              style={{
                flexShrink: 0,
                fontSize: 'var(--font-3xs)',
                fontFamily: FONTS.mono,
                letterSpacing: '0.12em',
                textTransform: 'uppercase',
                color: tc,
                background: tc + '18',
                border: `1px solid ${tc}35`,
                padding: '2px 7px',
                borderRadius: 5,
              }}
            >
              {artifact.type}
            </span>
            <span
              style={{
                fontSize: 'var(--font-md)',
                fontWeight: 500,
                color: 'var(--text-main, var(--text-main))',
                overflow: 'hidden',
                textOverflow: 'ellipsis',
                whiteSpace: 'nowrap',
                letterSpacing: '-0.01em',
              }}
            >
              {artifact.title}
            </span>
          </div>

          {/* Right: meta + action buttons */}
          <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexShrink: 0 }}>
            <span
              style={{
                fontSize: 'var(--font-2xs)',
                fontFamily: FONTS.mono,
                color: 'var(--text-dim, var(--text-dim))',
                whiteSpace: 'nowrap',
                marginRight: 4,
              }}
            >
              {fmtBytes(artifact.size ?? 0)} · {fmtDate(artifact.createdAt ?? 0)}
            </span>

            {/* Fullscreen toggle */}
            <IconBtn
              onClick={() => setIsFullscreen(!isFullscreen)}
              label={isFullscreen ? 'Windowed' : 'Fullscreen'}
            >
              <PhosphorIcon icon={SquareIcon} size={11} strokeWidth={1.5} color="currentColor" />
            </IconBtn>

            {/* Open in the agent chat */}
            <IconBtn onClick={sendToChat} label="Open in chat">
              <PhosphorIcon icon={CommentAdd01Icon} size={11} strokeWidth={1.5} color="currentColor" />
            </IconBtn>

            {/* Copy */}
            <IconBtn onClick={copy} label={copied ? 'Copied' : 'Copy'} active={copied} activeColor="var(--success)">
              {copied ? (
                <PhosphorIcon icon={Tick01Icon} size={11} strokeWidth={1.5} color="currentColor" />
              ) : (
                <PhosphorIcon icon={Copy01Icon} size={11} strokeWidth={1.5} color="currentColor" />
              )}
            </IconBtn>

            {/* Delete */}
            <IconBtn onClick={del} label={confirmDel ? 'Confirm?' : 'Delete'} danger active={confirmDel}>
              <PhosphorIcon icon={Delete02Icon} size={11} strokeWidth={1.5} color="currentColor" />
            </IconBtn>

            {/* Close */}
            <button
              onClick={onClose}
              aria-label="Close"
              title="Close (Esc)"
              style={{
                width: 29,
                height: 29,
                borderRadius: 7,
                flexShrink: 0,
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'center',
                background: 'var(--overlay-hover)',
                border: '1px solid var(--border-subtle)',
                color: 'var(--text-muted)',
                cursor: 'pointer',
                transition: 'all 0.15s',
              }}
              onMouseEnter={(e) => {
                e.currentTarget.style.background = 'var(--border)';
                e.currentTarget.style.color = 'var(--text-main)';
              }}
              onMouseLeave={(e) => {
                e.currentTarget.style.background = 'var(--overlay-hover)';
                e.currentTarget.style.color = 'var(--text-muted)';
              }}
            >
              <PhosphorIcon icon={Cancel01Icon} size={13} strokeWidth={1.5} color="currentColor" />
            </button>
          </div>
        </div>

        {/* ── Document body ── */}
        <div
          style={{
            flex: 1,
            minHeight: 0,
            overflowY: 'auto',
            padding: isFullscreen
              ? '44px clamp(32px, 10vw, 180px) 72px'
              : '32px 40px 56px',
            display: 'flex',
            flexDirection: 'column',
            alignItems: 'stretch',
            scrollbarWidth: 'thin',
            scrollbarColor: 'var(--border-subtle) transparent',
          }}
        >
          {content === null ? (
            /* Loading skeleton */
            <div style={{ display: 'flex', flexDirection: 'column', gap: 14, maxWidth: 680 }}>
              {[70, 50, 85, 45, 65, 78, 38].map((w, i) => (
                <motion.div
                  key={i}
                  animate={{ opacity: [0.18, 0.48, 0.18] }}
                  transition={{ duration: 1.6, repeat: Infinity, delay: i * 0.09 }}
                  style={{
                    height: i === 0 ? 22 : 13,
                    borderRadius: 6,
                    background: 'var(--border-subtle)',
                    width: `${w}%`,
                  }}
                />
              ))}
            </div>
          ) : (
            /* Rendered markdown */
            <div
              style={{
                color: 'var(--text-main)',
                fontFamily: FONTS.sans,
                lineHeight: 1.78,
                maxWidth: 720,
                width: '100%',
              }}
            >
              {rendered}
            </div>
          )}
        </div>
      </motion.div>
    </div>
  );
}

// ── shared icon button ────────────────────────────────────────────────────────

function IconBtn({
  children,
  onClick,
  label,
  active,
  activeColor,
  danger,
}: {
  children: React.ReactNode;
  onClick: () => void;
  label: string;
  active?: boolean;
  activeColor?: string;
  danger?: boolean;
}) {
  const color = active
    ? danger
      ? 'var(--error)'
      : (activeColor ?? 'var(--text-main)')
    : danger
    ? 'var(--text-faint)'
    : 'var(--text-muted)';
  const bg = active
    ? danger
      ? 'color-mix(in srgb, var(--error) 10%, transparent)'
      : 'var(--border-subtle)'
    : 'transparent';
  const border = active
    ? danger
      ? '1px solid color-mix(in srgb, var(--error) 30%, transparent)'
      : '1px solid var(--border)'
    : '1px solid var(--border-subtle)';

  return (
    <button
      onClick={onClick}
      style={{
        display: 'flex',
        alignItems: 'center',
        gap: 4,
        padding: '4px 9px',
        borderRadius: 7,
        background: bg,
        border,
        color,
        fontSize: 'var(--font-2xs)',
        fontFamily: FONTS.sans,
        cursor: 'pointer',
        transition: 'all 0.15s',
      }}
      onMouseEnter={(e) => {
        e.currentTarget.style.color = danger ? 'var(--error)' : 'var(--text-main)';
        e.currentTarget.style.borderColor = danger
          ? 'color-mix(in srgb, var(--error) 30%, transparent)'
          : 'var(--border-strong)';
      }}
      onMouseLeave={(e) => {
        e.currentTarget.style.color = color;
        e.currentTarget.style.borderColor = active
          ? danger
            ? 'color-mix(in srgb, var(--error) 30%, transparent)'
            : 'var(--border)'
          : 'var(--border-subtle)';
      }}
    >
      {children}
      <span>{label}</span>
    </button>
  );
}

// ── Portal wrappers ───────────────────────────────────────────────────────────

export function ArtifactPreviewOverlay(props: Props) {
  const el = React.useMemo(() => {
    const d = document.createElement('div');
    d.id = 'artifact-overlay-root';
    return d;
  }, []);

  React.useEffect(() => {
    document.body.appendChild(el);
    return () => {
      document.body.removeChild(el);
    };
  }, [el]);

  return createPortal(<Overlay {...props} />, el);
}

export function ArtifactOverlayPortal() {
  const previewArtifact = useArtifactStore((s) => s.previewArtifact);
  const previewContent = useArtifactStore((s) => s.previewContent);
  const closeArtifact = useArtifactStore((s) => s.closeArtifact);

  return (
    <AnimatePresence>
      {previewArtifact && (
        <ArtifactPreviewOverlay
          artifact={previewArtifact}
          content={previewContent}
          onClose={closeArtifact}
        />
      )}
    </AnimatePresence>
  );
}
