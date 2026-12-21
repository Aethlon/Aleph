import { parseMarkdownForArtifact } from '../../components/ArtifactMarkdown';
import type { RendererProps } from './rendererTypes';

export type DocumentViewMode = 'rendered' | 'code';

export interface DocumentRendererProps extends RendererProps {
  /** Controlled by the workspace tab bar (Rendered / Code). */
  view?: DocumentViewMode;
}

/**
 * Markdown document artifact viewer. The rendered markdown is the default
 * surface; the workspace tab bar switches between Rendered and Code, and the
 * Code view edits the raw markdown source.
 */
export default function DocumentRenderer({
  source,
  readOnly,
  onChangeSource,
  view = 'rendered',
}: DocumentRendererProps) {
  if (view === 'code') {
    return (
      <div className="haru-artifact-doc-code">
        <textarea
          className="haru-artifact-textarea"
          aria-label="Document source editor"
          value={source}
          readOnly={readOnly}
          spellCheck={false}
          onChange={(event) => onChangeSource(event.target.value)}
        />
      </div>
    );
  }

  return (
    <div className="haru-artifact-doc-rendered haru-artifact-markdown" aria-label="Rendered markdown">
      {source.trim() ? (
        parseMarkdownForArtifact(source)
      ) : (
        <p className="haru-artifact-muted">
          This document is empty. Switch to Code to write markdown.
        </p>
      )}
    </div>
  );
}
