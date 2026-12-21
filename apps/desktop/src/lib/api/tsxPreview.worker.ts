import type { ComponentFile } from './components';
import { buildTsxPreviewHtml } from './tsxPreview';

/**
 * Off-thread TSX/JSX preview compiler.
 *
 * The canvas can otherwise block a frame for the whole scan of a large
 * component source. This worker imports only the compiler (never
 * `components.ts`, which owns the worker handle), so the worker graph cannot
 * reference itself.
 */

interface PreviewWorkerRequest {
  id: number;
  files: ComponentFile[];
  theme: 'dark' | 'light';
}

interface PreviewWorkerReply {
  id: number;
  html?: string;
  error?: string;
}

const scope = globalThis as unknown as {
  onmessage: ((event: MessageEvent<PreviewWorkerRequest>) => void) | null;
  postMessage: (message: PreviewWorkerReply) => void;
};

scope.onmessage = (event) => {
  const request = event.data;
  if (!request || typeof request.id !== 'number') return;
  try {
    const html = buildTsxPreviewHtml(request.files, { theme: request.theme });
    scope.postMessage({ id: request.id, html });
  } catch (cause) {
    scope.postMessage({
      id: request.id,
      error: cause instanceof Error ? cause.message : String(cause),
    });
  }
};
