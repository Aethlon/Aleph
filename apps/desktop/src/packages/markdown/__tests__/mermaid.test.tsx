// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import MermaidDiagram, { MAX_MERMAID_SOURCE_CHARS } from '../MermaidDiagram';

describe('MermaidDiagram payload cap', () => {
  it('refuses an oversized diagram source instead of parsing it', async () => {
    const oversized = `graph TD\n${'A-->B\n'.repeat(MAX_MERMAID_SOURCE_CHARS / 5)}`;
    render(<MermaidDiagram code={oversized} />);
    await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent(/too large/i), {
      timeout: 5000,
    });
  });
});
