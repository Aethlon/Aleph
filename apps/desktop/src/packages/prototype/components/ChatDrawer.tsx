import { useEffect, useRef, useState } from 'react';
import {
  ArrowUpIcon,
  CaretDownIcon,
  ChatCircleDotsIcon,
  StopIcon,
  XIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../../components/PhosphorIcon';
import ThreadTranscript from '../../../components/agentic/thread/ThreadTranscript';
import ComposerTextarea from '../../agent-ui/composer/ComposerTextarea';
import { useCanonicalThread } from '../../../lib/agent/thread/useCanonicalThread';

export interface ChatSeed {
  text: string;
  nonce: number;
}

export interface ChatDrawerProps {
  open: boolean;
  onClose: () => void;
  projectDir: string | null;
  /** `<prototype-context>` block attached to whatever is sent. */
  contextText: string;
  seed: ChatSeed | null;
}

/**
 * Right-side chat drawer scoped to the prototype canvas.
 *
 * It is the canonical thread for the project (`useCanonicalThread`) rendered
 * with the shared transcript and composer field. The canvas context rides as an
 * attached block, never as a message: opening the drawer or seeding it writes a
 * draft only, and nothing is sent until the person submits.
 */
export default function ChatDrawer({
  open,
  onClose,
  projectDir,
  contextText,
  seed,
}: ChatDrawerProps) {
  const thread = useCanonicalThread(projectDir);
  const [draft, setDraft] = useState('');
  const [sending, setSending] = useState(false);
  const [contextOpen, setContextOpen] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const lastSeedRef = useRef(0);

  useEffect(() => {
    if (!seed || seed.nonce === lastSeedRef.current) return;
    lastSeedRef.current = seed.nonce;
    setDraft(seed.text);
  }, [seed]);

  useEffect(() => {
    if (!open) setContextOpen(false);
  }, [open]);

  const submit = async () => {
    const text = draft.trim();
    if (!text || sending) return;
    const payload = contextText ? `${contextText}\n\n${text}` : text;
    setSending(true);
    setSendError(null);
    try {
      const result = await thread.send(payload);
      if (result.ok) setDraft('');
      else setSendError(result.error ?? 'The message could not be sent.');
    } finally {
      setSending(false);
    }
  };

  const contextLine =
    contextText
      .split('\n')
      .map((line) => line.trim())
      .find((line) => line && !line.startsWith('<')) ?? '';

  return (
    <aside
      id="hp-chat-drawer"
      className={`hp-chat${open ? ' is-open' : ''}`}
      aria-label="Prototype chat"
      aria-hidden={!open}
      inert={!open}
    >
      <header className="hp-chat-head">
        <span className="hp-chat-title">
          <PhosphorIcon icon={ChatCircleDotsIcon} size={14} strokeWidth={1.6} color="var(--accent)" />
          Prototype chat
        </span>
        <button
          type="button"
          className="hp-icon-btn"
          onClick={onClose}
          aria-label="Close prototype chat"
        >
          <PhosphorIcon icon={XIcon} size={13} strokeWidth={1.9} color="currentColor" />
        </button>
      </header>

      {contextText && (
        <div className="hp-chat-context">
          <button
            type="button"
            className="hp-chat-context-toggle"
            aria-expanded={contextOpen}
            onClick={() => setContextOpen((value) => !value)}
          >
            <span className="hp-chat-context-dot" aria-hidden="true" />
            <span className="hp-chat-context-label">Canvas context attached</span>
            <span className="hp-chat-context-line" title={contextLine}>
              {contextLine}
            </span>
            <PhosphorIcon
              icon={CaretDownIcon}
              size={10}
              strokeWidth={1.9}
              color="currentColor"
              style={{ transform: contextOpen ? 'rotate(180deg)' : undefined }}
            />
          </button>
          {contextOpen && <pre className="hp-chat-context-body">{contextText}</pre>}
        </div>
      )}

      <div className="hp-chat-transcript">
        <ThreadTranscript
          thread={thread}
          onPickThread={() => thread.selectThread(thread.threads[0]?.threadId ?? null)}
          onNewThread={thread.startNewThread}
        />
      </div>

      {sendError && (
        <div className="hp-chat-error" role="alert">
          {sendError}
        </div>
      )}

      <div className="hp-chat-composer">
        <ComposerTextarea
          value={draft}
          onChange={setDraft}
          onSubmit={() => void submit()}
          disabled={!projectDir || sending}
          busy={thread.running}
          placeholder={projectDir ? 'Ask about this prototype…' : 'Open a project to chat'}
          ariaLabel="Prototype chat message"
          minRows={2}
          maxHeight={180}
        />
        {thread.running ? (
          <button
            type="button"
            className="hp-chat-send is-stop"
            aria-label="Stop the run"
            onClick={() => void thread.stop()}
          >
            <PhosphorIcon icon={StopIcon} size={13} strokeWidth={1.9} color="currentColor" />
          </button>
        ) : (
          <button
            type="button"
            className="hp-chat-send"
            aria-label="Send message"
            disabled={!draft.trim() || sending || !projectDir}
            onClick={() => void submit()}
          >
            <PhosphorIcon icon={ArrowUpIcon} size={13} strokeWidth={2} color="currentColor" />
          </button>
        )}
      </div>
    </aside>
  );
}
