import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import ThemePicker from '../ThemePicker';

const OPTIONS = [
  { value: 'ashen', label: 'Ashen', swatch: ['#101216', '#191D23', '#242A32', '#6BAF8B'], mode: 'dark' as const },
  { value: 'tokyo', label: 'Tokyo Night', swatch: ['#07080e', '#0d0f18', '#13141e', '#7aa2f7'], mode: 'dark' as const },
  { value: 'nord', label: 'Nord', swatch: ['#141619', '#1a1e25', '#222831', '#88c0d0'], mode: 'dark' as const },
];

afterEach(() => cleanup());

describe('ThemePicker', () => {
  it('filters themes and chooses with the keyboard', async () => {
    const user = userEvent.setup();
    const onChange = vi.fn();
    render(<ThemePicker label="Dark theme" value="ashen" options={OPTIONS} onChange={onChange} />);

    const trigger = screen.getByRole('button', { name: /Dark theme: Ashen/ });
    await user.click(trigger);
    const search = await screen.findByRole('textbox', { name: 'Search dark theme' });
    await user.type(search, 'tok');
    expect(screen.getByRole('menuitemradio', { name: /Tokyo Night/ })).toBeInTheDocument();
    expect(screen.queryByRole('menuitemradio', { name: /Ashen/ })).toBeNull();
    await user.keyboard('{ArrowDown}{Enter}');
    expect(onChange).toHaveBeenCalledWith('tokyo');
    expect(screen.queryByRole('menu')).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(trigger));
  });

  it('closes on Escape without leaking it to the Settings page', async () => {
    const user = userEvent.setup();
    const onWindowKey = vi.fn();
    window.addEventListener('keydown', onWindowKey);
    render(<ThemePicker label="Light theme" value="ashen" options={OPTIONS} onChange={() => {}} />);

    const trigger = screen.getByRole('button', { name: /Light theme: Ashen/ });
    await user.click(trigger);
    await screen.findByRole('menu');
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('menu')).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(trigger));
    const escapeLeaked = onWindowKey.mock.calls.some(
      (call) => (call[0] as KeyboardEvent).key === 'Escape',
    );
    expect(escapeLeaked).toBe(false);
    window.removeEventListener('keydown', onWindowKey);
  });

  it('shows a readable no-results state', async () => {
    const user = userEvent.setup();
    render(<ThemePicker label="Dark theme" value="ashen" options={OPTIONS} onChange={() => {}} />);
    await user.click(screen.getByRole('button', { name: /Dark theme: Ashen/ }));
    const search = await screen.findByRole('textbox', { name: 'Search dark theme' });
    await user.type(search, 'zzz');
    expect(screen.getByText(/No themes match/)).toBeInTheDocument();
  });
});
