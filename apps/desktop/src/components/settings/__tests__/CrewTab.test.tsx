import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));

vi.mock('../../../lib/transport', () => ({
  invoke: invokeMock,
  listen: vi.fn().mockResolvedValue(() => {}),
}));

vi.mock('../../../packages/crew/CrewSettingsForm', () => ({
  CrewSettingsForm: () => <div data-testid="crew-server-form" />,
}));

import CrewTab from '../tabs/CrewTab';

const state = {
  bot_id: 'bot-bug',
  bot_name: 'Bug Hunter',
  enabled: false,
  dir: 'C:/work/alpha',
};

beforeEach(() => {
  invokeMock.mockReset();
  invokeMock.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
    if (cmd === 'bug_hunter_state') return state;
    if (cmd === 'bug_hunter_set_enabled') {
      return { ...state, enabled: Boolean(args?.enabled) };
    }
    throw new Error(`unexpected command ${cmd}`);
  });
});

afterEach(() => {
  cleanup();
});

describe('CrewTab Bug Hunter toggle', () => {
  it('shows the Bug Hunter crew member and toggles it on', async () => {
    const user = userEvent.setup();
    const changed = vi.fn();
    window.addEventListener('haru:bots-changed', changed);
    render(<CrewTab />);

    const toggle = await screen.findByRole('switch', { name: 'Enable Bug Hunter crew member' });
    expect(toggle).toHaveAttribute('aria-checked', 'false');
    expect(await screen.findByText(/Bug Hunter is a Crew member scoped to C:\/work\/alpha/)).toBeInTheDocument();

    await user.click(toggle);

    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith('bug_hunter_set_enabled', { enabled: true }),
    );
    await waitFor(() => expect(toggle).toHaveAttribute('aria-checked', 'true'));
    expect(changed).toHaveBeenCalled();
    window.removeEventListener('haru:bots-changed', changed);
  });
});
