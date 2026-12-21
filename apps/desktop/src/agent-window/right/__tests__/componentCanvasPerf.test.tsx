import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import ComponentCanvas from '../ComponentCanvas';
import { globalEventBus } from '../../../lib/agent/stream/event-bus';
import {
  getComponentDocumentCacheStats,
  resetComponentApiCaches,
  type ComponentInfo,
} from '../../../lib/api/components';
import { resetTsxPreviewCaches } from '../../../lib/api/tsxPreview';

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

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((res) => {
    resolve = res;
  });
  return { promise, resolve };
}

const infoA = { id: 'a', name: 'Hero A', description: '', updated_at: 0, file_count: 1 };
const infoB = { id: 'b', name: 'Hero B', description: '', updated_at: 0, file_count: 1 };
const filesA = [{ path: 'index.html', content: '<div>A-UNIQUE</div>' }];
const filesB = [{ path: 'index.html', content: '<div>B-UNIQUE</div>' }];

const hideDocument = (hidden: boolean) => {
  Object.defineProperty(document, 'visibilityState', {
    configurable: true,
    get: () => (hidden ? 'hidden' : 'visible'),
  });
};

beforeEach(() => {
  vi.clearAllMocks();
  globalEventBus.clear();
  resetComponentApiCaches();
  resetTsxPreviewCaches();
  api.preview.mockResolvedValue('http://127.0.0.1:1438/preview/test');
});

afterEach(() => {
  vi.useRealTimers();
  delete (document as unknown as Record<string, unknown>).visibilityState;
  globalEventBus.clear();
});

describe('ComponentCanvas load discipline', () => {
  it('suspends the fallback poll while the surface is hidden', async () => {
    api.list.mockResolvedValue([infoA]);
    api.read.mockResolvedValue({ info: infoA, files: filesA });
    render(<ComponentCanvas root="C:/project" />);
    await screen.findAllByText('Hero A');

    vi.useFakeTimers();
    hideDocument(true);
    act(() => {
      document.dispatchEvent(new Event('visibilitychange'));
    });
    api.list.mockClear();
    await act(async () => {
      vi.advanceTimersByTime(30_000);
    });
    expect(api.list).not.toHaveBeenCalled();

    hideDocument(false);
    act(() => {
      document.dispatchEvent(new Event('visibilitychange'));
    });
    await act(async () => {
      vi.advanceTimersByTime(10_000);
    });
    expect(api.list).toHaveBeenCalled();
  });

  it('ignores a read that resolves after the target changed', async () => {
    api.list.mockResolvedValue([infoA, infoB]);
    const readA = deferred<{ info: typeof infoA; files: typeof filesA }>();
    const readB = deferred<{ info: typeof infoB; files: typeof filesB }>();
    api.read.mockImplementation((_root: string, id: string) =>
      id === 'a' ? readA.promise : readB.promise,
    );

    render(<ComponentCanvas root="C:/project" />);
    await screen.findAllByText('Hero A');
    fireEvent.click(screen.getByRole('button', { name: /Hero B/ }));

    await act(async () => {
      readB.resolve({ info: infoB, files: filesB });
      await readB.promise;
    });
    await act(async () => {
      readA.resolve({ info: infoA, files: filesA });
      await readA.promise;
    });

    const calls = api.preview.mock.calls;
    expect(calls[calls.length - 1]?.[0]).toContain('B-UNIQUE');
  });

  it('coalesces saved events and only re-reads the selected component', async () => {
    api.list.mockResolvedValue([infoA, infoB]);
    api.read.mockImplementation((_root: string, id: string) =>
      Promise.resolve({ info: id === 'a' ? infoA : infoB, files: id === 'a' ? filesA : filesB }),
    );

    render(<ComponentCanvas root="C:/project" />);
    await screen.findAllByText('Hero A');
    await waitFor(() => expect(api.read).toHaveBeenCalledTimes(1));

    vi.useFakeTimers();
    api.list.mockClear();
    api.read.mockClear();

    // A save for another component refreshes the list but not this preview.
    act(() => {
      globalEventBus.emit('component.saved', { id: 'b' });
    });
    await act(async () => {
      vi.advanceTimersByTime(300);
    });
    expect(api.list).toHaveBeenCalledTimes(1);
    expect(api.read).not.toHaveBeenCalled();

    // A burst for the selected component is one reload, not one per event.
    api.list.mockClear();
    act(() => {
      globalEventBus.emit('component.saved', { id: 'a' });
      globalEventBus.emit('component.saved', { id: 'a' });
      globalEventBus.emit('component.saved', { id: 'a' });
    });
    await act(async () => {
      vi.advanceTimersByTime(300);
    });
    expect(api.list).toHaveBeenCalledTimes(1);
    expect(api.read).toHaveBeenCalledTimes(1);
  });
});

const MANY: ComponentInfo[] = Array.from({ length: 50 }, (_, index) => ({
  id: `component-${index}`,
  name: `Component ${index}`,
  description: `Prototype ${index}`,
  updated_at: index,
  file_count: 1,
}));

function largeTsx(targetBytes = 500 * 1024): string {
  const row = (i: number) =>
    `      <div className="row-${i}" onClick={() => setCount(count + ${i})} title="row ${i}">\n` +
    `        <span>{title} row ${i}</span>\n` +
    `        <button type="button" disabled={count > ${i}}>{count}</button>\n` +
    `      </div>\n`;
  let body = '';
  let i = 0;
  while (body.length < targetBytes) body += row(i++);
  return (
    `import { useState } from 'react';\n` +
    `export function Big({ title = 'Big' }: { title?: string }) {\n` +
    `  const [count, setCount] = useState(0);\n` +
    `  return (\n    <div className="big">\n${body}    </div>\n  );\n}\n`
  );
}

describe('ComponentCanvas large-project bounds', () => {
  it('builds one document, one preview and one frame for a 500 KB TSX', async () => {
    api.list.mockResolvedValue(MANY);
    api.read.mockImplementation(async (_root: string, id: string) => ({
      info: MANY.find((entry) => entry.id === id) ?? MANY[0],
      files: [{ path: 'Big.tsx', content: largeTsx() }],
    }));

    render(<ComponentCanvas root="C:/project" />);
    await waitFor(() => expect(document.querySelector('.pc-frame')).toBeTruthy());

    const stats = getComponentDocumentCacheStats();
    console.info(
      `[canvas-perf] 50 components / 500 KB: builds=${stats.asyncBuilds} misses=${stats.misses} hits=${stats.hits}`,
    );
    expect(api.list).toHaveBeenCalledTimes(1);
    expect(api.read).toHaveBeenCalledTimes(1);
    expect(api.preview).toHaveBeenCalledTimes(1);
    // One build on the render path; the old code built again in a memo.
    expect(stats.misses).toBe(1);
    expect(stats.hits).toBe(0);

    fireEvent.click(screen.getByRole('button', { name: 'Full screen' }));
    // The full-screen overlay replaces the inline frame instead of adding one.
    expect(document.querySelectorAll('.pc-frame')).toHaveLength(1);
  });
});
