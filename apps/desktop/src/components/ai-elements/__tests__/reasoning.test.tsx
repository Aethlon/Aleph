// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import { Reasoning } from '../reasoning';

const widget = [
  '```haru-ui',
  JSON.stringify({
    blocks: [
      {
        type: 'cards',
        title: 'Repo map',
        cards: [{ title: 'Web app', body: 'UI', tone: 'info' }],
      },
    ],
  }),
  '```',
].join('\n');

describe('Reasoning', () => {
  it('renders a closed haru-ui fence as a widget once the thought is open', () => {
    const { container } = render(<Reasoning text={`I inspected the repo.\n${widget}`} />);

    // Closed by default: reasoning content is not mounted at all.
    expect(container.querySelector('.haru-genui')).toBeNull();
    expect(screen.queryByText('I inspected the repo.')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: /Thought/ }));
    expect(screen.getByText('I inspected the repo.')).toBeInTheDocument();
    expect(screen.getByText('Repo map')).toBeInTheDocument();
    expect(screen.getByText('Web app')).toBeInTheDocument();
  });

  it('keeps plain reasoning as plain prose, not markdown', () => {
    render(<Reasoning text={'**not bold** and `not code`'} />);
    fireEvent.click(screen.getByRole('button', { name: /Thought/ }));
    expect(screen.getByText('**not bold** and `not code`')).toBeInTheDocument();
    expect(screen.queryByText('not bold')).toBeNull();
  });

  it('does not mount a widget for an unterminated fence', () => {
    const { container } = render(
      <Reasoning text={'```haru-ui\n{"blocks":[{"type":"cards","cards":[{"title":"Half'} />,
    );
    fireEvent.click(screen.getByRole('button', { name: /Thought/ }));
    expect(container.querySelector('.haru-genui')).toBeNull();
    expect(container.textContent).toContain('"cards"');
  });
});
