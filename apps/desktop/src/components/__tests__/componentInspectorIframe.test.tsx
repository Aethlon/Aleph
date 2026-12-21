// @vitest-environment jsdom
import { describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen } from '@testing-library/react';

vi.mock('../../lib/api/components', async () => {
  const actual = await vi.importActual<typeof import('../../lib/api/components')>('../../lib/api/components');
  return {
    ...actual,
    componentPreviewDocument: vi.fn(async () => 'http://127.0.0.1:4100/preview.html'),
  };
});

import ComponentDiagram from '../ComponentDiagram';
import {
  HARU_COMPOSER_QUOTE_EVENT,
  HARU_INSPECT_MSG,
  HARU_PROTOTYPE_SELECTION_EVENT,
  HARU_SELECTED_MSG,
  MAX_SELECTION_BYTES,
  formatElementQuoteText,
  type ComposerElementQuoteDetail,
  type PrototypeSelectionDetail,
} from '../../lib/api/componentInspector';

const previewFiles = [
  {
    path: 'index.html',
    content: '<div id="root">\n  <button id="cta" class="primary">Save</button>\n</div>',
  },
];

const rawSelection = {
  selector: 'button#cta.primary',
  tag: 'button',
  label: '<button> "Save"',
  text: 'Save',
  props: { id: 'cta', password: 'hunter2', 'data-token': 'abc' },
  computedStyles: { display: 'inline-flex', color: 'rgb(0, 0, 0)', padding: '8px 12px' },
  rect: { x: 10, y: 20, width: 120, height: 36 },
  childComponents: ['Icon', 'Icon'],
  domPath: 'body > button#cta',
  textPreview: 'Save',
};

function capture<T>(eventName: string): { events: T[]; stop: () => void } {
  const events: T[] = [];
  const listener = (event: Event) => events.push((event as CustomEvent<T>).detail);
  window.addEventListener(eventName, listener);
  return { events, stop: () => window.removeEventListener(eventName, listener) };
}

function post(frame: HTMLIFrameElement, data: unknown, init: Partial<MessageEventInit> = {}): void {
  const event = new MessageEvent('message', {
    data,
    origin: 'null',
    source: frame.contentWindow,
    ...init,
  });
  act(() => {
    window.dispatchEvent(event);
  });
}

async function mountDiagram(): Promise<HTMLIFrameElement> {
  render(<ComponentDiagram title="Progress Tracker" files={previewFiles} />);
  return (await screen.findByTitle('Progress Tracker component preview')) as HTMLIFrameElement;
}

function startInspect(frame: HTMLIFrameElement): void {
  const postMessage = vi.spyOn(frame.contentWindow as Window, 'postMessage').mockImplementation(() => undefined);
  fireEvent.click(screen.getByRole('button', { name: 'Select element in component' }));
  expect(postMessage).toHaveBeenCalledWith(expect.objectContaining({ type: HARU_INSPECT_MSG, enabled: true }), '*');
}

describe('ComponentDiagram inspector iframe bridge', () => {
  it('quotes the legacy text and attaches structured context from a trusted message', async () => {
    const quotes = capture<ComposerElementQuoteDetail>(HARU_COMPOSER_QUOTE_EVENT);
    const proto = capture<PrototypeSelectionDetail>(HARU_PROTOTYPE_SELECTION_EVENT);
    try {
      const frame = await mountDiagram();
      startInspect(frame);

      post(frame, { type: HARU_SELECTED_MSG, selection: rawSelection });

      expect(quotes.events).toHaveLength(1);
      expect(quotes.events[0].text).toBe(
        formatElementQuoteText('Progress Tracker', undefined, {
          selector: rawSelection.selector,
          tag: rawSelection.tag,
          label: rawSelection.label,
          text: rawSelection.text,
        }),
      );

      fireEvent.click(screen.getByRole('button', { name: 'Attach selection to agent' }));

      expect(proto.events).toHaveLength(1);
      expect(quotes.events).toHaveLength(2);
      expect(quotes.events[1].text).toBe(proto.events[0].summary);

      const attached = proto.events[0].selection;
      expect(attached.componentName).toBe('Progress Tracker');
      expect(attached.props?.password).toBe('[redacted]');
      expect(attached.props?.['data-token']).toBe('[redacted]');
      expect(attached.props?.id).toBe('cta');
      expect(attached.childComponents).toEqual(['Icon']);
      expect(attached.sourceFiles?.[0].path).toBe('index.html');
      expect(attached.sourceFiles?.[0].span?.line).toBe(2);
      expect(attached.sourceRevision).toMatch(/^fnv1a-/);
    } finally {
      quotes.stop();
      proto.stop();
    }
  });

  it('ignores messages from another window, another origin, or an oversized payload', async () => {
    const quotes = capture<ComposerElementQuoteDetail>(HARU_COMPOSER_QUOTE_EVENT);
    try {
      const frame = await mountDiagram();
      startInspect(frame);

      post(frame, { type: HARU_SELECTED_MSG, selection: rawSelection }, { source: window });
      expect(quotes.events).toHaveLength(0);

      post(frame, { type: HARU_SELECTED_MSG, selection: rawSelection }, { origin: 'https://evil.example' });
      expect(quotes.events).toHaveLength(0);

      post(frame, {
        type: HARU_SELECTED_MSG,
        selection: { ...rawSelection, text: 'x'.repeat(MAX_SELECTION_BYTES + 64) },
      });
      expect(quotes.events).toHaveLength(0);

      // A sandboxed frame reports an opaque origin as "null"; the
      // contentWindow identity check is the authoritative guard.
      post(frame, { type: HARU_SELECTED_MSG, selection: rawSelection }, { origin: 'null' });
      expect(quotes.events).toHaveLength(1);
    } finally {
      quotes.stop();
    }
  });
});
