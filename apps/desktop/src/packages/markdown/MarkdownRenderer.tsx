import * as React from 'react';
import { MarkdownCode } from './MarkdownCode';
import GenUiWidget, { parseGenUiSpec } from './GenUIRenderer';
import { CodePreview, componentFromFence } from './CodePreview';
import { RenderBoundary } from './ErrorBoundary';
import { QuestionCard, parseQuestionSpec } from '../../components/ai-elements/question';
import { InlineCitation } from '../../components/ai-elements/inline-citation';
import {
  CheckCircleIcon as CheckmarkCircle02Icon,
  ImageIcon as Image01Icon,
  LinkIcon as Link01Icon,
  SpinnerGapIcon as Loading03Icon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { Loader } from '../motion';
import ImageLightbox from '../../components/ui/ImageLightbox';
import { harnessAttachmentPreview } from '../../lib/api/harness';
import { parseAgentEnvelope, stripToolCallObjects, type AgentEnvelope } from './agent-envelope';
import { citationFromLink, inlinePlainText } from './citationLinks';
import { classifyImageSource, externalImageLabel } from './imageSource';
import { openInHaruBrowser } from '../../lib/openInHaruBrowser';
import {
  parseMarkdown,
  TABLE_COLUMN_CAP,
  TABLE_ROW_CAP,
  type MdAlign,
  type MdInline,
  type MdListItem,
  type MdNode,
} from './markdown-ast';
import './render-markdown.css';

export { containedImagePath } from './imageSource';

const LogicCanvasCard = React.lazy(async () => ({
  default: (await import('./LogicCanvas')).LogicCanvasCard,
}));

// Heavy, rare renderers. The agent window mounts `Markdown` on first paint, so
// mermaid and KaTeX must not be in the synchronous module graph: they pull
// hundreds of KB that a plain prose turn never touches. They load the first
// time a fence/math node is actually rendered, and a rejected chunk degrades to
// the node's source instead of blanking the message.
const MermaidDiagram = React.lazy(() => import('./MermaidDiagram'));
const ExcalidrawView = React.lazy(() => import('../excalidraw/ExcalidrawView'));
const KatexMathInline = React.lazy(async () => ({
  default: (await import('./MathBlock')).KatexMathInline,
}));
const KatexMathBlock = React.lazy(async () => ({
  default: (await import('./MathBlock')).KatexMathBlock,
}));

/**
 * A lazy chunk is optional content: if the import rejects (offline update,
 * stale chunk hash after a release) the rest of the message must still render.
 * The boundary keeps the failure local to the widget it wraps.
 */
class LazyRenderBoundary extends React.Component<
  { fallback: React.ReactNode; children: React.ReactNode },
  { failed: boolean }
> {
  state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  render() {
    return this.state.failed ? this.props.fallback : this.props.children;
  }
}

/** Bounded card while a diagram chunk resolves; the real widget replaces it. */
function DiagramPlaceholder({ label }: { label: string }) {
  return (
    <div className="haru-lazy-widget">
      <span className="haru-lazy-widget-label" aria-hidden="true">
        {label}
      </span>
      <Loader variant="dots" size="xs" label={`${label} is loading`} />
    </div>
  );
}

/** Chunk failed: keep the diagram's source readable rather than dropping it. */
function DiagramUnavailable({ label, source }: { label: string; source?: string }) {
  return (
    <div className="haru-lazy-widget" data-state="error">
      <span className="haru-lazy-widget-label">{label}</span>
      {source && <pre className="haru-lazy-widget-source">{source}</pre>}
    </div>
  );
}

/**
 * Raw TeX stands in for both the loading and failed states. Unlike a spinner it
 * keeps the text readable and the line height stable while the chunk arrives.
 */
function MathSource({ tex, block = false }: { tex: string; block?: boolean }) {
  const style: React.CSSProperties = {
    color: 'var(--text-faint)',
    fontFamily: 'var(--font-mono)',
    fontSize: 'var(--font-2xs)',
  };
  if (block) {
    return (
      <div style={{ ...style, margin: '12px 0', padding: '8px 0' }} role="status">
        {tex}
      </div>
    );
  }
  return <span style={style}>{tex}</span>;
}

/**
 * Renders the markdown AST produced by `markdown-ast.ts`.
 *
 * `variant="chat"` is the inline assistant voice used by `message.tsx`;
 * `variant="document"` is the larger, document-typography voice used by the
 * artifact overlay. Both read the same tokens so all 16 themes stay in sync —
 * no literal colours anywhere in this file.
 */

export type MarkdownVariant = 'chat' | 'document';

/** Mermaid keywords we render as a diagram even without an explicit fence tag. */
export function isMermaidLike(code: string): boolean {
  if (!code || code.length < 10) return false;
  const firstLines = code.split('\n').slice(0, 5).join('\n');
  return [
    /^\s*(graph)\s+(TD|TB|LR|RL|BT)\b/im,
    /^\s*(flowchart)\s+(TD|TB|LR|RL|BT)\b/im,
    /^\s*(sequenceDiagram)\b/im,
    /^\s*(classDiagram)\b/im,
    /^\s*(stateDiagram)\b/im,
    /^\s*(erDiagram)\b/im,
    /^\s*(gantt)\b/im,
    /^\s*(gitGraph)\b/im,
    /^\s*(mindmap)\b/im,
    /^\s*(pie)\b/im,
  ].some((p) => p.test(firstLines));
}

const HEADING_STYLE: Record<MarkdownVariant, Record<number, React.CSSProperties>> = {
  chat: {
    1: { fontSize: 'var(--font-2xl)', fontWeight: 400, lineHeight: 1.2, margin: '30px 0 11px', letterSpacing: '-0.022em' },
    2: { fontSize: 'var(--font-xl)', fontWeight: 500, lineHeight: 1.25, margin: '26px 0 10px', letterSpacing: '-0.018em' },
    3: { fontSize: 'var(--font-lg)', fontWeight: 500, lineHeight: 1.3, margin: '22px 0 8px', letterSpacing: '-0.012em' },
    4: { fontSize: 'var(--font-md)', fontWeight: 500, lineHeight: 1.4, margin: '18px 0 6px', letterSpacing: '-0.008em' },
    5: { fontSize: 'var(--font-md)', fontWeight: 500, lineHeight: 1.4, margin: '16px 0 5px' },
    6: { fontSize: 'var(--font-sm)', fontWeight: 500, lineHeight: 1.45, margin: '16px 0 5px' },
  },
  document: {
    1: { fontSize: 'var(--font-3xl)', fontWeight: 400, margin: '4px 0 18px', letterSpacing: '-0.02em' },
    2: { fontSize: 'var(--font-xl)', fontWeight: 500, margin: '30px 0 12px', letterSpacing: '-0.016em' },
    3: { fontSize: 'var(--font-md)', fontWeight: 500, margin: '24px 0 9px', letterSpacing: '-0.012em' },
    4: { fontSize: 'var(--font-md)', fontWeight: 500, margin: '20px 0 7px' },
    5: { fontSize: 'var(--font-md)', fontWeight: 500, margin: '18px 0 6px' },
    6: { fontSize: 'var(--font-sm)', fontWeight: 500, margin: '16px 0 6px' },
  },
};

export interface MarkdownProps {
  children: string;
  variant?: MarkdownVariant;
  className?: string;
  /** Checkout root for relative image paths written by the agent. */
  baseDir?: string | null;
  /** Called when the reader answers a structured `question` block. */
  onAnswer?: (answer: string) => void;
  /**
   * Drop `question` fences from this body. The agent window docks the active
   * question above the composer, so the transcript must not render it twice.
   */
  hideQuestion?: boolean;
  /**
   * Sources for bare inline citation markers such as `[1]` or `【1】`. Markdown
   * links like `[1](https://…)` already become inline citations on their own.
   */
  sources?: Array<{ url: string; title?: string }>;
}

/** Chat surfaces know the checkout they belong to; images need it. */
const BaseDirContext = React.createContext<string | null>(null);
const AnswerContext = React.createContext<((answer: string) => void) | null>(null);
const HideQuestionContext = React.createContext(false);
const SourcesContext = React.createContext<Array<{ url: string; title?: string }>>([]);

/** `parseMarkdown` + render, memoised on the source text. */
export const Markdown = React.memo(function Markdown({
  children,
  variant = 'chat',
  className,
  baseDir = null,
  onAnswer,
  hideQuestion,
  sources,
}: MarkdownProps) {
  // A model that returns the harness JSON envelope (or a sub-agent report
  // pasted into the thread) must not appear as escaped JSON in the transcript.
  // The report renderer keeps the prose, findings and summary readable, then
  // renders anything after the envelope (a `question` fence) normally.
  const inheritedHideQuestion = React.useContext(HideQuestionContext);
  const hideQuestions = hideQuestion ?? inheritedHideQuestion;
  const inheritedSources = React.useContext(SourcesContext);
  const activeSources = sources ?? inheritedSources;
  const source = React.useMemo(() => stripToolCallObjects(children), [children]);
  const split = React.useMemo(() => parseAgentEnvelope(source), [source]);
  const nodes = React.useMemo(() => parseMarkdown(source), [source]);

  if (split.envelope) {
    return (
      <BaseDirContext.Provider value={baseDir}>
        <AnswerContext.Provider value={onAnswer ?? null}>
          <HideQuestionContext.Provider value={hideQuestions}>
            <SourcesContext.Provider value={activeSources}>
              <div className={className ?? 'markdown-body'} data-variant={variant}>
                <AgentReport envelope={split.envelope} variant={variant} baseDir={baseDir} onAnswer={onAnswer} />
                {split.envelope.rest && (
                  <Markdown variant={variant} baseDir={baseDir} onAnswer={onAnswer}>
                    {split.envelope.rest}
                  </Markdown>
                )}
              </div>
            </SourcesContext.Provider>
          </HideQuestionContext.Provider>
        </AnswerContext.Provider>
      </BaseDirContext.Provider>
    );
  }

  if (split.partial) {
    return (
      <div className="haru-report-pending">
        <Loader variant="dots" size="xs" label="Writing result" />
        <span aria-hidden="true">Writing result…</span>
      </div>
    );
  }

  if (nodes.length === 0) return null;
  return (
    <BaseDirContext.Provider value={baseDir}>
      <AnswerContext.Provider value={onAnswer ?? null}>
        <HideQuestionContext.Provider value={hideQuestions}>
          <SourcesContext.Provider value={activeSources}>
            <div className={className ?? 'markdown-body'} data-variant={variant}>
              {nodes.map((node, i) => (
                <Block key={i} node={node} variant={variant} />
              ))}
            </div>
          </SourcesContext.Provider>
        </HideQuestionContext.Provider>
      </AnswerContext.Provider>
    </BaseDirContext.Provider>
  );
});

/** Canonical name for the full markdown renderer. */
export const MarkdownRenderer = Markdown;

/**
 * The structured envelope as a report card. The explanation is the answer, so
 * it is rendered at full size; findings and the summary are clearly secondary.
 */
function AgentReport({
  envelope,
  variant,
  baseDir,
  onAnswer,
}: {
  envelope: AgentEnvelope;
  variant: MarkdownVariant;
  baseDir: string | null;
  onAnswer?: (answer: string) => void;
}) {
  const done = envelope.done;
  return (
    <section className="haru-report" data-done={done === undefined ? undefined : done}>
      <header className="haru-report-head">
        <span className="haru-report-mark" aria-hidden="true">
          <PhosphorIcon
            icon={done === false ? Loading03Icon : CheckmarkCircle02Icon}
            size={13}
            strokeWidth={1.9}
            color="currentColor"
            className={done === false ? 'haru-report-spin' : undefined}
          />
        </span>
        <span className="haru-report-title">{done === false ? 'Working note' : 'Result'}</span>
        <span className="haru-report-state">
          {done === true ? 'Complete' : done === false ? 'In progress' : 'Report'}
        </span>
      </header>

      {envelope.explanation && (
        <Markdown className="haru-report-body" variant={variant} baseDir={baseDir} onAnswer={onAnswer}>
          {envelope.explanation}
        </Markdown>
      )}

      {envelope.findings.length > 0 && (
        <div className="haru-report-section">
          <div className="haru-report-label">Findings</div>
          <ul className="haru-report-findings">
            {envelope.findings.map((finding, index) => (
              <li key={`${finding.description.slice(0, 32)}:${index}`}>
                <span className="haru-report-bullet" aria-hidden="true" />
                <div className="haru-report-finding-copy">
                  <Markdown className="haru-report-finding-body" variant={variant} baseDir={baseDir}>
                    {finding.description}
                  </Markdown>
                  {finding.file && <code className="haru-report-file">{finding.file}</code>}
                  {finding.details && <p className="haru-report-details">{finding.details}</p>}
                </div>
              </li>
            ))}
          </ul>
        </div>
      )}

      {envelope.summary && (
        <div className="haru-report-summary">
          <span className="haru-report-label">Summary</span>
          <Markdown className="haru-report-summary-body" variant={variant} baseDir={baseDir}>
            {envelope.summary}
          </Markdown>
        </div>
      )}
    </section>
  );
}

export interface MarkdownBlocksProps {
  nodes: MdNode[];
  variant?: MarkdownVariant;
}

export function MarkdownBlocks({ nodes, variant = 'chat' }: MarkdownBlocksProps) {
  return (
    <>
      {nodes.map((node, i) => (
        <RenderBoundary
          key={i}
          resetKey={node}
          fallback={<div className="haru-md-block-error">This block could not be rendered.</div>}
        >
          <Block node={node} variant={variant} />
        </RenderBoundary>
      ))}
    </>
  );
}

// --- blocks ------------------------------------------------------------------

function Block({ node, variant }: { node: MdNode; variant: MarkdownVariant }) {
  const answerQuestion = React.useContext(AnswerContext);
  const hideQuestion = React.useContext(HideQuestionContext);
  // Assistant prose gets its own readable step and leading; the document
  // variant keeps the larger artifact scale it was designed around.
  const body = variant === 'chat' ? 'var(--font-assistant-size)' : 'var(--font-md)';
  const lineHeight = variant === 'chat' ? 'var(--font-assistant-leading)' : 1.8;

  switch (node.type) {
    case 'paragraph':
      return (
        <p
          style={{
            margin: '0 0 12px',
            fontSize: body,
            lineHeight,
            color: 'var(--text-main)',
            fontWeight: 400,
            letterSpacing: '-0.005em',
          }}
        >
          <Inline nodes={node.children} />
        </p>
      );

    case 'heading': {
      const level = node.depth;
      const Tag = `h${level}` as unknown as keyof React.JSX.IntrinsicElements;
      return (
        <Tag style={{ ...HEADING_STYLE[variant][level], color: 'var(--text-main)' }}>
          <Inline nodes={node.children} />
        </Tag>
      );
    }

    case 'code': {
      const code = node.code.replace(/\n$/, '');
      if (node.lang === 'haru-flow' && node.closed) {
        return (
          <React.Suspense fallback={<span role="status">Loading logic canvas…</span>}>
            <LogicCanvasCard source={code} />
          </React.Suspense>
        );
      }
      if (node.lang === 'excalidraw' && node.closed) {
        return (
          <LazyRenderBoundary fallback={<DiagramUnavailable label="Diagram unavailable" source={code} />}>
            <React.Suspense fallback={<DiagramPlaceholder label="Diagram" />}>
              <ExcalidrawView source={code} />
            </React.Suspense>
          </LazyRenderBoundary>
        );
      }
      if (node.lang === 'mermaid' || (!node.lang && isMermaidLike(code))) {
        return (
          <LazyRenderBoundary fallback={<DiagramUnavailable label="Diagram unavailable" source={code} />}>
            <React.Suspense fallback={<DiagramPlaceholder label="Diagram" />}>
              <MermaidDiagram code={code} variant={variant} />
            </React.Suspense>
          </LazyRenderBoundary>
        );
      }
      const looksLikeGenUiJson =
        node.lang === 'json' &&
        node.closed &&
        (code.includes('"blocks"') ||
          code.includes('"themeStage"') ||
          code.includes('"haruUi"') ||
          code.includes('"excalidraw"')) &&
        parseGenUiSpec(code) !== null;
      if (
        node.lang === 'haru-ui' ||
        node.lang === 'genui' ||
        node.lang === 'widget' ||
        node.lang === 'ui-widget' ||
        looksLikeGenUiJson
      ) {
        return (
          <GenUiWidget
            source={code}
            language={node.lang}
            closed={node.closed}
            onAnswer={answerQuestion ?? undefined}
          />
        );
      }
      if (node.closed && componentFromFence(node.lang, code)) {
        return (
          <CodePreview
            lang={node.lang}
            code={code}
            closed={node.closed}
            onRequestChange={answerQuestion ?? undefined}
          />
        );
      }
      if (node.lang === 'question') {
        const spec = parseQuestionSpec(code);
        if (spec && spec.questions.some((item) => item.options.length === 0)) {
          // A question without options cannot be answered by the docked card.
          // Keep it as a plain note; never as a questionnaire in the transcript.
          return (
            <div className="haru-question-note">
              {spec.questions.map((item, index) => (
                <p key={index}>{item.question}</p>
              ))}
              <span>Answer in the composer below.</span>
            </div>
          );
        }
        if (spec && hideQuestion) {
          // The agent window docks the questionnaire above the composer;
          // rendering it here as well would duplicate it (and resurrect
          // questions whose turn has passed).
          return null;
        }
        if (spec) {
          return <QuestionCard spec={spec} onAnswer={answerQuestion ?? undefined} />;
        }
      }
      return <MarkdownCode code={code} inline={false} language={node.lang} showCopy={variant !== 'chat'} />;
    }

    case 'math':
      return (
        <LazyRenderBoundary fallback={<MathSource tex={node.tex} block />}>
          <React.Suspense fallback={<MathSource tex={node.tex} block />}>
            <KatexMathBlock tex={node.tex} />
          </React.Suspense>
        </LazyRenderBoundary>
      );

    case 'hr':
      return (
        <hr
          style={{
            border: 'none',
            height: 1,
            background: 'var(--overlay-hover)',
            margin: variant === 'chat' ? '20px 0' : '26px 0',
          }}
        />
      );

    case 'blockquote':
      return (
        <blockquote
          style={{
            margin: variant === 'chat' ? '14px 0' : '18px 0',
            padding: '8px 12px',
            border: '1px solid var(--border-subtle)',
            borderLeft: '2px solid color-mix(in srgb, var(--accent) 45%, transparent)',
            borderRadius: 7,
            background: 'color-mix(in srgb, var(--text-main) 3%, transparent)',
            color: 'var(--text-muted)',
            fontSize: body,
            lineHeight: 1.65,
            fontStyle: 'normal',
            fontWeight: 400,
          }}
        >
          <MarkdownBlocks nodes={node.children} variant={variant} />
        </blockquote>
      );

    case 'list':
      return <List node={node} variant={variant} />;

    case 'table':
      return <MarkdownTable node={node} variant={variant} />;

    case 'html':
      // Raw HTML from a model is not rendered; showing it escaped keeps the
      // transcript honest without opening an injection surface.
      return (
        <pre
          style={{
            fontFamily: 'var(--font-mono, monospace)',
            fontSize: 'var(--font-2xs)',
            color: 'var(--text-faint)',
            whiteSpace: 'pre-wrap',
            margin: '6px 0',
          }}
        >
          {node.value}
        </pre>
      );
  }
}

// --- lists -------------------------------------------------------------------

function List({ node, variant }: { node: Extract<MdNode, { type: 'list' }>; variant: MarkdownVariant }) {
  const fontSize = variant === 'chat' ? 'var(--font-assistant-size)' : 'var(--font-md)';
  const lineHeight = variant === 'chat' ? 'var(--font-assistant-leading)' : 1.75;
  // An ordered list keeps <ol start> so the numbering is real (and announced),
  // with the marker drawn by hand to match the unordered bullet.
  const Tag = (node.ordered ? 'ol' : 'ul') as 'ol' | 'ul';
  return (
    <Tag
      start={node.ordered ? node.start : undefined}
      style={{
        margin: '4px 0 14px 0',
        padding: 0,
        listStyle: 'none',
        display: 'flex',
        flexDirection: 'column',
        gap: node.tight ? 2 : 8,
      }}
    >
      {node.items.map((item, i) => (
        <ListEntry
          key={i}
          item={item}
          ordered={node.ordered}
          index={node.start + i}
          variant={variant}
          fontSize={fontSize}
          lineHeight={lineHeight}
        />
      ))}
    </Tag>
  );
}

function ListEntry({
  item,
  ordered,
  index,
  variant,
  fontSize,
  lineHeight,
}: {
  item: MdListItem;
  ordered: boolean;
  index: number;
  variant: MarkdownVariant;
  fontSize: string;
  lineHeight: React.CSSProperties['lineHeight'];
}) {
  const isTask = item.checked !== undefined;
  const marker = isTask ? (
    <span
      style={{
        flexShrink: 0,
        marginTop: 4,
        width: 14,
        height: 14,
        borderRadius: 3,
        display: 'inline-flex',
        alignItems: 'center',
        justifyContent: 'center',
        border: item.checked
          ? '1.5px solid color-mix(in srgb, var(--success) 60%, transparent)'
          : '1.5px solid var(--border-strong)',
        background: item.checked ? 'color-mix(in srgb, var(--success) 10%, transparent)' : 'transparent',
      }}
    >
      {item.checked && (
        <svg width="9" height="9" viewBox="0 0 8 8" fill="none" aria-hidden="true">
          <path
            d="M1.5 4L3 5.5L6.5 2.5"
            stroke="var(--success)"
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </svg>
      )}
    </span>
  ) : (
    <span
      className="haru-md-list-marker"
      data-ordered={ordered || undefined}
      style={{
        // `width: 18px` used to make "10." wrap into "10" + "." on a second
        // line. The marker now sizes to its content and never wraps; ordered
        // markers reserve two digits (three monospace cells) so 9 and 10 share
        // one content edge, and longer numbers still expand instead of wrap.
        minWidth: ordered ? '3ch' : 18,
        flexShrink: 0,
        whiteSpace: 'nowrap',
        // The marker keeps the entry's line box, so the glyph sits on the
        // first line's baseline instead of floating above a three-line item.
        fontSize: '1em',
        lineHeight,
        textAlign: 'right',
        fontVariantNumeric: 'tabular-nums',
        color: 'var(--text-dim)',
        fontFamily: ordered ? 'var(--font-mono, monospace)' : 'var(--font-sans)',
      }}
    >
      {ordered ? `${index}.` : '•'}
    </span>
  );

  return (
    <li
      style={{
        display: 'flex',
        alignItems: 'flex-start',
        gap: variant === 'chat' ? 10 : 9,
        fontSize,
        lineHeight,
        color: 'var(--text-main)',
        fontWeight: 400,
        // A nested list supplies its own top margin; flatten the outer one.
        minWidth: 0,
      }}
    >
      {marker}
      <span
        style={{
          flex: 1,
          minWidth: 0,
          color: isTask && item.checked ? 'var(--text-dim)' : 'var(--text-main)',
          textDecoration: isTask && item.checked ? 'line-through' : 'none',
        }}
      >
        <MarkdownBlocks nodes={item.children} variant={variant} />
      </span>
    </li>
  );
}

// --- tables ------------------------------------------------------------------

export function MarkdownTable({ node, variant }: { node: Extract<MdNode, { type: 'table' }>; variant: MarkdownVariant }) {
  const fontSize = variant === 'chat' ? 'calc(var(--font-assistant-size) - 0.5px)' : 'var(--font-sm)';
  return (
    <div
      className="haru-md-table-wrap"
      // A horizontally scrolling region must be reachable from the keyboard,
      // otherwise a keyboard-only reader can never see the clipped columns.
      tabIndex={0}
      role="region"
      aria-label="Table"
      style={{
        margin: variant === 'chat' ? '16px 0' : '18px 0',
        overflowX: 'auto',
        borderRadius: 'var(--radius-button)',
        border: '1px solid var(--border)',
        background: variant === 'chat' ? 'transparent' : 'var(--bg-surface)',
      }}
    >
      <table style={{ width: '100%', borderCollapse: 'collapse', fontSize }}>
        <thead>
          <tr>
            {node.header.map((cell, ci) => (
              <th
                key={ci}
                scope="col"
                style={{
                  padding: variant === 'chat' ? '8px 14px' : '9px 14px',
                  textAlign: alignOf(node.align[ci]),
                  fontWeight: 500,
                  color: 'var(--text-main)',
                  borderBottom: '1px solid var(--border)',
                  whiteSpace: 'nowrap',
                  background: 'var(--overlay-hover)',
                }}
              >
                <Inline nodes={cell} />
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {node.rows.map((row, ri) => (
            <tr
              key={ri}
              style={{ borderBottom: ri < node.rows.length - 1 ? '1px solid var(--border-subtle)' : 'none' }}
            >
              {row.map((cell, ci) => (
                <td
                  key={ci}
                  style={{
                    padding: variant === 'chat' ? '7px 14px' : '7px 14px',
                    textAlign: alignOf(node.align[ci]),
                    color: 'var(--text-muted)',
                    fontSize,
                    lineHeight: 1.65,
                  }}
                >
                  <Inline nodes={cell} />
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
      {node.truncated && (
        <p className="haru-md-table-note" role="note">
          Table truncated at {TABLE_ROW_CAP} rows and {TABLE_COLUMN_CAP} columns.
        </p>
      )}
    </div>
  );
}

function alignOf(a: MdAlign | undefined): 'left' | 'center' | 'right' {
  return a ?? 'left';
}

/**
 * Chat images are resolved through the bounded backend preview command, not
 * the Tauri asset protocol. A Markdown path is the durable reference; the
 * returned data URL is only an in-memory preview. Remote URLs are never fetched
 * by the transcript, so opening one stays an explicit reader action.
 */
const imagePreviewCache = new Map<string, string | null>();
const IMAGE_PREVIEW_CACHE_LIMIT = 24;

function cacheImagePreview(key: string, value: string | null) {
  if (!imagePreviewCache.has(key) && imagePreviewCache.size >= IMAGE_PREVIEW_CACHE_LIMIT) {
    const oldest = imagePreviewCache.keys().next().value;
    if (oldest !== undefined) imagePreviewCache.delete(oldest);
  }
  imagePreviewCache.set(key, value);
}

function ImageNote({
  title,
  detail,
  href,
  actionLabel = 'Open image',
  tone = 'neutral',
}: {
  title: string;
  detail: string;
  href?: string;
  actionLabel?: string;
  tone?: 'neutral' | 'warn';
}) {
  return (
    <span className="haru-md-image-note" data-tone={tone}>
      <span className="haru-md-image-note-icon" aria-hidden="true">
        <PhosphorIcon
          icon={href ? Link01Icon : Image01Icon}
          size={15}
          strokeWidth={1.7}
          color="currentColor"
        />
      </span>
      <span className="haru-md-image-note-copy">
        <span className="haru-md-image-note-title">{title}</span>
        <span className="haru-md-image-note-detail">{detail}</span>
      </span>
      {href && (
        <a
          className="haru-md-image-open"
          href={href}
          target="_blank"
          rel="noopener noreferrer"
          onClick={(event) => {
            if (openInHaruBrowser(href)) event.preventDefault();
          }}
        >
          {actionLabel}
        </a>
      )}
    </span>
  );
}

export function ImagePreview({ src, alt }: { src: string; alt: string }) {
  const baseDir = React.useContext(BaseDirContext);
  const source = React.useMemo(() => classifyImageSource(src, baseDir), [src, baseDir]);
  const previewKey =
    source.kind === 'local' && baseDir && source.path ? `${baseDir}\u0000${source.path}` : null;
  const cachedPreview = previewKey ? imagePreviewCache.get(previewKey) : undefined;
  const [preview, setPreview] = React.useState<string | null | undefined>(cachedPreview);
  const [failed, setFailed] = React.useState(false);
  const [viewer, setViewer] = React.useState(false);

  React.useEffect(() => {
    setFailed(false);
    if (!previewKey || !baseDir || !source.path) {
      setPreview(undefined);
      return;
    }
    const hit = imagePreviewCache.get(previewKey);
    if (hit !== undefined) {
      setPreview(hit);
      return;
    }
    setPreview(undefined);
    let alive = true;
    void harnessAttachmentPreview(baseDir, source.path)
      .then((value) => {
        const next = value || null;
        cacheImagePreview(previewKey, next);
        if (alive) setPreview(next);
      })
      .catch(() => {
        cacheImagePreview(previewKey, null);
        if (alive) setPreview(null);
      });
    return () => {
      alive = false;
    };
  }, [baseDir, previewKey, source.path]);

  if (source.kind === 'external') {
    const href = source.externalUrl;
    if (!href) return null;
    return (
      <ImageNote
        title="Remote image not loaded"
        detail={`${externalImageLabel(href)} · opens outside chat`}
        href={href}
      />
    );
  }

  if (source.kind === 'unsupported') {
    return (
      <ImageNote
        title={source.title ?? 'Image not shown'}
        detail={source.reason ?? 'This image source is not supported.'}
        tone="warn"
      />
    );
  }

  const resolved =
    source.kind === 'inline' || source.kind === 'blob'
      ? source.src
      : source.kind === 'local'
        ? preview ?? undefined
        : undefined;

  if (!failed && source.kind === 'local' && preview === undefined) {
    return (
      <span className="haru-md-image-loading">
        <Loader variant="dots" size="xs" label="Loading image" />
        <span aria-hidden="true">Loading image…</span>
      </span>
    );
  }

  if (!failed && source.kind === 'local' && preview === null) {
    return (
      <ImageNote
        title="Image unavailable"
        detail="The file could not be previewed inside this project."
        tone="warn"
      />
    );
  }

  if (!resolved || failed) {
    return (
      <ImageNote
        title="Image unavailable"
        detail={alt || src.split(/[\\/]/).pop() || 'This image could not be shown.'}
        tone="warn"
      />
    );
  }

  const label = alt.trim() || 'Image';
  return (
    <span className="haru-md-image-wrap" data-kind={source.kind}>
      <button
        type="button"
        className="haru-md-image-button"
        onClick={() => setViewer(true)}
        aria-label={`Open ${label} full size`}
        title={alt || src || 'Open image'}
      >
        <img
          className="haru-md-image"
          src={resolved}
          alt={alt}
          loading="lazy"
          draggable={false}
          onError={() => setFailed(true)}
        />
      </button>
      {alt && <span className="haru-md-image-caption">{alt}</span>}
      {viewer && <ImageLightbox src={resolved} alt={label} onClose={() => setViewer(false)} />}
    </span>
  );
}

// --- inline ------------------------------------------------------------------

/**
 * One link policy for every markdown surface: numeric labels on public URLs
 * become citations, everything else is a normal anchor that prefers the in-app
 * browser and always keeps `noopener noreferrer`.
 */
export function LinkPreview({
  href,
  title,
  label,
}: {
  href: string;
  title?: string;
  label: MdInline[];
}) {
  const citation = citationFromLink(href, inlinePlainText(label), title);
  if (citation) {
    return <InlineCitation url={citation.url} title={citation.title} label={citation.index} compact />;
  }
  return (
    <a
      href={href}
      title={title ?? href}
      target="_blank"
      rel="noopener noreferrer"
      onClick={(event) => {
        if (openInHaruBrowser(href)) {
          event.preventDefault();
        }
      }}
      style={{
        color: 'var(--accent)',
        textDecoration: 'none',
        borderBottom: '1px solid var(--border-accent)',
        cursor: 'pointer',
      }}
    >
      <Inline nodes={label} />
    </a>
  );
}

export function Inline({ nodes }: { nodes: MdInline[] }) {
  return (
    <>
      {nodes.map((node, i) => (
        <InlineNode key={i} node={node} />
      ))}
    </>
  );
}

const BARE_CITATION = /\[(\d{1,3})\]|【(\d{1,3})】/g;

/** Render bare `[1]` / `【1】` markers as compact inline citations when a source
 *  list is available. Text without markers (or with an unknown index) is left
 *  untouched so ordinary prose and code stay exactly as written. */
function TextWithCitations({ text }: { text: string }) {
  const sources = React.useContext(SourcesContext);
  if (sources.length === 0 || !/\[|【/.test(text)) return <>{text}</>;
  const out: React.ReactNode[] = [];
  let last = 0;
  let match: RegExpExecArray | null;
  BARE_CITATION.lastIndex = 0;
  while ((match = BARE_CITATION.exec(text)) !== null) {
    const index = Number(match[1] ?? match[2]);
    const source = sources[index - 1];
    if (!source) continue;
    if (match.index > last) out.push(text.slice(last, match.index));
    out.push(
      <InlineCitation
        key={`cite-${match.index}-${index}`}
        url={source.url}
        title={source.title}
        label={String(index)}
        compact
      />,
    );
    last = match.index + match[0].length;
  }
  if (out.length === 0) return <>{text}</>;
  if (last < text.length) out.push(text.slice(last));
  return <>{out}</>;
}

function InlineNode({ node }: { node: MdInline }) {
  switch (node.type) {
    case 'text':
      return <TextWithCitations text={node.value} />;

    case 'strong':
      return (
        <strong style={{ color: 'var(--text-main)', fontWeight: 500 }}>
          <Inline nodes={node.children} />
        </strong>
      );

    case 'em':
      return (
        <em style={{ color: 'var(--text-muted)', fontStyle: 'italic' }}>
          <Inline nodes={node.children} />
        </em>
      );

    case 'del':
      return (
        <del style={{ color: 'var(--text-faint)' }}>
          <Inline nodes={node.children} />
        </del>
      );

    case 'code':
      return <MarkdownCode code={node.value} inline />;

    case 'math':
      return (
        <LazyRenderBoundary fallback={<MathSource tex={node.tex} />}>
          <React.Suspense fallback={<MathSource tex={node.tex} />}>
            <KatexMathInline tex={node.tex} />
          </React.Suspense>
        </LazyRenderBoundary>
      );

    case 'image':
      return <ImagePreview src={node.src} alt={node.alt} />;

    case 'link':
      return <LinkPreview href={node.href} title={node.title} label={node.children} />;

    case 'break':
      return <br data-hard={node.hard || undefined} />;
  }
}
