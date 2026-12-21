import { useMemo } from 'react';
import { XIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import type { ConversationItem } from '../conversations/useConversations';
import { extractAttachmentDisplay } from './attachmentDisplay';

/**
 * SplitPicker - the right pane before a second session is chosen. It is
 * deliberately a plain list on the pane surface (no nested card): the header
 * carries the close affordance and each row is one full-width button.
 */

export interface SplitPickerProps {
  conversations: ConversationItem[];
  /** The thread already shown on the left; a split never shows it twice. */
  excludeThreadId?: string | null;
  onPick: (threadId: string) => void;
  onClose: () => void;
}

function projectLabel(dir: string): string {
  return dir.split(/[\\/]/).filter(Boolean).pop() || 'Session';
}

function conversationTitle(item: ConversationItem): string {
  const clean = extractAttachmentDisplay(item.title).text;
  if (clean) return clean;
  return item.title.trim() ? 'Image prompt' : 'Untitled conversation';
}

export default function SplitPicker({
  conversations,
  excludeThreadId,
  onPick,
  onClose,
}: SplitPickerProps) {
  const items = useMemo(() => {
    const seen = new Set<string>();
    return [...conversations]
      .sort((a, b) => b.startedAtMs - a.startedAtMs)
      .filter((item) => item.threadId !== excludeThreadId)
      .filter((item) => {
        if (seen.has(item.threadId)) return false;
        seen.add(item.threadId);
        return true;
      });
  }, [conversations, excludeThreadId]);

  return (
    <div className="haw-split-picker">
      <header className="haw-split-picker-head">
        <span className="haw-split-picker-title">Choose a session</span>
        <button
          type="button"
          className="haw-icon-btn"
          title="Close split pane"
          aria-label="Close split pane"
          data-tip="Close split pane"
          onClick={onClose}
        >
          <PhosphorIcon icon={XIcon} size={17} strokeWidth={1.7} color="currentColor" />
        </button>
      </header>
      <div className="haw-split-picker-body">
        <p className="haw-split-picker-hint">Open a second conversation beside this one.</p>
        {items.length === 0 ? (
          <p className="haw-split-picker-empty">No other sessions yet.</p>
        ) : (
          <ul className="haw-split-picker-list">
            {items.map((item) => (
              <li key={item.threadId}>
                <button
                  type="button"
                  className="haw-split-picker-item"
                  onClick={() => onPick(item.threadId)}
                >
                  <span className="haw-split-picker-item-title">{conversationTitle(item)}</span>
                  <span className="haw-split-picker-item-meta">
                    {projectLabel(item.dir)}
                    {item.running ? ' · running' : item.pending ? ' · queued' : ''}
                  </span>
                </button>
              </li>
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}
