import { describe, expect, it } from 'vitest';
import { Markdown, MarkdownRenderer } from '../MarkdownRenderer';
import { DiffBlock } from '../DiffBlock';
import { CodeBlock } from '../CodeBlock';
import { parseMarkdown } from '../markdown-ast';

// Old paths must stay live while callers migrate one file at a time.
import { Markdown as ShimMarkdown } from '../../../components/chat/render-markdown';
import { InlineDiff as ShimInlineDiff } from '../../../components/chat/InlineDiff';
import { ChatCodeBlock as ShimChatCodeBlock } from '../../../components/chat-code';
import { parseMarkdown as shimParseMarkdown } from '../../../components/chat/markdown-ast';
import { parseGenUiSpec } from '../GenUIRenderer';
import GenUiShim, { parseGenUiSpec as shimParseGenUiSpec } from '../../../components/chat/GenUiRenderer';
import MermaidShim from '../../../components/MermaidDiagram';
import { KatexMathBlock as ShimKatexBlock } from '../../../components/KatexMath';

describe('compatibility shims', () => {
  it('re-export the same renderers', () => {
    expect(ShimMarkdown).toBe(Markdown);
    expect(MarkdownRenderer).toBe(Markdown);
    expect(ShimInlineDiff).toBe(DiffBlock);
    expect(ShimChatCodeBlock).toBe(CodeBlock);
    expect(shimParseMarkdown).toBe(parseMarkdown);
    expect(shimParseGenUiSpec).toBe(parseGenUiSpec);
    expect(typeof GenUiShim).toBe('function');
    expect(typeof MermaidShim).toBe('function');
    expect(typeof ShimKatexBlock).toBe('function');
  });

  it('parses the same document through the shim', () => {
    expect(shimParseMarkdown('# hi')).toEqual(parseMarkdown('# hi'));
  });
});
