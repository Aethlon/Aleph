import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type RefObject } from 'react';
import { tailEllipsis } from './dictationLive';
import './dictation.css';

/**
 * Inline ghost preview of the live dictation partial.
 *
 * It is a decorative mirror layered over the host textarea: the draft text is
 * rendered transparent and only the partial is visible, starting exactly where
 * the draft ends. `pointer-events: none` keeps the textarea fully interactive,
 * so typing, IME and selection keep working while the ghost shows.
 *
 * The ghost is only truthful at the caret when the caret is at the end of the
 * draft, so it hides otherwise. It is never persisted: it lives in the hook's
 * state for the duration of one take.
 */
export function DictationGhost({
  textareaRef,
  value,
  ghost,
  className = '',
  maxChars = 220,
}: {
  textareaRef: RefObject<HTMLTextAreaElement | null>;
  value: string;
  ghost: string;
  /** Mirror class: pass the textarea's own class so font/padding match. */
  className?: string;
  maxChars?: number;
}) {
  const mirrorRef = useRef<HTMLDivElement>(null);
  const [caretAtEnd, setCaretAtEnd] = useState(true);
  const [composing, setComposing] = useState(false);
  const [mirrorStyle, setMirrorStyle] = useState<CSSProperties>({});

  // The mirror must wrap exactly where the textarea wraps. Copying the
  // computed text metrics beats re-declaring every host's font in CSS.
  useLayoutEffect(() => {
    const field = textareaRef.current;
    if (!field) return;
    const style = window.getComputedStyle(field);
    setMirrorStyle({
      fontFamily: style.fontFamily,
      fontSize: style.fontSize,
      fontWeight: style.fontWeight,
      fontStyle: style.fontStyle,
      lineHeight: style.lineHeight,
      letterSpacing: style.letterSpacing,
      padding: style.padding,
      borderWidth: style.borderWidth,
      boxSizing: style.boxSizing as CSSProperties['boxSizing'],
      textAlign: style.textAlign as CSSProperties['textAlign'],
      textIndent: style.textIndent,
      wordBreak: style.wordBreak as CSSProperties['wordBreak'],
      overflowWrap: style.overflowWrap as CSSProperties['overflowWrap'],
      whiteSpace: style.whiteSpace as CSSProperties['whiteSpace'],
      tabSize: style.tabSize,
    });
  }, [textareaRef, value]);

  useEffect(() => {
    const field = textareaRef.current;
    if (!field) return;
    const updateCaret = () => {
      const focused = document.activeElement === field;
      const collapsed = field.selectionStart === field.selectionEnd;
      const atEnd = collapsed && field.selectionStart === field.value.length;
      // An unfocused field has no caret to clash with: show the ghost at the
      // end so dictation started from the mic still gives feedback.
      setCaretAtEnd(!focused || atEnd);
    };
    const onCompositionStart = () => setComposing(true);
    const onCompositionEnd = () => setComposing(false);
    const onScroll = () => {
      const mirror = mirrorRef.current;
      if (!mirror) return;
      mirror.scrollTop = field.scrollTop;
      mirror.scrollLeft = field.scrollLeft;
    };
    updateCaret();
    field.addEventListener('select', updateCaret);
    field.addEventListener('keyup', updateCaret);
    field.addEventListener('click', updateCaret);
    field.addEventListener('input', updateCaret);
    field.addEventListener('focus', updateCaret);
    field.addEventListener('compositionstart', onCompositionStart);
    field.addEventListener('compositionend', onCompositionEnd);
    field.addEventListener('scroll', onScroll);
    return () => {
      field.removeEventListener('select', updateCaret);
      field.removeEventListener('keyup', updateCaret);
      field.removeEventListener('click', updateCaret);
      field.removeEventListener('input', updateCaret);
      field.removeEventListener('focus', updateCaret);
      field.removeEventListener('compositionstart', onCompositionStart);
      field.removeEventListener('compositionend', onCompositionEnd);
      field.removeEventListener('scroll', onScroll);
    };
  }, [textareaRef, value]);

  const visible = ghost.trim().length > 0 && caretAtEnd && !composing;
  if (!visible) return null;

  return (
    <div
      ref={mirrorRef}
      className={`haru-dictation-ghost ${className}`.trim()}
      style={mirrorStyle}
      aria-hidden="true"
    >
      <span className="haru-dictation-ghost-context">{value}</span>
      <span className="haru-dictation-ghost-text">
        {tailEllipsis(ghost, maxChars)}
        <span className="haru-dictation-ghost-caret" />
      </span>
    </div>
  );
}
