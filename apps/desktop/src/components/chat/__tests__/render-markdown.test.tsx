import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { Markdown, MarkdownBlocks } from '../../../packages/markdown/MarkdownRenderer';
import { parseMarkdown } from '../../../packages/markdown/markdown-ast';

const openInHaruBrowserMock = vi.hoisted(() => vi.fn());
const attachmentPreviewMock = vi.hoisted(() => vi.fn());

vi.mock('../../../lib/openInHaruBrowser', () => ({
  openInHaruBrowser: openInHaruBrowserMock,
}));

vi.mock('../../../lib/api/harness', () => ({
  harnessAttachmentPreview: attachmentPreviewMock,
}));

// Mermaid renders through a Tauri command that does not exist in jsdom.
vi.mock('../../../packages/markdown/MermaidDiagram', () => ({
  default: ({ code }: { code: string }) => <div data-testid="mermaid">{code}</div>,
}));

describe('Markdown', () => {
  beforeEach(() => {
    openInHaruBrowserMock.mockReset();
    attachmentPreviewMock.mockReset();
  });

  it('keeps multi-digit ordered markers on one line and starts at the explicit number', () => {
    const { container } = render(<Markdown>{'9. nine\n10. ten\n11. eleven'}</Markdown>);
    const markers = Array.from(container.querySelectorAll<HTMLElement>('.haru-md-list-marker'));
    expect(markers.map((marker) => marker.textContent)).toEqual(['9.', '10.', '11.']);
    expect(markers.every((marker) => marker.style.whiteSpace === 'nowrap')).toBe(true);
    expect(markers[0]?.style.minWidth).toBe('3ch');
    expect(markers[0]?.getAttribute('data-ordered')).toBe('true');
  });

  it('renders a numeric public source as the compact inline citation', () => {
    const { container } = render(
      <Markdown>{'A claim [1](https://docs.example.com/a) and [docs](https://example.com/docs).'}</Markdown>,
    );
    const citation = screen.getByRole('button', { name: 'Source: docs.example.com' });
    expect(citation).toHaveAttribute('data-compact', 'true');
    expect(citation).toHaveTextContent('1');
    expect(container.querySelector('.haru-citation-trigger')).toBe(citation);
    expect(screen.getByRole('link', { name: 'docs' })).toHaveAttribute(
      'href',
      'https://example.com/docs',
    );

    fireEvent.focus(citation);
    const cardLink = screen.getByRole('link', { name: /docs\.example\.com/ });
    expect(cardLink).toHaveAttribute('href', 'https://docs.example.com/a');
    fireEvent.blur(citation, { relatedTarget: document.body });
    expect(screen.queryByRole('link', { name: /docs\.example\.com/ })).toBeNull();
  });

  it('renders bare [1] and 【2】 markers as compact inline citations from sources', () => {
    render(
      <Markdown
        sources={[
          { url: 'https://docs.example.com/a', title: 'Docs' },
          { url: 'https://pages.example.org/b', title: 'Page' },
        ]}
      >
        {'See the guide [1] and the page 【2】 for details.'}
      </Markdown>,
    );
    const first = screen.getByRole('button', { name: 'Source: docs.example.com' });
    const second = screen.getByRole('button', { name: 'Source: pages.example.org' });
    expect(first).toHaveAttribute('data-compact', 'true');
    expect(first).toHaveTextContent('1');
    expect(second).toHaveTextContent('2');
    expect(screen.getByText(/See the guide/)).toBeInTheDocument();
  });

  it('leaves unknown bare markers as plain text when no source matches', () => {
    render(<Markdown sources={[{ url: 'https://docs.example.com/a' }]}>{'No source [9].'}</Markdown>);
    expect(screen.queryByRole('button', { name: /Source:/ })).toBeNull();
    expect(screen.getByText('No source [9].')).toBeInTheDocument();
  });

  it('leaves numeric links to loopback hosts as ordinary links', () => {
    const { container } = render(<Markdown>{'[1](http://localhost:1420/private)'}</Markdown>);
    expect(container.querySelector('.haru-citation-trigger')).toBeNull();
    expect(screen.getByRole('link', { name: '1' })).toHaveAttribute(
      'href',
      'http://localhost:1420/private',
    );
  });

  it('previews a contained local image through the bounded backend command', async () => {
    attachmentPreviewMock.mockResolvedValue('data:image/png;base64,AAAA');
    const { container } = render(
      <Markdown baseDir="C:/work/sample-project">
        {'![Chart](.haru/attachments/fake-shot.png)'}
      </Markdown>,
    );
    const image = await screen.findByRole('img', { name: 'Chart' });
    expect(image).toHaveAttribute('src', 'data:image/png;base64,AAAA');
    expect(container.querySelector('img')?.getAttribute('src')).not.toContain('asset');
    expect(attachmentPreviewMock).toHaveBeenCalledWith(
      'C:/work/sample-project',
      'C:/work/sample-project/.haru/attachments/fake-shot.png',
    );
  });

  it('refuses a local image outside the checkout before requesting a preview', () => {
    const { container } = render(
      <Markdown baseDir="C:/work/sample-project">{'![Secret](../secret.png)'}</Markdown>,
    );
    expect(container.querySelector('img')).toBeNull();
    expect(screen.getByText('Image outside this project')).toBeInTheDocument();
    expect(attachmentPreviewMock).not.toHaveBeenCalled();
  });

  it('previews an absolute Windows path that stays inside the project', async () => {
    attachmentPreviewMock.mockResolvedValue('data:image/png;base64,AAAA');
    render(
      <Markdown baseDir="C:/work/sample-project">
        {'![Windows shot](C:\\work\\sample-project\\assets\\fake-shot.png)'}
      </Markdown>,
    );
    expect(await screen.findByRole('img', { name: 'Windows shot' })).toHaveAttribute(
      'src',
      'data:image/png;base64,AAAA',
    );
    expect(attachmentPreviewMock).toHaveBeenCalledWith(
      'C:/work/sample-project',
      'C:/work/sample-project/assets/fake-shot.png',
    );
  });

  it('asks the reader to attach an outside-project Pictures image', () => {
    render(
      <Markdown baseDir="C:/work/sample-project">
        {'![Pictures shot](C:\\Users\\example\\Pictures\\fake-shot.png)'}
      </Markdown>,
    );
    expect(screen.getByText('Image outside this project')).toBeInTheDocument();
    expect(screen.getByText(/Attach files/)).toBeInTheDocument();
    expect(screen.getByText(/\.haru\/attachments/)).toBeInTheDocument();
    expect(attachmentPreviewMock).not.toHaveBeenCalled();
  });

  it('rejects a drive-relative Windows path as ambiguous', () => {
    render(
      <Markdown baseDir="C:/work/sample-project">{'![Drive](C:assets\\fake-shot.png)'}</Markdown>,
    );
    expect(screen.getByText('Image path is incomplete')).toBeInTheDocument();
    expect(attachmentPreviewMock).not.toHaveBeenCalled();
  });

  it('renders a fallback when the backend refuses a lexically contained path', async () => {
    attachmentPreviewMock.mockRejectedValueOnce(new Error('it is outside this project'));
    render(
      <Markdown baseDir="C:/work/sample-project">{'![Linked](assets/linked-shot.png)'}</Markdown>,
    );
    expect(await screen.findByText('Image unavailable')).toBeInTheDocument();
    expect(screen.queryByRole('img', { name: 'Linked' })).toBeNull();
  });

  it('does not auto-load a remote Markdown image', () => {
    const { container } = render(
      <Markdown>{'![Remote](https://example.com/fake-shot.png)'}</Markdown>,
    );
    expect(container.querySelector('img')).toBeNull();
    expect(screen.getByText('Remote image not loaded')).toBeInTheDocument();
    expect(screen.getByRole('link', { name: 'Open image' })).toHaveAttribute(
      'href',
      'https://example.com/fake-shot.png',
    );
  });

  it('blocks SVG data images', () => {
    const { container } = render(
      <Markdown>{'![Logo](data:image/svg+xml;base64,AAAA)'}</Markdown>,
    );
    expect(container.querySelector('img')).toBeNull();
    expect(screen.getByText('Image not shown')).toBeInTheDocument();
  });

  it('routes chat links into the in-app browser when it is available', () => {
    openInHaruBrowserMock.mockReturnValueOnce(true);
    render(<Markdown>{'[docs](https://haru.dev)'}</Markdown>);
    const link = screen.getByRole('link', { name: 'docs' });
    // `fireEvent` returns false when the handler cancelled the platform open.
    expect(fireEvent.click(link)).toBe(false);
    expect(openInHaruBrowserMock).toHaveBeenCalledWith('https://haru.dev');
    expect(link).toHaveAttribute('target', '_blank');
  });

  it('renders a heading and a paragraph', () => {
    render(<Markdown>{'# Title\n\nSome prose.'}</Markdown>);
    expect(screen.getByRole('heading', { name: 'Title' })).toBeInTheDocument();
    expect(screen.getByText('Some prose.')).toBeInTheDocument();
  });

  it('renders inline emphasis, code and a link', () => {
    render(<Markdown>{'a **b** *c* `d` [e](https://haru.dev)'}</Markdown>);
    expect(screen.getByText('b').tagName).toBe('STRONG');
    expect(screen.getByText('c').tagName).toBe('EM');
    expect(screen.getByText('d').tagName).toBe('CODE');
    const link = screen.getByRole('link', { name: 'e' });
    expect(link).toHaveAttribute('href', 'https://haru.dev');
    expect(link).toHaveAttribute('rel', 'noopener noreferrer');
  });

  it('renders a table with the delimiter row honoured', () => {
    render(<Markdown>{'| Name | N |\n| :--- | --: |\n| a | 1 |'}</Markdown>);
    const header = screen.getByRole('columnheader', { name: 'Name' });
    const right = screen.getByRole('columnheader', { name: 'N' });
    expect(right).toHaveStyle({ textAlign: 'right' });
    expect(header).toHaveStyle({ textAlign: 'left' });
    expect(screen.getByRole('cell', { name: '1' })).toBeInTheDocument();
  });

  it('renders a nested list', () => {
    render(<Markdown>{'- outer\n  - inner\n- sibling'}</Markdown>);
    const items = screen.getAllByRole('listitem');
    // Two top-level items plus the single nested one.
    expect(items).toHaveLength(3);
    expect(items.some((li) => li.querySelector('ul'))).toBe(true);
  });

  it('renders an ordered list and a task list', () => {
    const { container } = render(<Markdown>{'1. one\n2. two\n\n- [x] done\n- [ ] todo'}</Markdown>);
    expect(screen.getByText('one')).toBeInTheDocument();
    expect(container.querySelector('ol')).not.toBeNull();
    expect(container.innerHTML).toContain('line-through');
  });

  it('renders a blockquote', () => {
    const { container } = render(<Markdown>{'> quoted text'}</Markdown>);
    expect(container.querySelector('blockquote')?.textContent).toContain('quoted text');
  });

  it('renders an unterminated fence as a code block rather than losing the text', () => {
    render(<Markdown>{'```ts\nconst a = 1;'}</Markdown>);
    // The code block is a <pre>; the content must still be there.
    expect(screen.getByText(/const a = 1;/)).toBeInTheDocument();
  });

  it('uses the dedicated assistant prose step for chat paragraphs', () => {
    const { container } = render(<Markdown>{'A short assistant reply.'}</Markdown>);
    const paragraph = container.querySelector('p');
    expect(paragraph?.style.fontSize).toBe('var(--font-assistant-size)');
    expect(paragraph?.style.lineHeight).toBe('var(--font-assistant-leading)');
  });

  it('renders a fence containing markdown as inert code', () => {
    const { container } = render(<Markdown>{'```\n# not a heading\n- not a list\n```'}</Markdown>);
    expect(container.querySelector('h1')).toBeNull();
    expect(container.querySelector('ul')).toBeNull();
    expect(screen.getByText(/# not a heading/)).toBeInTheDocument();
  });

  it('routes a mermaid fence to the diagram renderer', async () => {
    render(<Markdown>{'```mermaid\ngraph TD\nA-->B\n```'}</Markdown>);
    // The diagram renderer is lazy-loaded, so it resolves one tick later.
    expect(await screen.findByTestId('mermaid')).toHaveTextContent('graph TD');
  });

  it('exposes a valid logic flow as a canvas card', async () => {
    const flow = {
      title: 'Choose an option',
      steps: [
        { id: 'check', title: 'Check choice', detail: 'Check that the option exists.' },
        { id: 'save', title: 'Save choice', detail: 'Store the selected option.', code: 'save(choice)' },
      ],
      edges: [{ from: 'check', to: 'save', label: 'Valid' }],
    };
    render(<Markdown>{['```haru-flow', JSON.stringify(flow), '```'].join('\n')}</Markdown>);
    expect(await screen.findByRole('button', { name: 'Open logic canvas' })).toBeInTheDocument();
    expect(screen.getByText(flow.title, { selector: '.haru-logic-card > span' })).toBeInTheDocument();
  });

  it('keeps the source of a flow with a missing endpoint accessible', async () => {
    const source = JSON.stringify({
      title: 'Broken flow',
      steps: [{ id: 'start', title: 'Start', detail: 'Begin.' }],
      edges: [{ from: 'start', to: 'missing' }],
    });
    render(<Markdown>{['```haru-flow', source, '```'].join('\n')}</Markdown>);
    expect(screen.queryByRole('button', { name: 'Open logic canvas' })).toBeNull();
    expect(await screen.findByText(source)).toBeInTheDocument();
  });

  it('routes untagged mermaid-looking code to the diagram renderer', async () => {
    render(<Markdown>{'```\nflowchart LR\nA --> B\n```'}</Markdown>);
    expect(await screen.findByTestId('mermaid')).toBeInTheDocument();
  });

  it('renders a thematic break and a display-math block', async () => {
    const { container } = render(<Markdown>{'---\n\n$$\nE = mc^2\n$$'}</Markdown>);
    expect(container.querySelector('hr')).not.toBeNull();
    // KaTeX is lazy-loaded; the raw TeX is the stand-in until it arrives.
    await waitFor(() => expect(container.innerHTML).toContain('katex'), { timeout: 8000 });
  });

  it('renders nothing for an empty document', () => {
    const { container } = render(<Markdown>{''}</Markdown>);
    expect(container).toBeEmptyDOMElement();
  });

  it('escapes raw HTML instead of mounting it', () => {
    const { container } = render(<Markdown>{'<img src=x onerror="alert(1)">'}</Markdown>);
    expect(container.querySelector('img')).toBeNull();
    expect(container.textContent).toContain('<img');
  });

  it('uses no literal colour in the rendered markup', () => {
    const { container } = render(
      <Markdown>{'# h\n\ntext **b**\n\n- a\n\n| a |\n| --- |\n| 1 |\n\n> q'}</Markdown>,
    );
    expect(container.innerHTML).not.toMatch(/#[0-9a-f]{6}\b/i);
    expect(container.innerHTML).not.toMatch(/rgba?\(/i);
  });

  it('renders the harness JSON envelope as a readable report', () => {
    const raw = `${JSON.stringify({
      explanation: '## Review\n\n**Good news** first. Nothing was half-written.\n\n- one\n- two',
      summary: 'Routing issues identified',
      findings: [
        'app/(tabs)/products.tsx does not compile',
        { description: 'No category tap-through route', file: 'app/categories.tsx' },
      ],
      done: false,
    })}\n\n\`\`\`question\n{"question":"Start with the broken file?","options":["Yes","No"]}\n\`\`\``;

    const { container } = render(<Markdown hideQuestion>{raw}</Markdown>);

    // The escaped envelope never reaches the transcript.
    expect(container.textContent).not.toContain('{"explanation"');
    expect(container.textContent).not.toContain('\\n');
    expect(screen.getByRole('heading', { name: 'Review' })).toBeInTheDocument();
    expect(screen.getByText('Good news').tagName).toBe('STRONG');
    expect(screen.getByText('Findings')).toBeInTheDocument();
    expect(screen.getByText('app/(tabs)/products.tsx does not compile')).toBeInTheDocument();
    expect(screen.getByText('app/categories.tsx')).toBeInTheDocument();
    expect(screen.getByText('Routing issues identified')).toBeInTheDocument();
    expect(screen.getByText('In progress')).toBeInTheDocument();
    // The question fence after the envelope is docked by the agent window,
    // never rendered inline in the transcript.
    expect(screen.queryByText('Start with the broken file?')).not.toBeInTheDocument();
    expect(screen.queryByText('Yes')).not.toBeInTheDocument();
  });

  it('unwraps a fenced JSON envelope and drops a trailing question', () => {
    const raw =
      '```json\n{"explanation":"All checks pass.","summary":"Green","findings":[],"done":true}\n```\n\n' +
      '```question\n{"question":"Ship it?","options":["Ship"]}\n```';
    render(<Markdown hideQuestion>{raw}</Markdown>);
    expect(screen.getByText('All checks pass.')).toBeInTheDocument();
    expect(screen.getByText('Complete')).toBeInTheDocument();
    expect(screen.queryByText('Ship it?')).not.toBeInTheDocument();
  });

  it('leaves ordinary JSON objects alone', () => {
    const { container } = render(<Markdown>{'{"foo":"bar","count":2}'}</Markdown>);
    expect(container.textContent).toContain('"foo"');
    expect(screen.queryByText('Findings')).toBeNull();
  });

  it('does not print a half-streamed envelope as escaped JSON', () => {
    render(<Markdown>{'{"explanation":"Working on the routing issue'}</Markdown>);
    expect(screen.getByText(/Writing result/)).toBeInTheDocument();
  });

  it('removes a tool-call JSON line from the visible prose', () => {
    const raw = [
      'Running the check now.',
      '{"id":"chatcmpl-tool-1","name":"run_command","arguments":{"command":"npm test"}}',
      'The check continues below.',
    ].join('\n');
    const { container } = render(<Markdown>{raw}</Markdown>);
    expect(container.textContent).not.toContain('chatcmpl-tool');
    expect(container.textContent).toContain('Running the check now.');
    expect(container.textContent).toContain('The check continues below.');
  });

  it('salvages an envelope whose explanation has an unescaped quote', () => {
    const raw =
      '{"explanation":"The only "tap" action was delete. Everything else works.","summary":"One fix","findings":["categories"],"done":false}';
    const { container } = render(<Markdown>{raw}</Markdown>);
    expect(container.textContent).not.toContain('{"explanation"');
    expect(screen.getByText(/The only/)).toBeInTheDocument();
    expect(screen.getByText(/tap/)).toBeInTheDocument();
    expect(screen.getByText('One fix')).toBeInTheDocument();
    expect(screen.getByText('In progress')).toBeInTheDocument();
  });
});

describe('MarkdownBlocks (document variant)', () => {
  it('renders the same structure with document typography', () => {
    const { container } = render(
      <MarkdownBlocks nodes={parseMarkdown('# Doc\n\nbody text')} variant="document" />,
    );
    const heading = screen.getByRole('heading', { name: 'Doc' });
    expect(heading.tagName).toBe('H1');
    expect(container.querySelector('[data-variant]')).toBeNull();
  });
});
