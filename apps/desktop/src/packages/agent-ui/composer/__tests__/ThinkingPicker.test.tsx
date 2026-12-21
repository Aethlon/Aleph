import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

const { setProfile, setModel } = vi.hoisted(() => ({
  setProfile: vi.fn(),
  setModel: vi.fn(),
}));

vi.mock('../../../../store', () => ({
  useStore: (selector: (state: unknown) => unknown) =>
    selector({
      profile: {
        aiEditApiProvider: 'openai',
        aiModel: 'gpt-5',
        aiThinkingMode: 'on',
        aiThinkingLevel: 'medium',
      },
      setProfile,
    }),
}));

vi.mock('../../../../lib/providerModels', () => ({
  useProviderModels: () => ({
    models: [{ id: 'gpt-5', supports_thinking: true, thinking_levels: ['low', 'medium', 'high'] }],
  }),
}));

vi.mock('../../../../lib/api/providers', () => ({
  providerSetModel: (...args: unknown[]) => {
    setModel(...args);
    return Promise.resolve();
  },
}));

import ThinkingPicker, {
  currentThinkingKey,
  thinkingOptionsFor,
} from '../ThinkingPicker';

describe('ThinkingPicker menu', () => {
  beforeEach(() => {
    setProfile.mockReset();
    setModel.mockReset();
  });

  it('opens a menu focused on the current level and supports arrow keys', async () => {
    const user = userEvent.setup();
    render(<ThinkingPicker />);
    const trigger = screen.getByRole('button', { name: 'Thinking level: Medium' });
    expect(trigger).toHaveAttribute('aria-haspopup', 'menu');

    await user.click(trigger);
    expect(await screen.findByRole('menu', { name: 'Choose thinking level' })).toBeInTheDocument();
    expect(screen.getByRole('menuitemradio', { name: 'Medium' })).toHaveFocus();
    expect(screen.getByRole('menuitemradio', { name: 'Medium' })).toHaveAttribute('aria-checked', 'true');

    await user.keyboard('{ArrowDown}');
    expect(screen.getByRole('menuitemradio', { name: 'High' })).toHaveFocus();
    await user.keyboard('{Home}');
    expect(screen.getByRole('menuitemradio', { name: 'Default' })).toHaveFocus();

    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());
    expect(trigger).toHaveFocus();
  });

  it('persists the chosen level and closes the menu', async () => {
    const user = userEvent.setup();
    render(<ThinkingPicker />);
    await user.click(screen.getByRole('button', { name: 'Thinking level: Medium' }));
    await user.click(await screen.findByRole('menuitemradio', { name: 'Low' }));

    expect(setProfile).toHaveBeenCalledWith({ aiThinkingMode: 'on', aiThinkingLevel: 'low' });
    expect(setModel).toHaveBeenCalledWith('openai', 'gpt-5', 'on', 'low');
    await waitFor(() => expect(screen.queryByRole('menu')).toBeNull());
  });

  it('marks the selected level with the check and the popover wash', async () => {
    const user = userEvent.setup();
    render(<ThinkingPicker />);
    await user.click(screen.getByRole('button', { name: 'Thinking level: Medium' }));

    const menu = await screen.findByRole('menu', { name: 'Choose thinking level' });
    // Same surface tokens as the model picker popover (8px card radius).
    expect(menu.style.border).toContain('var(--border-subtle)');
    expect(menu.style.boxShadow).toContain('var(--elevation-modal)');
    expect(menu.style.background).toContain('var(--bg-panel)');
    expect(menu.style.borderRadius).toContain('var(--radius-input)');

    const selected = screen.getByRole('menuitemradio', { name: 'Medium' });
    // Same selected wash as the model picker's selected row.
    expect(selected.style.background).toContain('var(--overlay-active)');
    expect(selected).toHaveAttribute('data-selected', 'true');
    expect(selected.querySelector('svg')).not.toBeNull();
    const other = screen.getByRole('menuitemradio', { name: 'Low' });
    expect(other).not.toHaveAttribute('data-selected');
    expect(other.querySelector('svg')).toBeNull();
  });

  it('shares one reasoning option list with the model picker', () => {
    expect(
      thinkingOptionsFor({ thinking_levels: ['low', 'high'] }).map((option) => option.label),
    ).toEqual(['Default', 'Low', 'High']);
    // No advertised levels: the generic fallback plus an explicit Off.
    expect(
      thinkingOptionsFor({ thinking_levels: [] }).map((option) => option.key),
    ).toEqual(['default', 'low', 'medium', 'high', 'max', 'off']);

    expect(currentThinkingKey({ aiThinkingMode: 'on', aiThinkingLevel: 'high' })).toBe('high');
    expect(currentThinkingKey({ aiThinkingMode: 'off' })).toBe('off');
    expect(currentThinkingKey({})).toBe('default');
  });
});
