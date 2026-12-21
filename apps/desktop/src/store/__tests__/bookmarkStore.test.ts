import { beforeEach, describe, expect, it } from 'vitest';
import {
  bookmarkCount,
  bookmarkLinesFor,
  normalizeBookmarkPath,
  useBookmarkStore,
} from '../bookmarkStore';

beforeEach(() => {
  useBookmarkStore.setState({ bookmarks: {} });
  localStorage.clear();
});

describe('bookmark store', () => {
  it('normalizes Windows separators to one key', () => {
    expect(normalizeBookmarkPath('C:\\proj\\a.ts')).toBe('C:/proj/a.ts');
    useBookmarkStore.getState().toggle('C:\\proj\\a.ts', 4);
    expect(bookmarkLinesFor(useBookmarkStore.getState().bookmarks, 'C:/proj/a.ts')).toEqual([4]);
  });

  it('toggles a line on and off', () => {
    const store = useBookmarkStore.getState();
    store.toggle('C:/a.ts', 3);
    expect(bookmarkLinesFor(useBookmarkStore.getState().bookmarks, 'C:/a.ts')).toEqual([3]);
    useBookmarkStore.getState().toggle('C:/a.ts', 3);
    expect(bookmarkLinesFor(useBookmarkStore.getState().bookmarks, 'C:/a.ts')).toEqual([]);
  });

  it('keeps lines sorted and removes empty files', () => {
    const store = useBookmarkStore.getState();
    store.toggle('C:/a.ts', 9);
    useBookmarkStore.getState().toggle('C:/a.ts', 2);
    useBookmarkStore.getState().toggle('C:/a.ts', 5);
    expect(bookmarkLinesFor(useBookmarkStore.getState().bookmarks, 'C:/a.ts')).toEqual([2, 5, 9]);
    useBookmarkStore.getState().remove('C:/a.ts', 2);
    useBookmarkStore.getState().remove('C:/a.ts', 5);
    useBookmarkStore.getState().remove('C:/a.ts', 9);
    expect(useBookmarkStore.getState().bookmarks).toEqual({});
  });

  it('counts across files', () => {
    useBookmarkStore.getState().toggle('C:/a.ts', 1);
    useBookmarkStore.getState().toggle('C:/b.ts', 2);
    expect(bookmarkCount(useBookmarkStore.getState().bookmarks)).toBe(2);
  });

  it('moves every bookmark under a renamed folder', () => {
    useBookmarkStore.getState().toggle('C:/old/a.ts', 1);
    useBookmarkStore.getState().toggle('C:/old/deep/b.ts', 4);
    useBookmarkStore.getState().moveUnderPath('C:/old', 'C:/new');
    expect(useBookmarkStore.getState().bookmarks).toEqual({
      'C:/new/a.ts': [1],
      'C:/new/deep/b.ts': [4],
    });
  });

  it('clears every bookmark under a deleted folder but leaves siblings', () => {
    useBookmarkStore.getState().toggle('C:/old/a.ts', 1);
    useBookmarkStore.getState().toggle('C:/other/b.ts', 2);
    useBookmarkStore.getState().clearUnderPath('C:/old');
    expect(useBookmarkStore.getState().bookmarks).toEqual({ 'C:/other/b.ts': [2] });
  });
});
