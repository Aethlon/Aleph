import { useEffect, useMemo, useState } from 'react';
import {
  ArrowSquareOutIcon,
  BrowserIcon,
  WarningCircleIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { Loader } from '../../../packages/motion';
import {
  classifyImageSource,
  externalImageLabel,
  type ImageSourceInfo,
} from '../../markdown/imageSource';
import '../agent-ui-controls.css';

/**
 * BrowserScreenshot — an inline browser capture under its tool line.
 *
 * It obeys the shared chat image policy instead of loading whatever the model
 * wrote: inline raster data URLs and same-document blob URLs render; local files
 * are only offered to the file viewer; remote URLs are never auto-loaded (that
 * would leak the reader's IP) and are an explicit open action; SVG/HTML and
 * every other scheme are refused with the policy's own reason.
 */
export interface BrowserScreenshotProps {
  src?: string | null;
  alt?: string;
  baseDir?: string | null;
  caption?: string | null;
  maxHeight?: number;
  onOpenExternal?: (url: string) => void;
  onOpenLocal?: (path: string) => void;
  className?: string;
}

type LoadState = 'loading' | 'loaded' | 'error';

export default function BrowserScreenshot({
  src,
  alt = 'Browser screenshot',
  baseDir = null,
  caption,
  maxHeight = 360,
  onOpenExternal,
  onOpenLocal,
  className,
}: BrowserScreenshotProps) {
  const [load, setLoad] = useState<LoadState>('loading');
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    setLoad('loading');
    setAttempt(0);
  }, [src]);

  const info: ImageSourceInfo | null = useMemo(
    () => (src && src.trim() ? classifyImageSource(src, baseDir) : null),
    [src, baseDir],
  );

  const frameStyle = { maxHeight, position: 'relative' as const };

  if (!info) {
    return (
      <figure className={`haru-au haru-au-figure${className ? ` ${className}` : ''}`}>
        <div className="haru-au-note">
          <PhosphorIcon icon={BrowserIcon} size={13} strokeWidth={1.7} color="currentColor" />
          <span className="haru-au-note-body">No screenshot captured.</span>
        </div>
      </figure>
    );
  }

  if (info.kind === 'inline' || info.kind === 'blob') {
    return (
      <figure className={`haru-au haru-au-figure${className ? ` ${className}` : ''}`}>
        <div className="haru-au-figure-frame" style={frameStyle}>
          {load !== 'loaded' ? (
            <div
              className="haru-au-inline"
              role="status"
              aria-live="polite"
              style={{ padding: '14px 10px', color: 'var(--text-dim)', fontSize: 'var(--font-2xs)' }}
            >
              {load === 'loading' ? (
                <>
                  <Loader size={3} gap={2} style={{ color: 'var(--accent)' }} />
                  <span>Loading screenshot…</span>
                </>
              ) : (
                <>
                  <PhosphorIcon
                    icon={WarningCircleIcon}
                    size={13}
                    strokeWidth={1.8}
                    color="var(--error)"
                  />
                  <span>Screenshot could not be displayed.</span>
                  <button
                    type="button"
                    className="haru-au-btn haru-au-btn--sm"
                    onClick={() => {
                      setLoad('loading');
                      setAttempt((value) => value + 1);
                    }}
                  >
                    Retry
                  </button>
                </>
              )}
            </div>
          ) : null}
          <img
            key={`${info.src}-${attempt}`}
            src={info.src}
            alt={alt}
            loading="lazy"
            draggable={false}
            onLoad={() => setLoad('loaded')}
            onError={() => setLoad('error')}
            style={{
              maxHeight,
              maxWidth: '100%',
              ...(load === 'loaded'
                ? {}
                : { position: 'absolute', width: 1, height: 1, opacity: 0, pointerEvents: 'none' }),
            }}
          />
        </div>
        {caption ? <figcaption className="haru-au-figure-caption">{caption}</figcaption> : null}
      </figure>
    );
  }

  if (info.kind === 'external') {
    const label = externalImageLabel(info.externalUrl ?? src ?? '');
    return (
      <figure className={`haru-au haru-au-figure${className ? ` ${className}` : ''}`}>
        <div className="haru-au-note" data-tone="warning">
          <PhosphorIcon icon={BrowserIcon} size={13} strokeWidth={1.7} color="currentColor" />
          <span className="haru-au-note-body">
            <strong>Remote screenshot not loaded</strong>
            {label} is not fetched automatically. Open it only if you trust the source.
          </span>
          {onOpenExternal ? (
            <button
              type="button"
              className="haru-au-btn haru-au-btn--sm"
              onClick={() => onOpenExternal(info.externalUrl ?? '')}
            >
              <PhosphorIcon icon={ArrowSquareOutIcon} size={11} strokeWidth={1.8} color="currentColor" />
              Open
            </button>
          ) : (
            <a
              className="haru-au-btn haru-au-btn--sm"
              href={info.externalUrl}
              target="_blank"
              rel="noopener noreferrer"
            >
              <PhosphorIcon icon={ArrowSquareOutIcon} size={11} strokeWidth={1.8} color="currentColor" />
              Open
            </a>
          )}
        </div>
      </figure>
    );
  }

  if (info.kind === 'local') {
    return (
      <figure className={`haru-au haru-au-figure${className ? ` ${className}` : ''}`}>
        <div className="haru-au-note">
          <PhosphorIcon icon={BrowserIcon} size={13} strokeWidth={1.7} color="currentColor" />
          <span className="haru-au-note-body">
            <strong>Local screenshot</strong>
            <span className="haru-au-mono" style={{ fontSize: 'var(--font-3xs)', wordBreak: 'break-all' }}>
              {info.path}
            </span>
          </span>
          {onOpenLocal && info.path ? (
            <button
              type="button"
              className="haru-au-btn haru-au-btn--sm"
              onClick={() => onOpenLocal(info.path as string)}
            >
              Open
            </button>
          ) : null}
        </div>
        {caption ? <figcaption className="haru-au-figure-caption">{caption}</figcaption> : null}
      </figure>
    );
  }

  return (
    <figure className={`haru-au haru-au-figure${className ? ` ${className}` : ''}`}>
      <div className="haru-au-note" data-tone="warning">
        <PhosphorIcon icon={WarningCircleIcon} size={13} strokeWidth={1.8} color="currentColor" />
        <span className="haru-au-note-body">
          <strong>{info.title ?? 'Screenshot not shown'}</strong>
          {info.reason ?? 'This image source is not supported.'}
        </span>
      </div>
    </figure>
  );
}
