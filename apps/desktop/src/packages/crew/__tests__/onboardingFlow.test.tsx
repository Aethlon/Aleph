import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { CrewOnboarding } from '../components/Onboarding';
import { CREW_ONBOARDING_STORAGE_KEY } from '../onboarding';

/**
 * The three-step first run: welcome -> connect -> first bot, skippable and
 * remembered. The connect step is the real settings form; the bot step is the
 * real config form, with creation injected so the test never reaches Tauri.
 */

beforeEach(() => {
  localStorage.removeItem(CREW_ONBOARDING_STORAGE_KEY);
});

describe('Crew onboarding', () => {
  it('walks the three steps and creates the first bot', async () => {
    const onCreateBot = vi.fn(async (_values: Record<string, string>) => undefined);
    const onFinish = vi.fn();
    render(<CrewOnboarding onCreateBot={onCreateBot} onFinish={onFinish} />);
    const user = userEvent.setup();

    const first = screen.getByRole('heading', { name: 'Meet your crew' });
    await waitFor(() => expect(document.activeElement).toBe(first));

    await user.click(screen.getByRole('button', { name: /Continue/ }));
    expect(screen.getByRole('heading', { name: 'Connect your Aleph server' })).toBeInTheDocument();
    expect(screen.getByLabelText(/Server address/i)).toBeInTheDocument();
    expect(screen.getByLabelText(/Bearer token/i)).toHaveAttribute('type', 'password');

    await user.click(screen.getByRole('button', { name: /Continue/ }));
    expect(screen.getByRole('heading', { name: 'Create your first bot' })).toBeInTheDocument();

    await user.type(screen.getByLabelText(/Name/), 'Inbox triage');
    await user.click(screen.getByRole('button', { name: 'Create bot' }));

    await waitFor(() => expect(onCreateBot).toHaveBeenCalledTimes(1));
    expect(onCreateBot.mock.calls[0][0]).toMatchObject({ name: 'Inbox triage' });
    await waitFor(() => expect(onFinish).toHaveBeenCalledWith('completed'));
    expect(JSON.parse(localStorage.getItem(CREW_ONBOARDING_STORAGE_KEY) ?? '{}').outcome).toBe('completed');
  });

  it('is skippable and remembers the skip', async () => {
    const onFinish = vi.fn();
    render(<CrewOnboarding onCreateBot={vi.fn(async () => undefined)} onFinish={onFinish} />);
    const user = userEvent.setup();

    await user.click(screen.getByRole('button', { name: 'Skip for now' }));

    expect(onFinish).toHaveBeenCalledWith('skipped');
    expect(JSON.parse(localStorage.getItem(CREW_ONBOARDING_STORAGE_KEY) ?? '{}').outcome).toBe('skipped');
  });

  it('exposes the step position to assistive tech', async () => {
    render(<CrewOnboarding onCreateBot={vi.fn(async () => undefined)} onFinish={vi.fn()} />);
    const user = userEvent.setup();
    const steps = screen.getByRole('list', { name: 'Onboarding steps' });
    expect(steps.querySelectorAll('li')).toHaveLength(3);
    expect(steps.querySelector('[aria-current="step"]')).toHaveTextContent('Step 1 of 3');
    await user.click(screen.getByRole('button', { name: /Continue/ }));
    expect(steps.querySelector('[aria-current="step"]')).toHaveTextContent('Step 2 of 3');
  });

  it('keeps the form open with an error when creation fails', async () => {
    const onCreateBot = vi.fn(async () => {
      throw { kind: 'server', message: 'The HARU server is busy.' };
    });
    const onFinish = vi.fn();
    render(<CrewOnboarding onCreateBot={onCreateBot} onFinish={onFinish} />);
    const user = userEvent.setup();

    await user.click(screen.getByRole('button', { name: /Continue/ }));
    await user.click(screen.getByRole('button', { name: /Continue/ }));
    await user.type(screen.getByLabelText(/Name/), 'Busy bot');
    await user.click(screen.getByRole('button', { name: 'Create bot' }));

    await waitFor(() => expect(screen.getByRole('alert')).toHaveTextContent('The HARU server is busy.'));
    expect(onFinish).not.toHaveBeenCalled();
  });
});
