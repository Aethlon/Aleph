import { describe, expect, it } from 'vitest';
import {
  HARU_COMPOSER_QUOTE_EVENT,
  HARU_PROTOTYPE_SELECTION_EVENT,
  MAX_SELECTION_BYTES,
  computeSourceRevision,
  emitPrototypeSelection,
  enrichComponentSelection,
  formatComponentCommentsPrompt,
  formatElementQuoteText,
  injectComponentInspector,
  mapSelectionToSourceFiles,
  resolveThemeTokens,
  sanitizeComponentSelection,
  type ComponentElementSelection,
  type ComposerElementQuoteDetail,
  type PrototypeSelectionDetail,
} from '../componentInspector';

const files = [
  {
    path: 'index.html',
    content: '<div id="root">\n  <button id="cta" class="primary">Save</button>\n</div>',
  },
  { path: 'styles.css', content: '.primary {\n  color: red;\n}' },
];

const selection: ComponentElementSelection = {
  selector: 'button#cta.primary',
  tag: 'button',
  label: '<button> "Save"',
  text: 'Save',
};

function capture<T>(eventName: string): { events: T[]; stop: () => void } {
  const events: T[] = [];
  const listener = (event: Event) => events.push((event as CustomEvent<T>).detail);
  window.addEventListener(eventName, listener);
  return { events, stop: () => window.removeEventListener(eventName, listener) };
}

describe('componentInspector', () => {
  it('injects inspector overlay markup once before </body>', () => {
    const html = '<html><body><button class="cta">Save</button></body></html>';
    const instrumented = injectComponentInspector(html);
    expect(instrumented).toContain('id="haru-inspector-script"');
    expect(instrumented).toContain('haru:component-inspect');
    expect(instrumented).toContain('haru:component-element-selected');
    // Structured collectors live in the sandboxed frame.
    expect(instrumented).toContain('computedStyles');
    expect(instrumented).toContain('childComponents');
    expect(instrumented).toContain('domPath');
    expect(instrumented).toContain('parentComponent');
    expect(injectComponentInspector(instrumented)).toBe(instrumented);
  });

  it('formats element quotes for the composer quote widget', () => {
    const quoted = formatElementQuoteText('BrowserNavBar', '.haru/components/browsernavbar', {
      selector: 'div.action-cluster > button.icon-btn',
      tag: 'button',
      label: '<button> "Refresh"',
      text: 'Refresh',
    });
    expect(quoted).toContain('BrowserNavBar (.haru/components/browsernavbar)');
    expect(quoted).toContain('`div.action-cluster > button.icon-btn`');
    expect(quoted).toContain('"Refresh"');
  });

  it('formats queued element selections into actionable prompt text', () => {
    const prompt = formatComponentCommentsPrompt('Browser Nav Bar', '.haru/components/nav-bar/', [
      {
        id: 'elem-1',
        selection: {
          selector: 'button.url-pill',
          tag: 'button',
          label: '<button> "https://example.com"',
          text: 'https://example.com',
        },
        comment: 'Make the omnibox taller with softer border focus',
      },
    ]);

    expect(prompt).toContain('Browser Nav Bar');
    expect(prompt).toContain('.haru/components/nav-bar/');
    expect(prompt).toContain('`button.url-pill`');
    expect(prompt).toContain('Make the omnibox taller with softer border focus');
  });

  describe('sanitization', () => {
    it('bounds fields and drops functions, DOM nodes and unknown style keys', () => {
      const raw = {
        selector: 'button#cta.primary',
        tag: 'BUTTON',
        label: '<button> "Save"',
        text: 'Save',
        domPath: 'body > button#cta',
        textPreview: 'Save',
        props: {
          id: 'cta',
          class: 'primary',
          onclick: () => undefined,
          node: document.createElement('div'),
        },
        computedStyles: { display: 'inline-flex', color: 'red', evil: 'x' },
        rect: { x: 1.234, y: 2, width: 100, height: 30 },
        childComponents: ['Icon', 'Icon', 'Label'],
      };

      const result = sanitizeComponentSelection(raw);
      expect(result).not.toBeNull();
      expect(result?.tag).toBe('button');
      expect(result?.props?.id).toBe('cta');
      expect(result?.props?.onclick).toBe('[unserializable]');
      expect(result?.props?.node).toBe('[unserializable]');
      expect(result?.computedStyles).toEqual({ display: 'inline-flex', color: 'red' });
      expect(result?.rect?.x).toBe(1.23);
      expect(result?.childComponents).toEqual(['Icon', 'Label']);
      expect(() => JSON.stringify(result)).not.toThrow();
    });

    it('redacts credential-like prop keys', () => {
      const result = sanitizeComponentSelection({
        selector: 'input#password',
        tag: 'input',
        props: {
          password: 'hunter2',
          apiToken: 'abc',
          clientSecret: 'shh',
          apiKey: 'xyz',
          bearer: 'Bearer abc',
          authorization: 'Bearer abc',
          safe: 'visible',
        },
      });
      expect(result?.props).toEqual({
        password: '[redacted]',
        apiToken: '[redacted]',
        clientSecret: '[redacted]',
        apiKey: '[redacted]',
        bearer: '[redacted]',
        authorization: '[redacted]',
        safe: 'visible',
      });
    });

    it('rejects oversized and malformed payloads', () => {
      expect(
        sanitizeComponentSelection({
          selector: 'div',
          tag: 'div',
          text: 'x'.repeat(MAX_SELECTION_BYTES + 64),
        }),
      ).toBeNull();
      expect(sanitizeComponentSelection({ selector: 'div' })).toBeNull();
      expect(sanitizeComponentSelection(null)).toBeNull();
      expect(sanitizeComponentSelection(['div'])).toBeNull();
      expect(sanitizeComponentSelection('div')).toBeNull();
    });

    it('keeps legacy selections unchanged in shape', () => {
      const result = sanitizeComponentSelection(selection);
      expect(result).toEqual(selection);
    });
  });

  describe('source mapping', () => {
    it('maps a selection to the matching source file and span', () => {
      const mapped = mapSelectionToSourceFiles(selection, files);
      expect(mapped[0].path).toBe('index.html');
      expect(mapped[0].match).toBe('element');
      expect(mapped[0].span?.line).toBe(2);
      expect(mapped[0].span?.column).toBeGreaterThan(0);
    });

    it('falls back to the entry file when nothing matches', () => {
      const mapped = mapSelectionToSourceFiles({ selector: 'span.unrelated', tag: 'span', label: '', text: '' }, files);
      expect(mapped).toEqual([{ path: 'index.html', match: 'entry' }]);
    });

    it('is deterministic and content-sensitive', () => {
      const base = computeSourceRevision(files);
      expect(base).toMatch(/^fnv1a-[0-9a-f]{8}$/);
      expect(computeSourceRevision([...files].reverse())).toBe(base);
      expect(computeSourceRevision([{ ...files[0], content: `${files[0].content}\n<!-- changed -->` }])).not.toBe(base);
    });
  });

  it('resolves a bounded token subset from the active theme reader', () => {
    const tokens = resolveThemeTokens((name) =>
      name === '--accent' ? '#6FB897' : name === '--bg-base' ? '  #12161A  ' : '',
    );
    expect(tokens).toEqual([
      { name: '--bg-base', value: '#12161A' },
      { name: '--accent', value: '#6FB897' },
    ]);
  });

  it('enriches a selection with component identity, source map, revision and theme', () => {
    const themeTokens = [{ name: '--accent', value: '#6FB897' }];
    const enriched = enrichComponentSelection(selection, {
      componentId: 'hero-card',
      componentName: 'Hero Card',
      files,
      themeTokens,
    });
    expect(enriched.componentId).toBe('hero-card');
    expect(enriched.componentName).toBe('Hero Card');
    expect(enriched.sourceFiles?.[0].path).toBe('index.html');
    expect(enriched.sourceRevision).toMatch(/^fnv1a-/);
    expect(enriched.themeTokens).toEqual(themeTokens);
    expect(enriched.parentComponent).toBe('Hero Card');
  });

  it('emits one structured attach event and the legacy quote path, without sending', () => {
    const proto = capture<PrototypeSelectionDetail>(HARU_PROTOTYPE_SELECTION_EVENT);
    const quotes = capture<ComposerElementQuoteDetail>(HARU_COMPOSER_QUOTE_EVENT);
    try {
      const detail = emitPrototypeSelection('Hero Card', '.haru/components/hero-card/', selection);
      expect(proto.events).toHaveLength(1);
      expect(quotes.events).toHaveLength(1);
      expect(proto.events[0].selection).toBe(selection);
      expect(proto.events[0].nonce).toBe(detail.nonce);
      expect(quotes.events[0].text).toBe(proto.events[0].summary);
      expect(quotes.events[0].selector).toBe(selection.selector);
      expect(proto.events[0].summary).toContain('Prototype selection');
    } finally {
      proto.stop();
      quotes.stop();
    }
  });
});
