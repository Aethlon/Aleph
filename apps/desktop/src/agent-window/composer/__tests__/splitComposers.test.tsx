/**
 * Two side-by-side composers must be independent: each pane keeps its own
 * input and persists into its own per-thread draft bucket. Typing in one never
 * touches the other.
 */
import { beforeEach, describe, expect, it } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import ComposerShell from '../ComposerShell';
import { useAgentPrefs } from '../../prefs';

beforeEach(() => {
  useAgentPrefs.setState({ drafts: {} });
});

describe('split composers', () => {
  it('keeps two panes independent and persists drafts per thread', async () => {
    render(
      <>
        <ComposerShell projectRoot="/p" draftKey="t1" streaming={false} onSubmit={() => {}} />
        <ComposerShell projectRoot="/p" draftKey="t2" streaming={false} onSubmit={() => {}} />
      </>,
    );

    const [first, second] = screen.getAllByRole('textbox') as HTMLTextAreaElement[];
    expect(first).toBeDefined();
    expect(second).toBeDefined();

    fireEvent.change(first, { target: { value: 'alpha' } });
    expect(first.value).toBe('alpha');
    expect(second.value).toBe('');

    fireEvent.change(second, { target: { value: 'beta' } });
    expect(first.value).toBe('alpha');
    expect(second.value).toBe('beta');

    // The draft write is debounced; each pane owns its own key.
    await waitFor(
      () => {
        expect(useAgentPrefs.getState().drafts.t1).toBe('alpha');
        expect(useAgentPrefs.getState().drafts.t2).toBe('beta');
      },
      { timeout: 2000 },
    );
  });
});
