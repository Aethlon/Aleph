import { invoke } from '../transport';

/**
 * A real Chromium webview embedded in the Browser dock. Unlike an iframe it
 * can load sites that set `X-Frame-Options` / `frame-ancestors`.
 */
export interface InlineBounds {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface InlinePick {
  seq: number;
  selector: string;
  tag: string;
  id: string | null;
  classes: string[];
  css: string;
  markup: string;
  markup_truncated: boolean;
  text: string;
  text_truncated: boolean;
  styles: Record<string, string>;
  rect: { x: number; y: number; width: number; height: number };
  url: string;
  title: string;
}

export interface InlinePoll {
  open: boolean;
  pick: InlinePick | null;
}

export function browserInlineOpen(url: string, bounds: InlineBounds, attachOnly = false): Promise<void> {
  return invoke<void>('browser_inline_open', { url, ...bounds, attachOnly });
}

/** Returns false when the pinned surface no longer exists, so the panel can
 * recreate it after a reload or an unexpected close. */
export function browserInlineBounds(bounds: InlineBounds): Promise<boolean> {
  return invoke<boolean>('browser_inline_bounds', { ...bounds });
}

export function browserInlineNavigate(url: string): Promise<void> {
  return invoke<void>('browser_inline_navigate', { url });
}

export function browserInlineReload(): Promise<void> {
  return invoke<void>('browser_inline_reload');
}

export function browserInlineClose(): Promise<void> {
  return invoke<void>('browser_inline_close');
}

export function browserInlineStatus(): Promise<string | null> {
  return invoke<string | null>('browser_inline_status');
}

export function browserInlineSetPicker(enabled: boolean): Promise<void> {
  return invoke<void>('browser_inline_set_picker', { enabled });
}

export function browserInlinePoll(): Promise<InlinePoll> {
  return invoke<InlinePoll>('browser_inline_poll');
}

export function browserInlineSetVisible(visible: boolean): Promise<void> {
  return invoke<void>('browser_inline_set_visible', { visible });
}

export function browserInlineScreenshot(): Promise<string> {
  return invoke<string>('browser_inline_screenshot');
}

export function browserInlineSnapshotHtml(): Promise<string> {
  return invoke<string>('browser_inline_snapshot_html');
}
