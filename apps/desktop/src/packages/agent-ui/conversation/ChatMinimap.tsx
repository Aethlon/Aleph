import { useEffect, useRef, useState, type RefObject } from 'react';
import { createPortal } from 'react-dom';

export interface ChatMinimapMessage {
  key: string;
  text: string;
  reply?: string;
  timestamp?: number;
}

export default function ChatMinimap({
  messages,
  scrollRef,
  onJump,
}: {
  messages: ChatMinimapMessage[];
  scrollRef: RefObject<HTMLDivElement | null>;
  onJump: (key: string) => void;
}) {
  const [current, setCurrent] = useState<string>();
  const [preview, setPreview] = useState<{ message: ChatMinimapMessage; top: number; right: number }>();
  const railRef = useRef<HTMLDivElement>(null);
  const pointerMode = useRef(false);

  useEffect(() => {
    const scroll = scrollRef.current;
    if (!scroll || !messages.length) return;
    const keys = new Set(messages.map(({ key }) => key));
    const targets = Array.from(scroll.querySelectorAll<HTMLElement>('[data-thread-key]'))
      .filter((node) => keys.has(node.dataset.threadKey ?? ''));
    let frame: number | undefined;

    const refresh = () => {
      frame = undefined;
      if (!targets.length) {
        setCurrent(undefined);
        return;
      }
      const marker = scroll.getBoundingClientRect().top + scroll.clientHeight * 0.55;
      let low = 0;
      let high = targets.length;
      while (low < high) {
        const middle = Math.floor((low + high) / 2);
        if (targets[middle].getBoundingClientRect().top <= marker) low = middle + 1;
        else high = middle;
      }
      const atEnd = scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight <= 2;
      setCurrent(targets[atEnd ? targets.length - 1 : Math.max(0, low - 1)].dataset.threadKey);
    };
    const schedule = () => { frame ??= requestAnimationFrame(refresh); };
    refresh();
    scroll.addEventListener('scroll', schedule, { passive: true });
    window.addEventListener('resize', schedule);
    return () => {
      if (frame !== undefined) cancelAnimationFrame(frame);
      scroll.removeEventListener('scroll', schedule);
      window.removeEventListener('resize', schedule);
    };
  }, [messages, scrollRef]);

  useEffect(() => {
    if (!current || pointerMode.current) return;
    const rail = railRef.current;
    const item = rail?.querySelector<HTMLElement>('[aria-current="location"]');
    if (!rail || !item) return;
    const { top, bottom } = item.getBoundingClientRect();
    const bounds = rail.getBoundingClientRect();
    if (top < bounds.top) rail.scrollTop += top - bounds.top;
    else if (bottom > bounds.bottom) rail.scrollTop += bottom - bounds.bottom;
  }, [current]);

  if (!messages.length) return null;

  const focusIndex = messages.findIndex((message) => message.key === (preview?.message.key ?? current));

  const showPreview = (message: ChatMinimapMessage, element: HTMLElement) => {
    const rect = element.getBoundingClientRect();
    setPreview({
      message,
      top: Math.max(12, Math.min(window.innerHeight - 132, rect.top + rect.height / 2 - 48)),
      right: Math.min(window.innerWidth - 100, window.innerWidth - rect.left + 8),
    });
  };

  return (
    <nav
      className="haw-chat-minimap"
      aria-label="Message navigation"
      onPointerLeave={() => {
        pointerMode.current = false;
        setPreview(undefined);
      }}
    >
      <div ref={railRef} className="haw-chat-minimap-bars" onScroll={() => setPreview(undefined)}>
        {messages.map((message, index) => (
          <button
            key={message.key}
            type="button"
            className="haw-chat-minimap-bar"
            data-distance={focusIndex < 0 ? undefined : Math.min(3, Math.abs(index - focusIndex))}
            aria-label={`Jump to message ${index + 1}: ${message.text.slice(0, 70)}`}
            aria-current={current === message.key ? 'location' : undefined}
            onPointerEnter={(event) => {
              if (event.pointerType === 'touch') return;
              pointerMode.current = true;
              showPreview(message, event.currentTarget);
            }}
            onFocus={(event) => showPreview(message, event.currentTarget)}
            onBlur={() => setPreview(undefined)}
            onKeyDown={(event) => {
              const buttons = railRef.current?.querySelectorAll('button');
              if (!buttons) return;
              const next = {
                ArrowUp: index - 1,
                ArrowDown: index + 1,
                Home: 0,
                End: buttons.length - 1,
              }[event.key];
              if (next === undefined) return;
              event.preventDefault();
              buttons[Math.max(0, Math.min(buttons.length - 1, next))]?.focus();
            }}
            onClick={() => {
              onJump(message.key);
              setPreview(undefined);
            }}
          />
        ))}
      </div>
      {preview && createPortal(
        <div
          className="haw-chat-minimap-preview"
          style={{ top: preview.top, right: preview.right }}
          aria-hidden="true"
        >
          <strong className="haw-chat-minimap-title">{preview.message.text}</strong>
          {preview.message.reply && <p className="haw-chat-minimap-reply">{preview.message.reply}</p>}
        </div>,
        document.body,
      )}
    </nav>
  );
}
