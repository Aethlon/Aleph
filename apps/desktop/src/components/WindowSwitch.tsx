import { useState } from 'react';
import { ChatCircleDotsIcon, CodeIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from './PhosphorIcon';
import {
  openAgentWindow,
  openMainWindow,
  openProjectInMainWindow,
  type OpenProjectPayload,
} from '../lib/windowAgent';
import './window-switch.css';

export type HaruSurface = 'agent' | 'ide';

export interface WindowSwitchProps {
  /** Window this switch is rendered in. It is marked as current, not a button. */
  current: HaruSurface;
  /**
   * Project offered to an IDE that is still on its empty hub. An already-open
   * workspace is only raised and keeps its project, tabs and unsaved buffers.
   */
  ideProject?: OpenProjectPayload | null;
  /** Optional local failure channel for surfaces without the toast host. */
  onError?: (message: string) => void;
  className?: string;
}

/**
 * The Agent window ⇄ IDE counterpart control.
 *
 * Icon-only at every width, so the chrome does not spend words on navigation.
 * Both shells render the same two slots in the same order. The window you are
 * in is a non-interactive current marker; the other slot is the destination
 * button. Clicking it focuses or launches that window through
 * `lib/windowAgent` - no window is hidden or closed, so the other window's
 * tabs, unsaved files and running sessions stay where they were.
 */
export default function WindowSwitch({
  current,
  ideProject,
  onError,
  className,
}: WindowSwitchProps) {
  const [opening, setOpening] = useState<HaruSurface | null>(null);

  const open = async (target: HaruSurface) => {
    if (target === current || opening) return;
    setOpening(target);
    try {
      const ok =
        target === 'ide'
          ? ideProject
            ? await openProjectInMainWindow({ ...ideProject, ifEmpty: true })
            : await openMainWindow()
          : await openAgentWindow();
      if (!ok) {
        onError?.(
          target === 'agent'
            ? 'Could not open the agent window.'
            : 'Could not open the IDE window.',
        );
      }
    } finally {
      setOpening(null);
    }
  };

  const agentCurrent = current === 'agent';
  const ideCurrent = current === 'ide';

  return (
    <div
      className={`haru-window-switch${className ? ` ${className}` : ''}`}
      role="group"
      aria-label="Switch window"
    >
      {agentCurrent ? (
        <span
          className="haru-window-switch-item is-current"
          aria-current="page"
          title="Current window: Agent"
        >
          <PhosphorIcon
            icon={ChatCircleDotsIcon}
            size={15}
            strokeWidth={1.5}
            color="currentColor"
            filled
          />
        </span>
      ) : (
        <button
          type="button"
          className="haru-window-switch-item"
          title="Switch to the agent window"
          aria-label="Switch to the agent window"
          disabled={opening !== null}
          aria-busy={opening === 'agent' || undefined}
          onClick={() => void open('agent')}
        >
          <PhosphorIcon
            icon={ChatCircleDotsIcon}
            size={15}
            strokeWidth={1.5}
            color="currentColor"
          />
        </button>
      )}

      {ideCurrent ? (
        <span
          className="haru-window-switch-item is-current"
          aria-current="page"
          title="Current window: IDE"
        >
          <PhosphorIcon icon={CodeIcon} size={15} strokeWidth={1.5} color="currentColor" filled />
        </span>
      ) : (
        <button
          type="button"
          className="haru-window-switch-item"
          title="Switch to the IDE"
          aria-label="Switch to the IDE"
          disabled={opening !== null}
          aria-busy={opening === 'ide' || undefined}
          onClick={() => void open('ide')}
        >
          <PhosphorIcon icon={CodeIcon} size={15} strokeWidth={1.5} color="currentColor" />
        </button>
      )}
    </div>
  );
}
