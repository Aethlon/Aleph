// Debug Console - bottom-dock pane wired to the DAP debug store.
// Shows the session's stdout/stderr scrollback plus a REPL row (Enter
// evaluates via dap_evaluate context:'repl'). Auto-scrolls to bottom unless
// the user scrolled up. Idle state explains how to start debugging.
//
// It shares its vocabulary with the rail panel on purpose: the header is the
// SAME session-state strip (`haru-debug-status` + `debugVocabulary.tsx`) and the
// idle state is the SAME icon+sentence+action block, so the panel and the
// console cannot describe one session two different ways. That is also what
// answers "is anything running?" without looking away from the scrollback.
import { memo, useEffect, useRef, useState, type KeyboardEvent } from 'react';
import { PhosphorIcon } from '../PhosphorIcon';
import {
  CaretUpIcon as ArrowUp01Icon,
  BugIcon as Bug01Icon,
} from '@phosphor-icons/react';
import { initDebugEvents, useDebugStore, type DebugConsoleEntry } from '../../store/debugStore';
import {
  DEBUG_PHASES,
  EmptyState,
  OPEN_DEBUG_PANEL_EVENT,
  PhaseGlyph,
  isLiveSession,
  phaseOf,
} from './debugVocabulary';
import './run-debug.css';

const KIND_COLOR: Record<DebugConsoleEntry['kind'], string> = {
  out: 'var(--text-main)',
  err: 'var(--error)',
  repl: 'var(--accent)',
  info: 'var(--text-dim)',
};

function DebugConsole() {
  const entries = useDebugStore((s) => s.console);
  const session = useDebugStore((s) => s.session);
  const evaluate = useDebugStore((s) => s.evaluate);
  const [input, setInput] = useState('');
  const [historyIdx, setHistoryIdx] = useState(-1); // -1 = live input
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const stickBottomRef = useRef(true);

  useEffect(() => {
    void initDebugEvents();
  }, []);

  // Stick to bottom on new entries unless the user scrolled up.
  useEffect(() => {
    const el = scrollRef.current;
    if (!el || !stickBottomRef.current) return;
    el.scrollTop = el.scrollHeight;
  }, [entries]);

  const handleScroll = () => {
    const el = scrollRef.current;
    if (!el) return;
    stickBottomRef.current = el.scrollHeight - el.scrollTop - el.clientHeight < 32;
  };

  const replHistory = entries.filter((e) => e.kind === 'repl').map((e) => e.text);

  const submit = async () => {
    const expr = input.trim();
    if (!expr) return;
    setInput('');
    setHistoryIdx(-1);
    await evaluate(expr, 'repl');
  };

  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      if (replHistory.length === 0) return;
      const next = Math.min(historyIdx + 1, replHistory.length - 1);
      setHistoryIdx(next);
      setInput(replHistory[replHistory.length - 1 - next] ?? '');
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      if (historyIdx <= 0) {
        setHistoryIdx(-1);
        setInput('');
        return;
      }
      const next = historyIdx - 1;
      setHistoryIdx(next);
      setInput(replHistory[replHistory.length - 1 - next] ?? '');
    }
  };

  // Same rule as the panel: a session that exists but has ended still counts as
  // no session for the REPL (the store refuses to evaluate on a dead session),
  // so the input must say so rather than accept keystrokes it will reject.
  const live = isLiveSession(session);
  const phase = phaseOf(session);
  const info = DEBUG_PHASES[phase];
  const meta = session
    ? `${entries.length} ${entries.length === 1 ? 'line' : 'lines'} · ${session.adapterType}`
    : info.hint;

  return (
    <div
      className="haru-debug-console"
      style={{ display: 'flex', flexDirection: 'column', height: '100%', background: 'var(--bg-surface)' }}
    >
      {/* The panel's session strip, same classes and same phases - so "running"
          reads identically on both surfaces. */}
      <div
        className="haru-debug-status haru-debug-console-head"
        style={{ borderColor: info.tone }}
        title={session?.error ?? info.hint}
        role="status"
        aria-live="polite"
        data-testid="debug-console-state"
        data-state={phase}
      >
        <span className="haru-debug-status-glyph">
          <PhaseGlyph phase={phase} />
        </span>
        <span className="haru-debug-status-label" style={{ color: info.tone }}>
          {info.label}
        </span>
        <span className="haru-debug-status-meta">{meta}</span>
      </div>
      <div
        ref={scrollRef}
        onScroll={handleScroll}
        style={{
          flex: 1,
          minHeight: 0,
          overflowY: 'auto',
          padding: '8px 12px',
          fontFamily: 'var(--font-mono, monospace)',
          fontSize: 'var(--font-xs)',
          lineHeight: 1.55,
        }}
      >
        {!live && entries.length === 0 ? (
          <div style={{ display: 'flex', flexDirection: 'column', justifyContent: 'center', height: '100%' }}>
            <EmptyState
              icon={Bug01Icon}
              sentence="No debug session running."
              hint="Start debugging from Run & Debug in the left rail - program output and the REPL land here."
              action={
                <button
                  className="haru-debug-btn"
                  onClick={() => window.dispatchEvent(new CustomEvent(OPEN_DEBUG_PANEL_EVENT))}
                >
                  Open Run &amp; Debug
                </button>
              }
            />
          </div>
        ) : (
          entries.map((e, i) => (
            <div key={i} style={{ color: KIND_COLOR[e.kind], whiteSpace: 'pre-wrap', wordBreak: 'break-word' }}>
              {e.kind === 'repl' ? `> ${e.text}` : e.text}
            </div>
          ))
        )}
      </div>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
        style={{
          display: 'flex',
          alignItems: 'center',
          gap: 6,
          padding: '6px 12px',
          borderTop: '1px solid var(--border-subtle)',
          flexShrink: 0,
        }}
      >
        <span style={{ color: 'var(--accent)', fontFamily: 'var(--font-mono, monospace)', fontSize: 'var(--font-xs)' }}>›</span>
        <input
          value={input}
          onChange={(e) => setInput(e.target.value)}
          onKeyDown={onKeyDown}
          placeholder={live ? 'Evaluate expression…' : 'Start a debug session to evaluate expressions'}
          disabled={!live}
          spellCheck={false}
          aria-label="Evaluate an expression in the debuggee"
          title="Enter evaluates. Arrow up and arrow down walk the expressions you have run."
          style={{
            flex: 1,
            minWidth: 0,
            background: 'transparent',
            border: 'none',
            outline: 'none',
            color: 'var(--text-main)',
            fontFamily: 'var(--font-mono, monospace)',
            fontSize: 'var(--font-xs)',
          }}
        />
        <button type="submit" disabled={!live} className="haru-debug-icon-btn" title="Run (Enter)">
          <PhosphorIcon icon={ArrowUp01Icon} size={12} strokeWidth={1.5} />
        </button>
        {/* Replaces the bare down-arrow that used to sit here: the hint says
            what the keys do instead of implying there is something to scroll. */}
        <span
          className="haru-kbd"
          title="Arrow up and arrow down walk the expression history"
          style={{ flexShrink: 0 }}
        >
          history
        </span>
      </form>
    </div>
  );
}

export default memo(DebugConsole);