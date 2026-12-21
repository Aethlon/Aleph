/**
 * Canonical markdown component registry.
 *
 * Every entry maps a public name to the file that owns its implementation and
 * says whether the implementation lives there directly or is co-located with
 * the core renderer. `MISSING.md` lists names that are planned but not built.
 */

export type MarkdownRegistryStatus = 'canonical' | 'co-located' | 'missing';

export interface MarkdownRegistryEntry {
  /** Public, canonical name. */
  name: string;
  /** File (relative to this package) that owns the implementation. */
  file: string;
  status: MarkdownRegistryStatus;
  /** Exported symbol(s) at that file. */
  exports: string[];
  notes?: string;
}

export const MARKDOWN_REGISTRY: readonly MarkdownRegistryEntry[] = [
  {
    name: 'MarkdownRenderer',
    file: 'MarkdownRenderer.tsx',
    status: 'canonical',
    exports: ['Markdown', 'MarkdownRenderer', 'MarkdownBlocks', 'Inline'],
    notes: 'Block and inline renderer for chat and document variants.',
  },
  {
    name: 'StreamingMarkdown',
    file: 'StreamingMarkdown.tsx',
    status: 'canonical',
    exports: ['StreamingMarkdown'],
    notes: 'Renderer plus a retrying boundary for partial token streams.',
  },
  {
    name: 'CodeBlock',
    file: 'CodeBlock.tsx',
    status: 'canonical',
    exports: ['CodeBlock', 'ChatCodeBlock'],
    notes: 'Lezer highlighting, line numbers, collapse and copy state.',
  },
  {
    name: 'InlineCode',
    file: 'MarkdownCode.tsx',
    status: 'canonical',
    exports: ['InlineCode', 'MarkdownCode'],
  },
  {
    name: 'CodePreview',
    file: 'CodePreview.tsx',
    status: 'canonical',
    exports: ['CodePreview', 'componentFromFence'],
    notes: 'Live component preview fences; lazy and locally bounded.',
  },
  {
    name: 'DiffBlock',
    file: 'DiffBlock.tsx',
    status: 'canonical',
    exports: ['DiffBlock', 'InlineDiff'],
    notes: 'Read-only unified/split diff; parsing lives in diff.ts.',
  },
  {
    name: 'MathBlock',
    file: 'MathBlock.tsx',
    status: 'canonical',
    exports: ['MathBlock', 'MathInline', 'KatexMathBlock', 'KatexMathInline'],
    notes: 'KaTeX with trust disabled and a plain-text fallback.',
  },
  {
    name: 'MermaidDiagram',
    file: 'MermaidDiagram.tsx',
    status: 'canonical',
    exports: ['default'],
    notes: 'Strict mermaid, Rust-renderer fallback, sanitized SVG.',
  },
  {
    name: 'MarkdownTable',
    file: 'MarkdownRenderer.tsx',
    status: 'co-located',
    exports: ['MarkdownTable'],
    notes: 'Extracted as a named export of the core renderer.',
  },
  {
    name: 'LinkPreview',
    file: 'MarkdownRenderer.tsx',
    status: 'co-located',
    exports: ['LinkPreview'],
    notes: 'Citation policy plus the in-app browser link handler.',
  },
  {
    name: 'ImagePreview',
    file: 'MarkdownRenderer.tsx',
    status: 'co-located',
    exports: ['ImagePreview'],
    notes: 'Uses the bounded preview command and imageSource policy.',
  },
  {
    name: 'TerminalOutput',
    file: 'TerminalOutput.tsx',
    status: 'canonical',
    exports: ['TerminalOutput'],
  },
  {
    name: 'JsonViewer',
    file: 'JsonViewer.tsx',
    status: 'canonical',
    exports: ['JsonViewer'],
    notes: 'Never throws; invalid or partial JSON is shown verbatim.',
  },
  {
    name: 'GenUIRenderer',
    file: 'GenUIRenderer.tsx',
    status: 'canonical',
    exports: ['GenUiWidget', 'GenUIRenderer', 'parseGenUiSpec', 'isRenderableBlock'],
    notes:
      'One renderer for ADE and IDE; compact is a prop, not a fork. Terminal and raw-source blocks delegate to TerminalOutput and JsonViewer.',
  },
  {
    name: 'LogicCanvas',
    file: 'LogicCanvas.tsx',
    status: 'canonical',
    exports: ['LogicCanvasCard', 'DockedLogicCanvas', 'parseLogicFlow'],
    notes: 'Validated flow JSON; the private graph view is inside this file.',
  },
];

export function markdownRegistryCounts(entries: readonly MarkdownRegistryEntry[] = MARKDOWN_REGISTRY) {
  const counts = { canonical: 0, 'co-located': 0, missing: 0, total: entries.length };
  for (const entry of entries) counts[entry.status] += 1;
  return counts;
}

export function getMarkdownEntry(name: string): MarkdownRegistryEntry | undefined {
  return MARKDOWN_REGISTRY.find((entry) => entry.name === name);
}
