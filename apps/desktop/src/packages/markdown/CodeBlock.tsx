import * as React from 'react';
import DOMPurify from 'dompurify';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  WarningCircleIcon as AlertCircleIcon,
  CopyIcon as Copy01Icon,
  TerminalIcon,
  CheckIcon as Tick02Icon,
} from '@phosphor-icons/react';
import { getLanguage, highlightText, type HighlightedNode } from '../../components/chat-code-lezer';
import { ensureChatSyntaxPalette } from '../../lib/editor/syntaxPalette';
import { copyText, COPY_FEEDBACK_MS, type CopyState } from './copy';

interface ChatCodeProps {
  code: string;
  language?: string;
  /** The chat transcript keeps one copy action at the end of the message. */
  showCopy?: boolean;
}

const SHELL_LANGS = new Set(['bash', 'sh', 'shell', 'zsh', 'powershell', 'pwsh', 'cmd']);

/** `highlightText` emits `{kind:"break"}` to split lines, so a rendered line
 *  only ever holds the text variant. */
type TextNode = { kind: 'text'; value: string; cls: string };

const cardStyle: React.CSSProperties = {
  background: 'var(--bg-surface)',
  border: '1px solid var(--border-subtle)',
  borderRadius: 10,
  margin: '12px 0',
  overflow: 'hidden',
};

const headerStyle: React.CSSProperties = {
  display: 'flex',
  alignItems: 'center',
  justifyContent: 'space-between',
  gap: 8,
  padding: '7px 12px',
  borderBottom: '1px solid var(--border-subtle)',
  background: 'color-mix(in srgb, var(--bg-panel) 38%, transparent)',
};

const copyBtnStyle: React.CSSProperties = {
  background: 'transparent',
  border: 'none',
  cursor: 'pointer',
  padding: '3px 7px',
  borderRadius: 6,
  fontSize: 'var(--font-3xs)',
  display: 'flex',
  alignItems: 'center',
  gap: 4,
};

/** Three-state copy control: idle, copied, and - the case that used to be
 *  silently ignored - the clipboard rejected the write. */
function CopyButton({ state, onClick }: { state: CopyState; onClick: () => void }) {
  const color = state === 'copied' ? 'var(--success)' : state === 'failed' ? 'var(--error)' : 'var(--text-dim)';
  const label = state === 'copied' ? 'Copied' : state === 'failed' ? 'Copy failed' : 'Copy';
  return (
    <button
      onClick={onClick}
      title={state === 'failed' ? 'The clipboard rejected the copy' : 'Copy code'}
      aria-label="Copy code"
      aria-live="polite"
      style={{ ...copyBtnStyle, color }}
    >
      {state === 'copied' ? (
        <PhosphorIcon icon={Tick02Icon} size={10} strokeWidth={2} color="currentColor" />
      ) : state === 'failed' ? (
        <PhosphorIcon icon={AlertCircleIcon} size={10} strokeWidth={1.8} color="currentColor" />
      ) : (
        <PhosphorIcon icon={Copy01Icon} size={10} strokeWidth={1.5} color="currentColor" />
      )}
      {label}
    </button>
  );
}

export function ChatCodeBlock({ code, language = '', showCopy = true }: ChatCodeProps) {
  const [copyState, setCopyState] = React.useState<CopyState>('idle');
  const [highlightedNodes, setHighlightedNodes] = React.useState<HighlightedNode[] | null>(null);
  const [mermaidSvg, setMermaidSvg] = React.useState<string | null>(null);
  const [expanded, setExpanded] = React.useState(false);

  const cleanCode = React.useMemo(() => code.replace(/\n$/, ''), [code]);
  const lineCount = React.useMemo(() => cleanCode.split('\n').length, [cleanCode]);

  // Publish the shared syntax palette as --syn-* on this document once, and
  // follow theme changes from there. Idempotent: every block calls it, the
  // first installs the observer and the memo makes the rest free.
  React.useEffect(() => {
    ensureChatSyntaxPalette();
  }, []);

  const normalizedLang = language.toLowerCase().trim();
  const isMermaid = normalizedLang === 'mermaid';
  const isShell = SHELL_LANGS.has(normalizedLang);
  // An untagged block still earns a label; "text" is the honest answer rather
  // than an empty header slot.
  const displayLang = normalizedLang || 'text';

  // Every hook runs unconditionally, in a fixed order, on every render. An early
  // return above this point changes the hook count between renders of the same
  // fiber, which React only reports in dev builds.
  React.useEffect(() => {
    if (isMermaid || !normalizedLang) {
      setHighlightedNodes(null);
      return;
    }
    let active = true;
    getLanguage(normalizedLang)
      .then((langParser) => {
        if (!active) return;
        setHighlightedNodes(langParser ? highlightText(cleanCode, langParser) : null);
      })
      .catch((e) => {
        console.warn('[chat-code] highlight failed for', normalizedLang, e);
        if (active) setHighlightedNodes(null);
      });
    return () => {
      active = false;
    };
  }, [cleanCode, normalizedLang, isMermaid]);

  React.useEffect(() => {
    if (!isMermaid) {
      setMermaidSvg(null);
      return;
    }
    let active = true;
    import('@tauri-apps/api/core')
      .then(({ invoke }) => invoke<string>('render_mermaid_svg', { code: cleanCode }))
      .then((svg) => {
        if (active) setMermaidSvg(svg);
      })
      .catch((e) => {
        console.warn('[chat-code] mermaid render failed', e);
        if (active) setMermaidSvg(null);
      });
    return () => {
      active = false;
    };
  }, [cleanCode, isMermaid]);

  const renderLines = React.useMemo<TextNode[][]>(() => {
    if (highlightedNodes) {
      const lines: TextNode[][] = [[]];
      for (const node of highlightedNodes) {
        if (node.kind === 'break') {
          lines.push([]);
        } else {
          lines[lines.length - 1].push(node);
        }
      }
      return lines;
    }
    return cleanCode.split('\n').map((l): TextNode[] => [{ kind: 'text', value: l, cls: '' }]);
  }, [highlightedNodes, cleanCode]);

  // Long pastes should not take over the transcript. Anything past the fold is
  // one click away, and the count states exactly how much is hidden.
  const COLLAPSE_AFTER = 22;
  const collapsible = lineCount > COLLAPSE_AFTER + 6;
  const visibleLines = collapsible && !expanded ? renderLines.slice(0, COLLAPSE_AFTER) : renderLines;
  const hiddenCount = renderLines.length - visibleLines.length;

  // `navigator.clipboard.writeText` rejects freely (insecure context, unfocused
  // document, denied permission). Reporting "Copied" on a rejection is a lie
  // the user acts on, so the button has three states.
  const copyTimer = React.useRef<number | null>(null);
  React.useEffect(
    () => () => {
      if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
    },
    [],
  );

  const handleCopy = React.useCallback(() => {
    void copyText(cleanCode).then((ok) => {
      setCopyState(ok ? 'copied' : 'failed');
      if (copyTimer.current !== null) window.clearTimeout(copyTimer.current);
      copyTimer.current = window.setTimeout(() => setCopyState('idle'), COPY_FEEDBACK_MS);
    });
  }, [cleanCode]);

  if (isMermaid && mermaidSvg) {
    return (
      <div style={{ ...cardStyle, padding: '12px' }}>
        <div style={{ ...headerStyle, marginBottom: 10, paddingBottom: 6 }}>
          <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-dim)' }}>Mermaid Diagram</span>
          {showCopy && <CopyButton state={copyState} onClick={handleCopy} />}
        </div>
        <div
          role="img"
          aria-label="Mermaid diagram"
          dangerouslySetInnerHTML={{
            __html: DOMPurify.sanitize(mermaidSvg, { ADD_ATTR: ['dominant-baseline'] }),
          }}
          style={{ width: '100%', overflowX: 'auto' }}
        />
      </div>
    );
  }

  return (
    <div style={{ ...cardStyle, fontFamily: 'var(--font-mono, monospace)', fontSize: 'var(--font-xs)' }}>
      <div style={headerStyle}>
        <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
          {isShell && <PhosphorIcon icon={TerminalIcon} size={11} strokeWidth={1.5} color="var(--text-dim)" />}
          <span
            style={{
              padding: '1px 6px',
              borderRadius: 5,
              background: 'var(--overlay-hover)',
              color: 'var(--text-muted)',
              fontFamily: 'var(--font-mono, monospace)',
              fontSize: 'var(--font-3xs)',
              lineHeight: 1.5,
            }}
          >
            {displayLang}
          </span>
          {lineCount > 1 && (
            <span style={{ fontSize: 'var(--font-3xs)', color: 'var(--text-faint)' }}>{lineCount} lines</span>
          )}
        </div>
        <div style={{ display: 'flex', gap: 3 }}>
          {showCopy && <CopyButton state={copyState} onClick={handleCopy} />}
        </div>
      </div>

      <div style={{ display: 'flex', overflowX: 'auto' }}>
        {lineCount > 10 && (
          <div
            aria-hidden="true"
            className="haru-code-gutter"
            style={{
              flexShrink: 0,
              padding: '11px 0',
              minWidth: '2.2rem',
              textAlign: 'right',
              borderRight: '1px solid var(--border)',
              userSelect: 'none',
            }}
          >
            {visibleLines.map((_, i) => (
              <div
                key={i}
                style={{
                  lineHeight: 1.6,
                  padding: '0 8px 0 6px',
                  fontSize: 'var(--font-3xs)',
                  color: 'var(--text-faint)',
                }}
              >
                {i + 1}
              </div>
            ))}
          </div>
        )}

        <pre
          style={{
            flex: 1,
            margin: 0,
            padding: '11px 14px',
            background: 'transparent',
            border: 'none',
            overflowX: 'visible',
          }}
        >
          <code style={{ display: 'block' }}>
            {visibleLines.map((line, li) => (
              <div key={li} style={{ lineHeight: 1.6, minHeight: '1.6em' }}>
                {isShell && li === 0 && (
                  <span aria-hidden="true" style={{ color: 'var(--text-dim)', marginRight: 8, userSelect: 'none' }}>
                    $
                  </span>
                )}
                {line.map((node, ni) =>
                  node.cls ? (
                    <span key={ni} className={node.cls}>
                      {node.value}
                    </span>
                  ) : (
                    <span key={ni} style={{ color: 'var(--text-main)' }}>
                      {node.value}
                    </span>
                  ),
                )}
                {line.length === 0 && <span>&nbsp;</span>}
              </div>
            ))}
          </code>
        </pre>
      </div>

      {collapsible && (
        <button
          type="button"
          onClick={() => setExpanded((v) => !v)}
          aria-expanded={expanded}
          style={{
            display: 'block',
            width: '100%',
            padding: '6px 10px',
            border: 'none',
            borderTop: '1px solid var(--border)',
            background: 'transparent',
            color: 'var(--text-dim)',
            fontFamily: 'var(--font-sans)',
            fontSize: 'var(--font-3xs)',
            textAlign: 'center',
            cursor: 'pointer',
          }}
        >
          {expanded ? 'Collapse code' : `Show ${hiddenCount} more line${hiddenCount === 1 ? '' : 's'}`}
        </button>
      )}
    </div>
  );
}

/** Canonical name for the fenced code block renderer. */
export const CodeBlock = ChatCodeBlock;
