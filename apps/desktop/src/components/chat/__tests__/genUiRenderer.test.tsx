// @vitest-environment jsdom
import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';

vi.mock('../../../lib/api/components', async () => {
  const actual =
    await vi.importActual<typeof import('../../../lib/api/components')>('../../../lib/api/components');
  return {
    ...actual,
    componentPreviewDocument: vi.fn(async () => 'http://127.0.0.1:4100/preview.html'),
  };
});

import GenUiWidget, {
  evaluateExpr,
  interpolateText,
  MAX_GENUI_PREVIEWS,
  MAX_GENUI_SOURCE_CHARS,
  MAX_PREVIEW_CODE_CHARS,
  parseGenUiSpec,
} from '../../../packages/markdown/GenUIRenderer';
import { Markdown } from '../../../packages/markdown/MarkdownRenderer';
import { HARU_ARCHITECTURE_SPEC, HARU_SHORT_FLOW_SPEC } from './fixtures/haruArchitecture';

describe('GenUiRenderer', () => {
  it('evaluates expressions and templates safely', () => {
    const vars = { cpu: 70, cores: 4 };
    expect(evaluateExpr('cpu * 2', vars)).toBe(140);
    expect(evaluateExpr('if(cpu >= 80, "High load", "Operational")', vars)).toBe('Operational');
    expect(
      interpolateText('CPU {{cpu}}% ({{if(cpu >= 80, "High load", "Operational")}})', {
        cpu: 88,
      }),
    ).toBe('CPU 88% (High load)');
  });

  it('updates live metrics when sliders and theme palettes change and forwards actions', () => {
    const onAnswer = vi.fn();
    const specJson = JSON.stringify({
      title: 'Performance & Theme Studio',
      subtitle: 'Interactive demo',
      badge: '{{if(cpu >= 80, "High load", "Operational")}}',
      badgeTone: '{{if(cpu >= 80, "warn", "ok")}}',
      vars: {
        cpu: 70,
        palette: 'Haru Violet',
        accent: 'oklch(0.62 0.21 285)',
        bg: 'oklch(0.16 0.02 270)',
        surface: 'oklch(0.21 0.02 270)',
        text: 'oklch(0.95 0 0)',
        radius: 12,
      },
      blocks: [
        {
          type: 'metrics',
          items: [
            { label: 'CPU utilization', value: '{{cpu}}%', delta: '{{if(cpu >= 80, "Throttled", "Nominal")}}' },
          ],
        },
        {
          type: 'controls',
          items: [
            { type: 'slider', var: 'cpu', label: 'CPU load', min: 10, max: 100, unit: '%' },
            {
              type: 'palette',
              var: 'palette',
              label: 'Theme preset',
              palettes: [
                { label: 'Haru Violet', accent: 'oklch(0.62 0.21 285)', radius: 12 },
                { label: 'Emerald Night', accent: 'oklch(0.68 0.17 160)', radius: 8 },
              ],
            },
          ],
        },
        {
          type: 'theme-stage',
          heading: 'Card specimen',
          ctaLabel: 'Apply theme',
        },
      ],
    });

    expect(parseGenUiSpec(specJson)).not.toBeNull();

    render(<GenUiWidget source={specJson} closed={true} onAnswer={onAnswer} />);

    expect(screen.getByText('Operational')).toBeTruthy();
    const slider = screen.getByLabelText('CPU load');
    fireEvent.change(slider, { target: { value: '90' } });
    expect(screen.getByText('High load')).toBeTruthy();
    expect(screen.getByText('Throttled')).toBeTruthy();

    fireEvent.click(screen.getByText('Emerald Night'));
    fireEvent.click(screen.getByText('Apply theme'));
    expect(onAnswer).toHaveBeenCalledTimes(1);
    expect(onAnswer.mock.calls[0]?.[0]).toContain('oklch(0.68 0.17 160)');
  });

  it('renders a repo-grounded architecture flow with expandable stage detail', () => {
    const { container } = render(
      <GenUiWidget source={JSON.stringify(HARU_ARCHITECTURE_SPEC)} closed={true} />,
    );

    expect(screen.getByText('How a HARU turn moves through the stack')).toBeTruthy();
    expect(screen.getByText('React webview')).toBeTruthy();
    expect(screen.getByText('Host boundary')).toBeTruthy();
    expect(screen.getByText('8 stages')).toBeTruthy();
    expect(screen.getByText('8 links')).toBeTruthy();
    expect(screen.getByText('1 branch point')).toBeTruthy();

    const stage = screen.getByRole('button', { name: /Harness loop/ });
    expect(stage.getAttribute('aria-expanded')).toBe('false');
    fireEvent.click(stage);
    expect(stage.getAttribute('aria-expanded')).toBe('true');
    expect(screen.getByText(/HARU owns its loop in Rust/)).toBeTruthy();
    expect(screen.getAllByText('Tool dispatch').length).toBeGreaterThan(1);
    expect(screen.getByText('call tool')).toBeTruthy();
    expect(screen.getByText('backend/src/agent/run_loop.rs')).toBeTruthy();

    // The spec stays behind one quiet icon button.
    expect(container.querySelector('.haru-genui-title')?.textContent).toBe(
      'How a HARU turn moves through the stack',
    );
    expect(screen.getByRole('button', { name: 'View widget source' })).toBeTruthy();
    expect(screen.queryByText('Spec')).toBeNull();
  });

  it('keeps a short chain compact without inventing a generic title', () => {
    const { container } = render(
      <GenUiWidget source={JSON.stringify(HARU_SHORT_FLOW_SPEC)} closed={true} />,
    );

    expect(screen.getByText('A focused edit')).toBeTruthy();
    expect(screen.getByText('3 stages')).toBeTruthy();
    expect(screen.getByText('2 links')).toBeTruthy();
    expect(container.querySelector('.haru-genui-title')?.textContent).toBe('A focused edit');
    expect(container.querySelector('.haru-genui-flow-list')?.getAttribute('data-direction')).toBe(
      'horizontal',
    );

    const noTitle = JSON.stringify({
      blocks: [{ type: 'flow', nodes: [{ id: 'one', label: 'Read', role: 'source' }] }],
    });
    const { container: bare } = render(<GenUiWidget source={noTitle} closed={true} />);
    expect(bare.querySelector('.haru-genui-head')).toBeNull();
    expect(bare.textContent).not.toContain('Interactive Widget');
    expect(bare.querySelector('section.haru-genui')?.getAttribute('aria-label')).toBe(
      'Interactive widget',
    );
  });

  it('renders haru-ui and GenUI JSON blocks directly inline inside Markdown chat messages', () => {
    const onAnswer = vi.fn();
    const md = [
      'Here is an interactive demo:',
      '',
      '```json',
      '{"title":"Inline Explainer","blocks":[{"type":"checklist","title":"Steps","items":[{"id":"1","label":"Inspect AST","done":true}]}]}',
      '```',
    ].join('\n');

    render(<Markdown onAnswer={onAnswer}>{md}</Markdown>);
    expect(screen.getByText('Inline Explainer')).toBeTruthy();
    expect(screen.getByText('Inspect AST')).toBeTruthy();
  });
});

describe('haru-ui preview blocks', () => {
  const calculator = '<!doctype html><html><body><button>1</button></body></html>';

  it('renders a fenced haru-ui preview (code + language) as a sandboxed interactive stage', async () => {
    const md = [
      'Here is your calculator:',
      '',
      '```haru-ui',
      JSON.stringify({
        blocks: [
          { type: 'preview', title: 'Calculator (haru-ui test)', language: 'html', code: calculator },
        ],
      }),
      '```',
    ].join('\n');

    render(<Markdown>{md}</Markdown>);

    expect(screen.getByText('Calculator (haru-ui test)')).toBeTruthy();
    const frame = (await waitFor(() =>
      screen.getByTitle('Calculator (haru-ui test) component preview'),
    )) as HTMLIFrameElement;
    expect(frame.getAttribute('sandbox')).toBe('allow-scripts');
    expect(frame.getAttribute('sandbox')).not.toContain('allow-same-origin');
    // The source stays reachable from the widget toolbar.
    expect(screen.getByRole('button', { name: 'View widget source' })).toBeTruthy();
  });

  it('keeps invalid JSON as a code block with one short error line', () => {
    const { container } = render(
      <GenUiWidget source={'{"blocks":[{"type":"preview",'} closed={true} />,
    );
    expect(screen.getByText('Invalid haru-ui block.')).toBeTruthy();
    expect(container.querySelector('.haru-genui')).toBeNull();
    expect(container.textContent).toContain('"blocks"');
  });

  it('skips an unknown block type with a short note', () => {
    const source = JSON.stringify({
      blocks: [{ type: 'holo-deck', scenes: [] }, { type: 'text', body: 'Still here' }],
    });
    render(<GenUiWidget source={source} closed={true} />);
    expect(screen.getByText('Still here')).toBeTruthy();
    expect(screen.getByText('Unknown block type "holo-deck" was skipped.')).toBeTruthy();
  });

  it('skips preview code over the size cap', () => {
    const source = JSON.stringify({
      blocks: [
        {
          type: 'preview',
          title: 'Huge',
          language: 'html',
          code: `<div>${'x'.repeat(MAX_PREVIEW_CODE_CHARS)}</div>`,
        },
        { type: 'text', body: 'Small block stays' },
      ],
    });
    expect(source.length).toBeLessThan(MAX_GENUI_SOURCE_CHARS);
    render(<GenUiWidget source={source} closed={true} />);
    expect(screen.getByText('Small block stays')).toBeTruthy();
    expect(screen.getByText('Preview code is too large and was skipped.')).toBeTruthy();
    expect(screen.queryByTitle(/Huge component preview/)).toBeNull();
  });

  it('caps the number of live previews in one widget', () => {
    const blocks = Array.from({ length: MAX_GENUI_PREVIEWS + 1 }, (_, i) => ({
      type: 'preview',
      title: `Preview ${i}`,
      language: 'html',
      code: '<p>hi</p>',
    }));
    const spec = parseGenUiSpec(JSON.stringify({ blocks }));
    expect(spec?.blocks.filter((block) => block.type === 'preview')).toHaveLength(
      MAX_GENUI_PREVIEWS,
    );
    expect(spec?.notes).toContain(`Only the first ${MAX_GENUI_PREVIEWS} previews are rendered.`);
  });

  it('mounts no preview while the fence is still streaming', () => {
    const partial =
      '{"blocks":[{"type":"preview","language":"html","code":"<!doctype html><script>window.__ran = true</script>';
    const { container } = render(<GenUiWidget source={partial} closed={false} />);
    expect(container.querySelector('iframe')).toBeNull();
    expect(screen.getByText(/Rendering interactive UI/)).toBeTruthy();
  });

  it('leaves a plain code block unaffected', () => {
    const { container } = render(<Markdown>{'```js\nconst answer = 42;\n```'}</Markdown>);
    expect(container.textContent).toContain('const answer = 42;');
    expect(container.querySelector('.haru-genui')).toBeNull();
  });
});
