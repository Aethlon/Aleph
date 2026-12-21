/**
 * Per-checkout memory for workspace tab content. The panel remounts when the
 * thread changes, so the only way a file target or a canvas selection survives
 * is this module cache. It must be scoped per root, bounded, and never shared
 * between checkouts.
 */
import { beforeEach, describe, expect, it } from 'vitest';
import {
  clearPanelMemory,
  PANEL_MEMORY_CAP,
  readPanelMemory,
  writePanelMemory,
} from '../panelMemory';

beforeEach(() => {
  clearPanelMemory();
});

describe('panelMemory', () => {
  it('starts empty', () => {
    expect(readPanelMemory('C:/a')).toEqual({
      fileTarget: null,
      fileNonce: 0,
      canvasMode: 'components',
      componentTarget: null,
    });
  });

  it('keeps values per root', () => {
    writePanelMemory('C:/a', { fileTarget: 'src/a.ts', fileNonce: 2 });
    writePanelMemory('C:/b', { fileTarget: 'src/b.ts' });

    expect(readPanelMemory('C:/a').fileTarget).toBe('src/a.ts');
    expect(readPanelMemory('C:/a').fileNonce).toBe(2);
    expect(readPanelMemory('C:/b').fileTarget).toBe('src/b.ts');
  });

  it('merges a patch instead of replacing the record', () => {
    writePanelMemory('C:/a', { fileTarget: 'src/a.ts' });
    writePanelMemory('C:/a', { canvasMode: 'plan' });

    expect(readPanelMemory('C:/a')).toMatchObject({
      fileTarget: 'src/a.ts',
      canvasMode: 'plan',
    });
  });

  it('bounds the number of remembered checkouts', () => {
    for (let i = 0; i < PANEL_MEMORY_CAP + 3; i += 1) {
      writePanelMemory(`C:/p${i}`, { fileNonce: 100 + i });
    }

    // The three oldest entries are gone; the newest survive.
    expect(readPanelMemory('C:/p0').fileNonce).toBe(0);
    expect(readPanelMemory('C:/p2').fileNonce).toBe(0);
    expect(readPanelMemory('C:/p3').fileNonce).toBe(103);
    expect(readPanelMemory(`C:/p${PANEL_MEMORY_CAP + 2}`).fileNonce).toBe(PANEL_MEMORY_CAP + 102);
  });

  it('reading refreshes recency', () => {
    for (let i = 0; i < PANEL_MEMORY_CAP; i += 1) {
      writePanelMemory(`C:/q${i}`, { fileNonce: 100 + i });
    }
    // Touch the oldest, then add one more: the second-oldest is evicted.
    readPanelMemory('C:/q0');
    writePanelMemory('C:/qnew', { fileNonce: 199 });

    expect(readPanelMemory('C:/q0').fileNonce).toBe(100);
    expect(readPanelMemory('C:/q1').fileNonce).toBe(0);
    expect(readPanelMemory('C:/qnew').fileNonce).toBe(199);
  });
});
