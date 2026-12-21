/**
 * ArtifactMarkdown.tsx
 *
 * Renders markdown for the artifact overlay. The parser and renderer are
 * shared with the chat surface (`chat/markdown-ast.ts` +
 * `chat/render-markdown.tsx`) so an artifact and the message that announced it
 * can never disagree about structure - the previous file carried a second,
 * subtly different copy of the parser, and hardcoded hex colours that broke on
 * every theme that is not the default dark one.
 */
import * as React from 'react';
import { MarkdownBlocks } from './chat/render-markdown';
import { parseMarkdown } from './chat/markdown-ast';

export function parseMarkdownForArtifact(text: string): React.ReactNode {
  if (!text) return [];
  return <MarkdownBlocks nodes={parseMarkdown(text)} variant="document" />;
}
