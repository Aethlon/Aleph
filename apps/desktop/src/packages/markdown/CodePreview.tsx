import * as React from 'react';
import type { ComponentFile } from '../../lib/api/components';
import { RenderBoundary } from './ErrorBoundary';

/**
 * Live component previews for `haru-component` / `*-preview` fences.
 *
 * The preview stage is heavy and optional, so it loads lazily and fails
 * locally: a broken chunk or a bad spec keeps the fence source readable
 * instead of taking down the message.
 */

const ComponentDiagram = React.lazy(() => import('../../components/ComponentDiagram'));

const COMPONENT_FENCE_LANGS = new Set([
  'haru-component',
  'component',
  'preview',
  'tsx-preview',
  'jsx-preview',
  'html-preview',
]);

export interface CodePreviewSpec {
  title: string;
  files: ComponentFile[];
}

/**
 * Map one inline source document to the file list the preview stage expects.
 * Shared with the GenUI `preview` block so a `haru-ui` fence carrying
 * `code` + `language` renders through the same engine as a preview fence.
 */
export function previewFilesFromCode(language: string | undefined, code: string): ComponentFile[] {
  const normalized = (language ?? '').trim().toLowerCase();
  const path =
    normalized.startsWith('html') || code.trimStart().startsWith('<')
      ? 'index.html'
      : normalized.startsWith('jsx')
        ? 'App.jsx'
        : 'App.tsx';
  return [{ path, content: code }];
}

/** Parse a preview fence, or return null when the fence is not a preview. */
export function componentFromFence(lang: string | undefined, code: string): CodePreviewSpec | null {
  const normalized = (lang ?? '').trim().toLowerCase();
  if (!COMPONENT_FENCE_LANGS.has(normalized)) return null;
  if (normalized === 'haru-component' || normalized === 'component') {
    try {
      const parsed = JSON.parse(code) as {
        title?: string;
        name?: string;
        files?: Array<{ path?: string; content?: string }>;
      };
      if (parsed && Array.isArray(parsed.files)) {
        const files = parsed.files.filter(
          (f): f is { path: string; content: string } =>
            typeof f?.path === 'string' && typeof f?.content === 'string',
        );
        if (files.length > 0) {
          return { title: parsed.title || parsed.name || 'Component preview', files };
        }
      }
    } catch {
      // Fall through to a single-file preview.
    }
  }
  return { title: 'Component preview', files: previewFilesFromCode(normalized, code) };
}

export interface CodePreviewProps {
  lang?: string;
  code: string;
  closed: boolean;
  onRequestChange?: (answer: string) => void;
}

export function CodePreview({ lang, code, closed, onRequestChange }: CodePreviewProps) {
  const spec = React.useMemo(() => (closed ? componentFromFence(lang, code) : null), [closed, lang, code]);
  if (!spec) return null;

  return (
    <RenderBoundary
      resetKey={code}
      fallback={
        <div className="haru-lazy-widget" data-state="error">
          <span className="haru-lazy-widget-label">Component preview unavailable</span>
          {spec.files[0]?.content && (
            <pre className="haru-lazy-widget-source">{spec.files[0].content}</pre>
          )}
        </div>
      }
    >
      <React.Suspense
        fallback={
          <div className="haru-lazy-widget" role="status" aria-live="polite">
            <span className="haru-lazy-widget-label">Component preview</span>
          </div>
        }
      >
        <ComponentDiagram title={spec.title} files={spec.files} onRequestChange={onRequestChange} />
      </React.Suspense>
    </RenderBoundary>
  );
}
