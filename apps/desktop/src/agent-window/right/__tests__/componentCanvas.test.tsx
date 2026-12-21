import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import ComponentCanvas from '../ComponentCanvas';
import { buildComponentDocument } from '../../../lib/api/components';
import { globalEventBus } from '../../../lib/agent/stream/event-bus';

const api = vi.hoisted(() => ({
  list: vi.fn(),
  read: vi.fn(),
  remove: vi.fn(),
  preview: vi.fn(),
}));

vi.mock('../../../lib/api/components', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/api/components')>();
  return {
    ...actual,
    componentList: (dir: string) => api.list(dir),
    componentRead: (dir: string, id: string) => api.read(dir, id),
    componentDelete: (dir: string, id: string) => api.remove(dir, id),
    componentPreviewDocument: (html: string) => api.preview(html),
  };
});

const info = {
  id: 'hero-card',
  name: 'Hero Card',
  description: 'A hero with a CTA',
  updated_at: Date.now(),
  file_count: 3,
};

const files = [
  { path: 'index.html', content: '<!doctype html><html><head><link rel="stylesheet" href="styles.css"></head><body><h1>Hi</h1><script src="script.js"></script></body></html>' },
  { path: 'styles.css', content: 'h1{color:tomato}' },
  { path: 'script.js', content: "document.querySelector('h1').dataset.ready='1'" },
];

describe('ComponentCanvas', () => {
  beforeEach(() => {
    api.list.mockReset();
    api.read.mockReset();
    api.remove.mockReset();
    api.preview.mockReset().mockResolvedValue('http://127.0.0.1:1438/preview/test');
  });

  it('shows the empty state and the agent action', async () => {
    api.list.mockResolvedValue([]);
    render(<ComponentCanvas root="C:/project" />);
    expect(await screen.findByText('Design before you wire it up')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Ask the agent for a component/ })).toBeInTheDocument();
  });

  it('renders a multi-file component with CSS and JS inlined', async () => {
    api.list.mockResolvedValue([info]);
    api.read.mockResolvedValue({ info, files });
    render(<ComponentCanvas root="C:/project" />);

    expect((await screen.findAllByText('Hero Card')).length).toBeGreaterThan(0);
    expect((await screen.findAllByText('A hero with a CTA')).length).toBeGreaterThan(0);

    const frame = (await waitFor(() => {
      const el = document.querySelector('.pc-frame') as HTMLIFrameElement | null;
      expect(el?.getAttribute('title')).toBe('Hero Card component');
      return el;
    })) as HTMLIFrameElement;
    const doc = api.preview.mock.calls[0][0] as string;
    expect(frame.getAttribute('src')).toBe('http://127.0.0.1:1438/preview/test');
    expect(doc).toContain('<style data-component-file="styles.css">');
    expect(doc).toContain('h1{color:tomato}');
    expect(doc).toContain('<script data-component-file="script.js">');
    expect(doc).toContain("dataset.ready='1'");
    expect(frame.getAttribute('sandbox')).not.toContain('allow-same-origin');
  });

  it('refreshes immediately on component.saved instead of waiting for the poll', async () => {
    api.list.mockResolvedValue([info]);
    api.read.mockResolvedValue({ info, files });
    render(<ComponentCanvas root="C:/project" />);
    expect((await screen.findAllByText('Hero Card')).length).toBeGreaterThan(0);

    const before = api.list.mock.calls.length;
    act(() => {
      globalEventBus.emit('component.saved', { id: 'hero-card' });
    });
    await waitFor(() => expect(api.list.mock.calls.length).toBeGreaterThan(before));
  });

  it('lists the files in the delete confirmation before deleting', async () => {
    api.list.mockResolvedValue([info]);
    api.read.mockResolvedValue({ info, files });
    api.remove.mockResolvedValue(undefined);
    render(<ComponentCanvas root="C:/project" />);
    const deleteButton = await screen.findByRole('button', { name: 'Delete component' });

    fireEvent.click(deleteButton);
    const dialog = await screen.findByRole('alertdialog', { name: 'Confirm component deletion' });
    for (const file of files) {
      expect(within(dialog).getByText(file.path)).toBeInTheDocument();
    }
    expect(api.remove).not.toHaveBeenCalled();

    fireEvent.click(within(dialog).getByRole('button', { name: /Delete component/ }));
    await waitFor(() => expect(api.remove).toHaveBeenCalledWith('C:/project', 'hero-card'));
  });
});

describe('buildComponentDocument', () => {
  it('inlines linked styles and scripts and appends unlinked ones', () => {
    const doc = buildComponentDocument([
      { path: 'index.html', content: '<html><head></head><body><script src="./app.js"></script></body></html>' },
      { path: 'styles.css', content: '.x{}' },
      { path: 'app.js', content: 'run()' },
    ]);
    expect(doc).toContain('<style data-component-file="styles.css">');
    expect(doc).toContain('<script data-component-file="app.js">');
    expect(doc).not.toContain('src="./app.js"');
  });

  it('compiles a React TSX component when no index.html is provided', () => {
    const doc = buildComponentDocument([
      {
        path: 'Badge.tsx',
        content: 'export function Badge({ label = "Ready" }: { label?: string }) { return <span>{label}</span>; }',
      },
      { path: 'styles.css', content: 'span { font-weight: 600; }' },
    ]);
    expect(doc).toContain('<style data-component-file="styles.css">');
    expect(doc).toContain('function Badge');
    expect(doc).toContain('__haruReact.mount');
  });
});
