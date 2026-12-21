import { afterEach, describe, expect, it, vi } from 'vitest';
import { copyText } from '../../../packages/markdown/copy';

const originalClipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard');

function setClipboard(writeText: (text: string) => Promise<void>): void {
  Object.defineProperty(navigator, 'clipboard', {
    configurable: true,
    value: { writeText: vi.fn(writeText) },
  });
}

afterEach(() => {
  if (originalClipboard) Object.defineProperty(navigator, 'clipboard', originalClipboard);
  else delete (navigator as { clipboard?: unknown }).clipboard;
});

describe('copyText', () => {
  it('resolves true when the clipboard accepts the text', async () => {
    setClipboard(() => Promise.resolve());
    await expect(copyText('hello')).resolves.toBe(true);
    expect(navigator.clipboard.writeText).toHaveBeenCalledWith('hello');
  });

  it('resolves false instead of rejecting when writeText rejects', async () => {
    setClipboard(() => Promise.reject(new Error('not focused')));
    await expect(copyText('hello')).resolves.toBe(false);
  });

  it('resolves false when writeText throws synchronously', async () => {
    setClipboard(() => {
      throw new Error('insecure context');
    });
    await expect(copyText('hello')).resolves.toBe(false);
  });

  it('never throws on empty input', async () => {
    setClipboard(() => Promise.resolve());
    await expect(copyText('')).resolves.toBe(false);
    expect(navigator.clipboard.writeText).not.toHaveBeenCalled();
  });

  it('falls back to execCommand when the async API is missing', async () => {
    delete (navigator as { clipboard?: unknown }).clipboard;
    const exec = vi.fn().mockReturnValue(true);
    Object.defineProperty(document, 'execCommand', { configurable: true, value: exec });
    await expect(copyText('fallback')).resolves.toBe(true);
    expect(exec).toHaveBeenCalledWith('copy');
    delete (document as { execCommand?: unknown }).execCommand;
  });

  it('resolves false when there is no clipboard and no execCommand', async () => {
    delete (navigator as { clipboard?: unknown }).clipboard;
    await expect(copyText('fallback')).resolves.toBe(false);
  });
});
