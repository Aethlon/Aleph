import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import { PrMarkdown } from '@aleph/ui/PrMarkdown';

function render(body: string) {
  const root = document.createElement('div');
  root.innerHTML = renderToStaticMarkup(
    <PrMarkdown body={body} repo="example/project" refName="abc123" />,
  );
  return root;
}

describe('shared PR markdown', () => {
  it('resolves repository links and images at the reviewed revision', () => {
    const root = render('[Docs](docs/start.md)\n\n![Screen](demo.png)');
    expect(root.querySelector('a')?.href).toBe('https://github.com/example/project/blob/abc123/docs/start.md');
    expect(root.querySelector('img')?.src).toBe('https://raw.githubusercontent.com/example/project/abc123/demo.png');
  });

  it('renders GitHub attachments, bare URLs, and tables', () => {
    const root = render('<img src="https://github.com/user-attachments/assets/abc" alt="Example">\n\nhttps://example.org/docs\n\n| File |\n| --- |\n| demo |');
    expect(root.querySelector('img')?.alt).toBe('Example');
    expect(root.querySelector('a[href="https://example.org/docs"]')).toBeTruthy();
    expect(root.querySelector('td')?.textContent).toBe('demo');
  });

  it('blocks active HTML and untrusted image requests', () => {
    const root = render('<script>alert(1)</script>\n\n<img src="https://example.org/pixel" onerror="alert(2)">\n\n[bad](javascript:alert%281%29)');
    expect(root.querySelector('script, img, [onerror], a[href^="javascript:"]')).toBeNull();
  });
});
