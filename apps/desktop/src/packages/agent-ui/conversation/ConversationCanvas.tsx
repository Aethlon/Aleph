import type { ReactNode } from 'react';
import { ChatCircleDotsIcon, WarningCircleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { Loader } from '../../../packages/motion';
import { StateBlock } from '../../ui/patterns/StateBlock';
import '../agent-ui-controls.css';

/**
 * ConversationCanvas — the shared, borderless frame for a conversation body.
 *
 * It owns no loop state: the host passes the transcript, composer and optional
 * aside. Canvas only decides how the three loading / empty / error states look,
 * so every surface shows the same honest placeholder instead of a blank box.
 * An error always keeps the existing children visible underneath it.
 */
export interface ConversationCanvasProps {
  children?: ReactNode;
  /** Slim row above the body (thread title, breadcrumb, run chip). */
  header?: ReactNode;
  /** Composer or queue row. */
  footer?: ReactNode;
  /** Optional right-hand context column. */
  aside?: ReactNode;
  label?: string;
  loading?: boolean;
  loadingLabel?: string;
  error?: string | null;
  onRetry?: () => void;
  empty?: boolean;
  emptyState?: ReactNode;
  emptyHint?: string;
  className?: string;
}

export default function ConversationCanvas({
  children,
  header,
  footer,
  aside,
  label = 'Conversation',
  loading = false,
  loadingLabel = 'Loading conversation…',
  error = null,
  onRetry,
  empty = false,
  emptyState,
  emptyHint,
  className,
}: ConversationCanvasProps) {
  const hasChildren = children !== undefined && children !== null;
  const showBusy = loading && !hasChildren;

  return (
    <section
      className={`haru-au haru-au-canvas${className ? ` ${className}` : ''}`}
      aria-label={label}
      aria-busy={loading || undefined}
    >
      {header ? <div className="haru-au-canvas-head">{header}</div> : null}

      <div className="haru-au-canvas-main">
        <div className="haru-au-canvas-body">
          {error ? (
            <StateBlock
              tone="error"
              icon={<PhosphorIcon icon={WarningCircleIcon} size={16} strokeWidth={1.8} color="currentColor" />}
              sentence={error}
              action={
                onRetry ? (
                  <button type="button" className="haru-au-btn" data-variant="solid" onClick={onRetry}>
                    Retry
                  </button>
                ) : undefined
              }
            />
          ) : null}

          {showBusy ? (
            <StateBlock
              busy
              icon={<PhosphorIcon icon={ChatCircleDotsIcon} size={16} strokeWidth={1.5} color="currentColor" />}
              sentence={loadingLabel}
            />
          ) : empty && !hasChildren ? (
            emptyState ?? (
              <StateBlock
                icon={<PhosphorIcon icon={ChatCircleDotsIcon} size={16} strokeWidth={1.5} color="currentColor" />}
                sentence="Nothing here yet."
                hint={emptyHint}
              />
            )
          ) : (
            children
          )}

          {loading && hasChildren ? (
            <div className="haru-au-canvas-loading" role="status" aria-live="polite">
              <Loader size={3} gap={2} style={{ color: 'var(--accent)' }} />
              <span>{loadingLabel}</span>
            </div>
          ) : null}
        </div>

        {aside ? <div className="haru-au-canvas-aside haru-au-scroll">{aside}</div> : null}
      </div>

      {footer ? <div className="haru-au-canvas-foot">{footer}</div> : null}
    </section>
  );
}
