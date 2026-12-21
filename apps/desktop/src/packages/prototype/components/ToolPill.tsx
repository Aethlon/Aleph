import {
  ChatCircleIcon,
  CornersOutIcon,
  CursorIcon,
  FrameCornersIcon,
  HandIcon,
  MagnifyingGlassIcon,
  MinusIcon,
  PlusIcon,
  type Icon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import { TOOL_SHORTCUTS, type Tool } from '../model/types';

export interface ToolDefinition {
  id: Tool;
  label: string;
  icon: Icon;
}

export const TOOL_DEFINITIONS: readonly ToolDefinition[] = [
  { id: 'select', label: 'Select', icon: CursorIcon },
  { id: 'hand', label: 'Hand', icon: HandIcon },
  { id: 'inspect', label: 'Inspect', icon: MagnifyingGlassIcon },
  { id: 'comment', label: 'Comment', icon: ChatCircleIcon },
  { id: 'frame', label: 'Frame', icon: FrameCornersIcon },
];

export interface ToolPillProps {
  tool: Tool;
  onToolChange: (tool: Tool) => void;
  zoom: number;
  onZoomIn: () => void;
  onZoomOut: () => void;
  onFit: () => void;
  onResetZoom: () => void;
  canFit: boolean;
}

/**
 * Floating bottom-centre tool pill: the five canvas tools plus the zoom
 * readout. Icons only, with native-hover tooltips and pressed state; every
 * control is reachable and labelled from the keyboard.
 */
export default function ToolPill({
  tool,
  onToolChange,
  zoom,
  onZoomIn,
  onZoomOut,
  onFit,
  onResetZoom,
  canFit,
}: ToolPillProps) {
  const percent = Math.round(zoom * 100);
  return (
    <div className="hp-pill" role="toolbar" aria-label="Canvas tools">
      <div className="hp-pill-tools" role="group" aria-label="Tools">
        {TOOL_DEFINITIONS.map((entry) => {
          const active = entry.id === tool;
          const shortcut = TOOL_SHORTCUTS[entry.id];
          return (
            <button
              key={entry.id}
              type="button"
              className="hp-pill-btn"
              data-tip={`${entry.label} · ${shortcut}`}
              aria-label={`${entry.label} tool (${shortcut})`}
              aria-pressed={active}
              aria-keyshortcuts={shortcut}
              onClick={() => onToolChange(entry.id)}
            >
              <PhosphorIcon
                icon={entry.icon}
                size={16}
                strokeWidth={1.6}
                color="currentColor"
                filled={active}
              />
            </button>
          );
        })}
      </div>

      <span className="hp-pill-sep" aria-hidden="true" />

      <div className="hp-zoom" role="group" aria-label="Zoom">
        <button
          type="button"
          className="hp-pill-btn"
          data-tip="Zoom out · Ctrl -"
          aria-label="Zoom out"
          onClick={onZoomOut}
        >
          <PhosphorIcon icon={MinusIcon} size={14} strokeWidth={1.7} color="currentColor" />
        </button>
        <button
          type="button"
          className="hp-zoom-value"
          aria-label={`Zoom ${percent} percent. Reset to 100 percent`}
          onClick={onResetZoom}
        >
          {percent}%
        </button>
        <button
          type="button"
          className="hp-pill-btn"
          data-tip="Zoom in · Ctrl +"
          aria-label="Zoom in"
          onClick={onZoomIn}
        >
          <PhosphorIcon icon={PlusIcon} size={14} strokeWidth={1.7} color="currentColor" />
        </button>
        <button
          type="button"
          className="hp-pill-btn"
          data-tip="Fit frames · Ctrl 0"
          aria-label="Fit frames in view"
          disabled={!canFit}
          onClick={onFit}
        >
          <PhosphorIcon icon={CornersOutIcon} size={14} strokeWidth={1.6} color="currentColor" />
        </button>
      </div>
    </div>
  );
}
