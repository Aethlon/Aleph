import { afterEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import InspectorChip from '../components/InspectorChip';
import {
  HARU_COMPOSER_QUOTE_EVENT,
  HARU_PROTOTYPE_SELECTION_EVENT,
  type ComponentElementSelection,
  type ComposerElementQuoteDetail,
  type PrototypeSelectionDetail,
} from '../../../lib/api/componentInspector';

const SELECTION: ComponentElementSelection = {
  selector: 'button.cta',
  tag: 'button',
  label: '<button> "Get started"',
  text: 'Get started',
  componentId: 'hero-card',
  componentName: 'Hero Card',
  textPreview: 'Get started',
};

describe('InspectorChip', () => {
  const listeners: Array<() => void> = [];
  afterEach(() => {
    for (const off of listeners.splice(0)) off();
  });

  it('emits the existing selection events on attach and hands the detail up', async () => {
    const user = userEvent.setup();
    const selections: PrototypeSelectionDetail[] = [];
    const quotes: ComposerElementQuoteDetail[] = [];
    const onSelection = (event: Event) =>
      selections.push((event as CustomEvent<PrototypeSelectionDetail>).detail);
    const onQuote = (event: Event) =>
      quotes.push((event as CustomEvent<ComposerElementQuoteDetail>).detail);
    window.addEventListener(HARU_PROTOTYPE_SELECTION_EVENT, onSelection);
    window.addEventListener(HARU_COMPOSER_QUOTE_EVENT, onQuote);
    listeners.push(
      () => window.removeEventListener(HARU_PROTOTYPE_SELECTION_EVENT, onSelection),
      () => window.removeEventListener(HARU_COMPOSER_QUOTE_EVENT, onQuote),
    );

    const onAttach = vi.fn();
    render(
      <InspectorChip
        frameTitle="Hero frame"
        componentId="hero-card"
        componentName="Hero Card"
        location=".haru/components/hero-card/"
        selection={SELECTION}
        onAttach={onAttach}
        onClear={vi.fn()}
      />,
    );

    await user.click(screen.getByRole('button', { name: 'Attach selected element to chat' }));

    expect(selections).toHaveLength(1);
    expect(selections[0].componentId).toBe('hero-card');
    expect(selections[0].location).toBe('.haru/components/hero-card/');
    expect(selections[0].summary).toContain('button.cta');
    expect(quotes).toHaveLength(1);
    expect(quotes[0].selector).toBe('button.cta');
    expect(onAttach).toHaveBeenCalledWith(selections[0]);
  });

  it('clears through the explicit action', async () => {
    const user = userEvent.setup();
    const onClear = vi.fn();
    render(
      <InspectorChip
        frameTitle="Hero frame"
        selection={SELECTION}
        onAttach={vi.fn()}
        onClear={onClear}
      />,
    );
    await user.click(screen.getByRole('button', { name: 'Clear element selection' }));
    expect(onClear).toHaveBeenCalledTimes(1);
  });
});
