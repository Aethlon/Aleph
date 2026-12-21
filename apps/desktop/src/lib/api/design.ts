import { invoke } from '../transport';

export interface DesignStyleMap {
  [name: string]: string;
}

export interface DesignRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface DesignPick {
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
  styles: DesignStyleMap;
  rect: DesignRect;
  url: string;
  title: string;
}

export interface DesignPreviewStatus {
  open: boolean;
  url: string | null;
}

export interface DesignPoll {
  open: boolean;
  pick: DesignPick | null;
}

/** Accept `localhost:3000`, `127.0.0.1:5173` or a full URL. */
export function normalizePreviewUrl(input: string): string {
  const trimmed = input.trim();
  if (!trimmed) return 'http://localhost:3000';
  if (/^https?:\/\//i.test(trimmed)) return trimmed;
  if (trimmed.startsWith('//')) return `http:${trimmed}`;
  return `http://${trimmed}`;
}

export async function designPreviewOpen(url: string): Promise<DesignPreviewStatus> {
  return invoke<DesignPreviewStatus>('design_preview_open', { url });
}

export async function designPreviewClose(): Promise<void> {
  return invoke<void>('design_preview_close');
}

export async function designPreviewStatus(): Promise<DesignPreviewStatus> {
  return invoke<DesignPreviewStatus>('design_preview_status');
}

export async function designPreviewSetPicker(enabled: boolean): Promise<void> {
  return invoke<void>('design_preview_set_picker', { enabled });
}

export async function designPreviewPoll(): Promise<DesignPoll> {
  return invoke<DesignPoll>('design_preview_poll');
}
