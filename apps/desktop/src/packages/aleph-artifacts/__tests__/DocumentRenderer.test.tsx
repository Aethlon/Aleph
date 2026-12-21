import { render, screen } from '@testing-library/react';
import { expect, it, vi } from 'vitest';
import checkpointCss from '../../../agent-window/styles/checkpoints.css?inline';
import artifactCss from '../artifacts.css?inline';
import DocumentRenderer, { type DocumentRendererProps } from '../DocumentRenderer';

it('keeps the last section of long Markdown in the page scroll area', () => {
  const source = Array.from({ length: 100 }, (_, i) =>
    `## Section ${i + 1}\n\nParagraph ${i + 1}.`).join('\n\n');
  const props: DocumentRendererProps = {
    artifact: {} as DocumentRendererProps['artifact'], source, state: {},
    readOnly: true, saving: false, onChangeSource: vi.fn(),
    onSaveSource: vi.fn(), onSaveState: vi.fn(),
  };
  render(<div className="haru-artifact-detail-surface">
    <style>{artifactCss + checkpointCss}</style>
    <DocumentRenderer {...props} />
  </div>);
  const viewer = screen.getByLabelText('Rendered markdown');
  expect(viewer.querySelectorAll('h2')).toHaveLength(100);
  expect(viewer).toHaveTextContent('Paragraph 100.');
  expect(['', 'none']).toContain(getComputedStyle(viewer).maxHeight);
  expect(['', 'visible']).toContain(getComputedStyle(viewer).overflow);
});
