// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { render, screen } from '@testing-library/react';
import { Markdown } from '../MarkdownRenderer';
import { TerminalOutput } from '../TerminalOutput';
import { JsonViewer } from '../JsonViewer';
import { MathBlock, MathInline } from '../MathBlock';

describe('markdown blocks', () => {
  it('renders a table with alignment', () => {
    render(<Markdown>{'| Name | N |\n| :--- | --: |\n| a | 1 |'}</Markdown>);
    expect(screen.getByRole('columnheader', { name: 'Name' })).toHaveStyle({ textAlign: 'left' });
    expect(screen.getByRole('columnheader', { name: 'N' })).toHaveStyle({ textAlign: 'right' });
    expect(screen.getByRole('cell', { name: '1' })).toBeInTheDocument();
  });

  it('leaves an unterminated fence readable', () => {
    render(<Markdown>{'```ts\nlet x = 1;'}</Markdown>);
    expect(screen.getByText(/let x = 1;/)).toBeInTheDocument();
  });

  it('escapes raw HTML', () => {
    const { container } = render(<Markdown>{'<img src=x onerror="alert(1)">'}</Markdown>);
    expect(container.querySelector('img')).toBeNull();
    expect(container.textContent).toContain('<img');
  });

  it('renders terminal output with its command', () => {
    render(<TerminalOutput command="npm test" output="3 passed" status="ok" />);
    expect(screen.getByText('npm test')).toBeInTheDocument();
    expect(screen.getByText('3 passed')).toBeInTheDocument();
  });

  it('pretty-prints valid JSON and keeps invalid JSON verbatim', () => {
    const { rerender } = render(<JsonViewer value={{ a: 1 }} />);
    expect(screen.getByText(/"a": 1/)).toBeInTheDocument();
    rerender(<JsonViewer source={'{"a":'} />);
    expect(screen.getByText('{"a":')).toBeInTheDocument();
  });

  it('renders math blocks and falls back to plain text on bad TeX', () => {
    const { container } = render(<MathBlock tex="E = mc^2" />);
    expect(container.querySelector('.katex')).not.toBeNull();
    const bad = render(<MathInline tex={'\\notacommand{'} />);
    expect(bad.container.textContent).toContain('\\notacommand');
  });
});
