import { ChatCircleDotsIcon, CursorIcon, XIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import {
  emitPrototypeSelection,
  type ComponentElementSelection,
  type PrototypeSelectionDetail,
} from '../../../lib/api/componentInspector';

export interface InspectorChipProps {
  frameTitle: string;
  componentId?: string | null;
  componentName?: string | null;
  location?: string;
  selection: ComponentElementSelection;
  onAttach: (detail: PrototypeSelectionDetail) => void;
  onClear: () => void;
}

/**
 * Floating element context from the inspect tool. Attaching reuses the
 * existing selection channel: `emitPrototypeSelection` publishes the
 * structured detail on `haru:prototype-selection` (and the composer quote),
 * and the chat drawer picks it up as context. It never sends anything.
 */
export default function InspectorChip({
  frameTitle,
  componentId,
  componentName,
  location,
  selection,
  onAttach,
  onClear,
}: InspectorChipProps) {
  const title = componentName || componentId || frameTitle;
  const detail = selection.textPreview || selection.text;
  return (
    <div className="hp-inspector" role="status" aria-label="Selected element">
      <span className="hp-inspector-icon" aria-hidden="true">
        <PhosphorIcon icon={CursorIcon} size={13} strokeWidth={1.8} color="var(--accent)" />
      </span>
      <div className="hp-inspector-copy">
        <span className="hp-inspector-title" title={title}>
          {title}
        </span>
        <code className="hp-inspector-selector" title={selection.selector}>
          {selection.selector}
        </code>
        {detail && <span className="hp-inspector-text">“{detail}”</span>}
      </div>
      <button
        type="button"
        className="hp-inspector-action"
        onClick={() => onAttach(emitPrototypeSelection(title, location, selection))}
        aria-label="Attach selected element to chat"
      >
        <PhosphorIcon icon={ChatCircleDotsIcon} size={12} strokeWidth={1.8} color="currentColor" />
        Attach
      </button>
      <button
        type="button"
        className="hp-icon-btn"
        onClick={onClear}
        aria-label="Clear element selection"
      >
        <PhosphorIcon icon={XIcon} size={12} strokeWidth={1.9} color="currentColor" />
      </button>
    </div>
  );
}
