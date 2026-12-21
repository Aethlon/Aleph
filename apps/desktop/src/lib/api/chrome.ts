import { invoke } from '../transport';

/** Chrome bookmarks are the only browser data HARU imports; never secrets. */
export interface ChromeBookmark {
  name: string;
  url: string;
}

export function chromeBookmarks(): Promise<ChromeBookmark[]> {
  return invoke<ChromeBookmark[]>('chrome_bookmarks');
}
