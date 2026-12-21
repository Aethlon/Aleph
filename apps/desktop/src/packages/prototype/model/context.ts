/**
 * Chat context for the prototype workspace.
 *
 * The drawer never sends on its own: the context block below is attached to
 * whatever the person writes, and is bounded so a canvas with 100 frames and
 * 200 comments cannot stuff a prompt.
 */

import {
  summarizePrototypeSelection,
  type ComponentElementSelection,
} from '../../../lib/api/componentInspector';
import type { CanvasComment, CanvasFrame } from './types';

export const MAX_CONTEXT_COMMENTS = 20;
export const MAX_CONTEXT_FRAMES = 8;
const MAX_CONTEXT_CHARS = 4000;
const MAX_CONTEXT_COMMENT_CHARS = 280;

/** Strip the wrapper's own tags so user text cannot close the block early. */
function safe(value: string): string {
  return value
    .replace(/<\/?prototype-context>/gi, '')
    .split('\u0000')
    .join('');
}

function bound(text: string, max: number): string {
  const clean = text.trim();
  return clean.length > max ? `${clean.slice(0, max - 1)}…` : clean;
}

export interface PrototypeContextInput {
  projectDir: string;
  frames: readonly CanvasFrame[];
  selectedFrameIds?: readonly string[];
  componentNames?: ReadonlyMap<string, string>;
  element?: ComponentElementSelection | null;
  comments?: readonly CanvasComment[];
}

export function buildPrototypeContext(input: PrototypeContextInput): string {
  const selected = new Set(input.selectedFrameIds ?? []);
  const chosen = input.frames.filter((frame) => selected.has(frame.id));
  const frames = chosen.length > 0 ? chosen : input.frames;
  const comments = input.comments ?? [];
  const lines: string[] = ['<prototype-context>'];

  lines.push(`project: ${safe(input.projectDir)}`);
  lines.push(
    `canvas: ${input.frames.length} frame${input.frames.length === 1 ? '' : 's'}, ` +
      `${comments.length} comment${comments.length === 1 ? '' : 's'}`,
  );

  const listed = frames.slice(0, MAX_CONTEXT_FRAMES);
  if (listed.length > 0) {
    lines.push(chosen.length > 0 ? 'selected frames:' : 'frames:');
    for (const frame of listed) {
      const name = frame.componentId
        ? (input.componentNames?.get(frame.componentId) ?? frame.componentId)
        : 'empty';
      lines.push(
        `- ${safe(frame.title)} [${frame.id}] · ${name} · ` +
          `${Math.round(frame.width)}×${Math.round(frame.height)} @ ` +
          `${Math.round(frame.x)},${Math.round(frame.y)}`,
      );
    }
    if (frames.length > listed.length) {
      lines.push(`- … ${frames.length - listed.length} more`);
    }
  }

  if (input.element) {
    const summary = summarizePrototypeSelection(input.element);
    lines.push(`element: ${safe(summary.replace(/\n/g, ' · '))}`);
  }

  if (comments.length > 0) {
    lines.push('comments:');
    for (const comment of comments.slice(0, MAX_CONTEXT_COMMENTS)) {
      const frame = comment.frameId
        ? input.frames.find((entry) => entry.id === comment.frameId)
        : undefined;
      const where = frame ? `[${safe(frame.title)}] ` : '';
      lines.push(
        `- ${where}${safe(bound(comment.text || '(empty note)', MAX_CONTEXT_COMMENT_CHARS))}`,
      );
    }
    if (comments.length > MAX_CONTEXT_COMMENTS) {
      lines.push(`- … ${comments.length - MAX_CONTEXT_COMMENTS} more comments`);
    }
  }

  lines.push('</prototype-context>');
  return bound(lines.join('\n'), MAX_CONTEXT_CHARS + 64);
}

/** Starter prompt for "create a component" from an empty frame or the canvas. */
export function buildComponentCreatePrompt(): string {
  return [
    'Create a new UI component under .haru/components/<name>/ so I can review it on the prototype canvas.',
    'Use clean, modular files (index.html + styles.css + script.js, or <Name>.tsx + optional .css).',
    '',
    'Component: ',
  ].join('\n');
}

/** Starter prompt for turning comment pins into a concrete change request. */
export function buildCommentsPrompt(comments: readonly CanvasComment[]): string {
  if (comments.length === 0) return 'Review the prototype canvas and suggest improvements.';
  const lines = comments
    .slice(0, MAX_CONTEXT_COMMENTS)
    .map((comment, index) => `${index + 1}. ${bound(comment.text, MAX_CONTEXT_COMMENT_CHARS)}`);
  return ['Apply these canvas comments:', '', ...lines].join('\n');
}
