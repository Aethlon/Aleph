import { useEffect, useRef } from 'react';
import {
  ChatCircleDotsIcon,
  CheckIcon,
  PaintBrushIcon,
  WarningCircleIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import type { ComponentInfo } from '../../../lib/api/components';
import type { CanvasFrame } from '../model/types';

export type ComponentListStatus = 'loading' | 'ready' | 'error';

export interface ComponentPickerProps {
  open: boolean;
  frame: CanvasFrame | null;
  components: readonly ComponentInfo[];
  status: ComponentListStatus;
  error: string | null;
  onRetry: () => void;
  onPick: (componentId: string | null) => void;
  onClose: () => void;
  onCreate: () => void;
}

/**
 * Assign one component to a frame. The list is the project's real
 * `.haru/components` catalogue; unavailable backends keep their Retry instead
 * of showing an empty list that looks like "nothing exists".
 */
export default function ComponentPicker({
  open,
  frame,
  components,
  status,
  error,
  onRetry,
  onPick,
  onClose,
  onCreate,
}: ComponentPickerProps) {
  const panelRef = useRef<HTMLDivElement | null>(null);
  const restoreRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    if (!open) return;
    restoreRef.current =
      document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const timer = window.setTimeout(() => {
      panelRef.current
        ?.querySelector<HTMLElement>('button:not([disabled])')
        ?.focus();
    }, 0);
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      event.preventDefault();
      event.stopPropagation();
      onClose();
    };
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      window.clearTimeout(timer);
      document.removeEventListener('keydown', onKeyDown, true);
      const previous = restoreRef.current;
      if (previous && document.contains(previous)) previous.focus();
    };
  }, [open, onClose]);

  if (!open) return null;

  return (
    <div className="hp-picker-layer">
      <div className="hp-picker-scrim" onClick={onClose} aria-hidden="true" />
      <div
        ref={panelRef}
        className="hp-picker"
        role="menu"
        aria-label={frame ? `Choose a component for ${frame.title}` : 'Choose a component'}
      >
        <div className="hp-picker-head">
          <span className="hp-picker-title">
            <PhosphorIcon icon={PaintBrushIcon} size={13} strokeWidth={1.7} color="currentColor" />
            {frame?.title ?? 'Frame'}
          </span>
          <span className="hp-picker-sub">One component per frame</span>
        </div>

        <div className="hp-picker-list">
          {status === 'loading' && (
            <div className="hp-picker-loading" role="status" aria-label="Loading components">
              <span className="hp-skeleton" />
              <span className="hp-skeleton" />
              <span className="hp-skeleton" />
            </div>
          )}

          {status === 'error' && (
            <div className="hp-picker-state" role="alert">
              <PhosphorIcon icon={WarningCircleIcon} size={18} strokeWidth={1.5} color="var(--warning)" />
              <strong>Components are unavailable</strong>
              <span>{error || 'The component list could not be read.'}</span>
              <button type="button" className="hp-btn-primary" onClick={onRetry}>
                Retry
              </button>
            </div>
          )}

          {status === 'ready' && components.length === 0 && (
            <div className="hp-picker-state">
              <strong>No components yet</strong>
              <span>Ask the agent to create one, or build it in the chat drawer.</span>
            </div>
          )}

          {status === 'ready' &&
            components.map((component) => {
              const active = frame?.componentId === component.id;
              return (
                <button
                  key={component.id}
                  type="button"
                  role="menuitemradio"
                  aria-checked={active}
                  className="hp-menu-item"
                  onClick={() => onPick(component.id)}
                >
                  <span className="hp-menu-item-main">
                    <span className="hp-menu-item-label">{component.name}</span>
                    <span className="hp-menu-item-hint">
                      {component.description || `${component.file_count} file${component.file_count === 1 ? '' : 's'}`}
                    </span>
                  </span>
                  {active && (
                    <PhosphorIcon icon={CheckIcon} size={12} strokeWidth={2} color="var(--accent)" />
                  )}
                </button>
              );
            })}

          {status === 'ready' && frame?.componentId && (
            <button type="button" className="hp-menu-item" onClick={() => onPick(null)}>
              <span className="hp-menu-item-main">
                <span className="hp-menu-item-label">Remove component</span>
                <span className="hp-menu-item-hint">Keep the frame, empty its body</span>
              </span>
            </button>
          )}
        </div>

        <div className="hp-picker-foot">
          <button type="button" className="hp-btn-ghost" onClick={onCreate}>
            <PhosphorIcon icon={ChatCircleDotsIcon} size={12} strokeWidth={1.7} color="currentColor" />
            Ask the agent to create one
          </button>
        </div>
      </div>
    </div>
  );
}
