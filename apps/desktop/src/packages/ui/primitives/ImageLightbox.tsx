import { useEffect, useState } from 'react';
import { createPortal } from 'react-dom';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import {
  PlusIcon as Add01Icon,
  XIcon as Cancel01Icon,
  MinusIcon as MinusSignIcon,
  ArrowClockwiseIcon as RefreshIcon,
} from '@phosphor-icons/react';
import './image-lightbox.css';

/**
 * Full-screen image viewer for chat screenshots and attachments.
 * Zoom is the CSS `zoom` property on purpose: it grows the layout box, so the
 * overlay can pan the enlarged image with ordinary scrolling.
 */
export default function ImageLightbox({
  src,
  alt,
  onClose,
}: {
  src: string;
  alt: string;
  onClose: () => void;
}) {
  const [zoom, setZoom] = useState(1);

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') onClose();
      if (event.key === '+' || event.key === '=') setZoom((z) => Math.min(4, z + 0.25));
      if (event.key === '-') setZoom((z) => Math.max(0.5, z - 0.25));
      if (event.key === '0') setZoom(1);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);

  return createPortal(
    <div className="haru-lightbox" role="dialog" aria-modal="true" aria-label={alt} onClick={onClose}>
      <div className="haru-lightbox-bar" onClick={(event) => event.stopPropagation()}>
        <button type="button" onClick={() => setZoom((z) => Math.max(0.5, z - 0.25))} aria-label="Zoom out">
          <PhosphorIcon icon={MinusSignIcon} size={15} strokeWidth={1.9} color="currentColor" />
        </button>
        <span className="haru-lightbox-zoom">{Math.round(zoom * 100)}%</span>
        <button type="button" onClick={() => setZoom((z) => Math.min(4, z + 0.25))} aria-label="Zoom in">
          <PhosphorIcon icon={Add01Icon} size={15} strokeWidth={1.9} color="currentColor" />
        </button>
        <button type="button" onClick={() => setZoom(1)} aria-label="Fit to screen">
          <PhosphorIcon icon={RefreshIcon} size={14} strokeWidth={1.8} color="currentColor" />
        </button>
        <button type="button" onClick={onClose} aria-label="Close image">
          <PhosphorIcon icon={Cancel01Icon} size={15} strokeWidth={2} color="currentColor" />
        </button>
      </div>
      <div className="haru-lightbox-stage" onClick={(event) => event.stopPropagation()}>
        <img src={src} alt={alt} style={{ zoom }} draggable={false} />
      </div>
    </div>,
    document.body,
  );
}
