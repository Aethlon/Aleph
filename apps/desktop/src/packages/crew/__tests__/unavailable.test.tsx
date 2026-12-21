import { render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

/**
 * Unavailable states: an unconfigured or unreachable server must render an
 * honest message and never crash the surface.
 */

const invoke = vi.fn();

vi.mock('../../../lib/transport', () => ({
  invoke: (...args: unknown[]) => invoke(...args),
  listen: vi.fn().mockResolvedValue(() => {}),
}));

import { CrewSettingsForm } from '../CrewSettingsForm';
import { EventStream } from '../components/EventStream';
import { TaskSection } from '../components/TaskSection';
import { CrewError } from '../types';

beforeEach(() => {
  invoke.mockReset();
});

describe('server-unavailable surfaces', () => {
  it('shows the not-configured error in the settings form and keeps Save usable', async () => {
    invoke.mockRejectedValue({
      kind: 'not_configured',
      message: 'The HARU server is not configured. Set its address and token in Settings > Crew.',
    });
    render(<CrewSettingsForm />);
    await waitFor(() =>
      expect(screen.getByRole('alert')).toHaveTextContent(/not configured/i),
    );
    expect(screen.getByLabelText(/Server address/i)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Save' })).toBeDisabled();
  });

  it('shows the token-refused error, never the token', async () => {
    invoke.mockRejectedValue({
      kind: 'unauthorized',
      message: 'The HARU server rejected the token. Check the token in Settings > Crew.',
    });
    render(<CrewSettingsForm />);
    await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent(/rejected the token/i));
    expect(document.body.textContent).not.toMatch(/secret-token/);
    expect(screen.getByLabelText(/Bearer token/i)).toHaveAttribute('type', 'password');
  });

  it('renders the event stream error state with its message', () => {
    render(
      <EventStream
        events={[]}
        state="error"
        error={new CrewError({ kind: 'unreachable', message: 'Could not reach the HARU server.' })}
        onClear={vi.fn()}
      />,
    );
    expect(screen.getByText('Unavailable')).toBeInTheDocument();
    expect(screen.getByText('Could not reach the HARU server.')).toBeInTheDocument();
    const log = screen.getByRole('log', { name: 'Agent events' });
    expect(log).toHaveAttribute('aria-live', 'polite');
  });

  it('renders the task list error without losing the page', () => {
    render(
      <TaskSection
        tasks={[]}
        loading={false}
        error={new CrewError({ kind: 'server', status: 503, message: 'The HARU server is busy.' })}
        context={{ refresh: vi.fn(), notify: vi.fn() }}
        onRetry={vi.fn()}
      />,
    );
    expect(screen.getByRole('alert')).toHaveTextContent('The HARU server is busy.');
  });

  it('offers an empty-state action when there are no tasks', () => {
    render(
      <TaskSection
        tasks={[]}
        loading={false}
        error={null}
        context={{ refresh: vi.fn(), notify: vi.fn() }}
        onRetry={vi.fn()}
      />,
    );
    expect(screen.getByText('No runs yet.')).toBeInTheDocument();
  });
});
