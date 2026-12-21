import { ChatCodeBlock } from './CodeBlock';

interface MarkdownCodeProps {
  code: string;
  inline?: boolean;
  language?: string;
  /** Document surfaces keep per-block copy; chat keeps one copy at the end. */
  showCopy?: boolean;
}

export function InlineCode({ code }: { code: string }) {
  return (
    <code
      style={{
        background: 'var(--overlay-hover)',
        border: '1px solid color-mix(in srgb, var(--text-main) 5%, transparent)',
        borderRadius: '5px',
        padding: '1px 5px',
        fontSize: '0.9em',
        fontFamily: 'var(--font-mono, monospace)',
        color: 'var(--text-main)',
        fontWeight: 450,
        wordBreak: 'break-word',
      }}
    >
      {code}
    </code>
  );
}

export function MarkdownCode({ code, inline = false, language, showCopy = true }: MarkdownCodeProps) {
  if (inline) return <InlineCode code={code} />;
  return <ChatCodeBlock code={code} language={language} showCopy={showCopy} />;
}
