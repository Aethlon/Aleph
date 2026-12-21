// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { render, screen } from '@testing-library/react';
import {
  GenUiFenceText,
  MAX_GENUI_FENCES_PER_TEXT,
  salvageGenUiFence,
  splitGenUiFences,
} from '../GenUiFences';

const fence = (spec: unknown) => ['```haru-ui', JSON.stringify(spec), '```'].join('\n');

describe('splitGenUiFences', () => {
  it('splits only closed haru-ui fences out of plain text', () => {
    const text = `First I check the repo.\n${fence({ blocks: [{ type: 'text', body: 'map' }] })}\nThen I answer.`;
    const segments = splitGenUiFences(text);
    expect(segments.map((segment) => segment.kind)).toEqual(['text', 'genui', 'text']);
    expect(segments[0].value).toContain('First I check the repo.');
    expect(segments[2].value).toContain('Then I answer.');
    expect(segments[1].value).toContain('"type":"text"');
  });

  it('leaves an unterminated fence as text (streaming safe)', () => {
    const partial = 'Thinking\n```haru-ui\n{"blocks":[{"type":"text"';
    const segments = splitGenUiFences(partial);
    expect(segments).toHaveLength(1);
    expect(segments[0]).toEqual({ kind: 'text', value: partial });
  });

  it('leaves other languages alone', () => {
    const text = '```json\n{"blocks":[{"type":"text","body":"hi"}]}\n```';
    expect(splitGenUiFences(text)).toEqual([{ kind: 'text', value: text }]);
  });

  it('accepts an upper-case language and a trailing info string', () => {
    const text = '``` GenUI json\n{"blocks":[{"type":"text","body":"hi"}]}\n```';
    const segments = splitGenUiFences(text);
    expect(segments.map((segment) => segment.kind)).toEqual(['genui']);
  });

  it('bounds how many widgets one reasoning trace can mount', () => {
    const text = Array.from({ length: MAX_GENUI_FENCES_PER_TEXT + 2 }, (_, i) =>
      fence({ blocks: [{ type: 'text', body: `w${i}` }] }),
    ).join('\n');
    const segments = splitGenUiFences(text);
    expect(segments.filter((segment) => segment.kind === 'genui')).toHaveLength(
      MAX_GENUI_FENCES_PER_TEXT,
    );
    // The overflow fence stays readable as text instead of disappearing.
    const tail = segments[segments.length - 1];
    expect(tail.kind).toBe('text');
    expect(tail.value).toContain(`w${MAX_GENUI_FENCES_PER_TEXT + 1}`);
  });
});

describe('GenUiFenceText', () => {
  it('renders a closed fence as a widget beside the untouched text', () => {
    render(<GenUiFenceText text={`Plan:\n${fence({ blocks: [{ type: 'text', body: 'Inline map' }] })}`} />);
    expect(screen.getByText('Inline map')).toBeInTheDocument();
    expect(screen.getByText(/Plan:/)).toBeInTheDocument();
  });

  it('renders an unsupported block as a one-line note', () => {
    render(<GenUiFenceText text={fence({ blocks: [{ type: 'holo-deck' }] })} />);
    expect(screen.getByText('Unknown block type "holo-deck" was skipped.')).toBeInTheDocument();
  });
});

describe('salvageGenUiFence', () => {
  it('reads the artifact reference from a clipped fence', () => {
    const clipped = '```genui\n{"blocks":[{"artifactId":"art-7","title":"Schema","document":{"nodes":[';
    expect(salvageGenUiFence(clipped)).toEqual({ title: 'Schema', artifactId: 'art-7' });
  });

  it('ignores a closed fence and a fence with no reference', () => {
    expect(salvageGenUiFence(fence({ blocks: [{ type: 'text', body: 'x' }] }))).toBeNull();
    expect(salvageGenUiFence('```genui\n{"blocks":[{"document":{')).toBeNull();
  });
});
