/**
 * @haru/markdown - the one markdown and generative-UI surface for HARU.
 *
 * Chat, the ADE conversation, artifacts and the IDE all render through these
 * modules. Old paths under `components/` and `components/chat/` are re-export
 * shims; new code imports from this package.
 */

// Parsing
export {
  parseMarkdown,
  parseInline,
  markdownToText,
  stripInline,
  type MdAlign,
  type MdInline,
  type MdListItem,
  type MdNode,
} from './markdown-ast';

// Core rendering
export {
  Markdown,
  MarkdownRenderer,
  MarkdownBlocks,
  Inline,
  MarkdownTable,
  LinkPreview,
  ImagePreview,
  isMermaidLike,
  containedImagePath,
  type MarkdownProps,
  type MarkdownBlocksProps,
  type MarkdownVariant,
} from './MarkdownRenderer';
export { StreamingMarkdown, type StreamingMarkdownProps } from './StreamingMarkdown';

// Code
export { CodeBlock, ChatCodeBlock } from './CodeBlock';
export { InlineCode, MarkdownCode } from './MarkdownCode';
export { CodePreview, componentFromFence, type CodePreviewProps, type CodePreviewSpec } from './CodePreview';

// Structured widgets
export { DiffBlock, InlineDiff, type InlineDiffProps } from './DiffBlock';
export { MathBlock, MathInline, KatexMathBlock, KatexMathInline } from './MathBlock';
export { default as MermaidDiagram } from './MermaidDiagram';
export { TerminalOutput, type TerminalOutputProps, type TerminalStatus } from './TerminalOutput';
export { JsonViewer, type JsonViewerProps } from './JsonViewer';
export { default as GenUIRenderer, default as GenUiWidget } from './GenUIRenderer';
export {
  parseGenUiSpec,
  evaluateExpr,
  interpolateText,
  isRenderableBlock,
  type GenUiSpec,
  type GenUiBlock,
  type GenUiVars,
} from './GenUIRenderer';
export { LogicCanvasCard, DockedLogicCanvas, parseLogicFlow } from './LogicCanvas';
export { OPEN_LOGIC_CANVAS_EVENT } from './logicCanvasEvents';

// Safety / policy helpers
export { classifyImageSource, externalImageLabel, normalizePath, isInside } from './imageSource';
export { citationFromLink, inlinePlainText, safeCitationUrl } from './citationLinks';
export { parseAgentEnvelope, stripToolCallObjects } from './agent-envelope';
export { RenderBoundary } from './ErrorBoundary';

// Registry
export {
  MARKDOWN_REGISTRY,
  markdownRegistryCounts,
  getMarkdownEntry,
  type MarkdownRegistryEntry,
  type MarkdownRegistryStatus,
} from './registry';
