import { afterEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import ErrorMessageCard, { classifyError } from '../ErrorMessageCard';

afterEach(() => cleanup());

const FREE_LIMIT_RAW =
  'Error: HTTP 429: {"error":{"type":"FreeUsageLimitError","message":"free usage limit reached"}}';

describe('ErrorMessageCard', () => {
  it('leads with the Zen free-model explanation and hides the raw body', () => {
    render(<ErrorMessageCard message={FREE_LIMIT_RAW} />);
    const card = screen.getByRole('alert');
    expect(card).toHaveTextContent('Free model unavailable');
    expect(card).toHaveTextContent(/only works in OpenCode/);
    expect(card).toHaveTextContent(/Switch to a Go model or use your own key/);
    // No provider JSON or raw status in the default view.
    expect(screen.queryByText(/FreeUsageLimitError/)).toBeNull();
    expect(screen.queryByText(/HTTP 429/)).toBeNull();
    expect(screen.getByRole('button', { name: /Details/ })).toHaveAttribute(
      'aria-expanded',
      'false',
    );
  });

  it('expands the technical details and copies them', async () => {
    const user = userEvent.setup();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      configurable: true,
      value: { writeText },
    });

    render(<ErrorMessageCard message="HTTP 500: boom" />);
    const toggle = screen.getByRole('button', { name: /Details/ });
    await user.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    expect(await screen.findByText('HTTP 500: boom')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /Copy details/ }));
    expect(writeText).toHaveBeenCalledWith('HTTP 500: boom');
  });

  it('opens provider settings from a configuration failure', async () => {
    const user = userEvent.setup();
    const opened = vi.fn();
    window.addEventListener('haru:open-settings', opened);
    render(<ErrorMessageCard message="HTTP 401: invalid api key" />);
    await user.click(screen.getByRole('button', { name: 'Provider settings' }));
    expect(opened).toHaveBeenCalledTimes(1);
    window.removeEventListener('haru:open-settings', opened);
  });

  it('wires retry and switch-model only when a handler exists', async () => {
    const user = userEvent.setup();
    const onRetry = vi.fn();
    const onSwitchModel = vi.fn();

    const rateLimited = render(
      <ErrorMessageCard message="HTTP 429 rate limit exceeded" onRetry={onRetry} />,
    );
    await user.click(screen.getByRole('button', { name: 'Retry' }));
    expect(onRetry).toHaveBeenCalledTimes(1);
    rateLimited.unmount();

    render(
      <ErrorMessageCard
        message="HTTP 404: the model does not exist"
        onSwitchModel={onSwitchModel}
      />,
    );
    await user.click(screen.getByRole('button', { name: 'Switch model' }));
    expect(onSwitchModel).toHaveBeenCalledTimes(1);
  });

  it('keeps a generic readable card for an empty message', () => {
    render(<ErrorMessageCard message="" />);
    expect(screen.getByRole('alert')).toHaveTextContent('Request failed');
    expect(screen.queryByRole('button', { name: /Details/ })).toBeNull();
  });

  it('exposes the same classification through the legacy adapter', () => {
    const kind = classifyError('HTTP 401: invalid api key');
    expect(kind.title).toBe('Invalid API key');
    expect(kind.hint).toContain('rejected this credential');
  });
});
