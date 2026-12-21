import { afterEach, describe, expect, it } from 'vitest';
import { cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { Tooltip, TooltipContent, TooltipProvider, TooltipTrigger } from '../primitives/tooltip';

function Hint() {
  return (
    <TooltipProvider>
      <Tooltip>
        <TooltipTrigger>
          <button type="button">Save</button>
        </TooltipTrigger>
        <TooltipContent>Writes the file</TooltipContent>
      </Tooltip>
    </TooltipProvider>
  );
}

afterEach(() => cleanup());

describe('Tooltip', () => {
  it('opens on hover and describes the trigger', async () => {
    const user = userEvent.setup();
    render(<Hint />);
    const trigger = screen.getByRole('button', { name: 'Save' });
    await user.hover(trigger);
    const tooltip = await screen.findByRole('tooltip');
    expect(tooltip).toHaveTextContent('Writes the file');
    expect(trigger).toHaveAttribute('aria-describedby', tooltip.id);
    await user.unhover(trigger);
    await waitFor(() => expect(screen.queryByRole('tooltip')).toBeNull());
  });

  it('opens on keyboard focus and closes on Escape', async () => {
    const user = userEvent.setup();
    render(<Hint />);
    const trigger = screen.getByRole('button', { name: 'Save' });
    await user.tab();
    expect(trigger).toHaveFocus();
    const tooltip = await screen.findByRole('tooltip');
    expect(trigger).toHaveAttribute('aria-describedby', tooltip.id);
    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByRole('tooltip')).toBeNull());
    expect(trigger).toHaveFocus();
  });

  it('closes on blur', async () => {
    const user = userEvent.setup();
    render(
      <div>
        <Hint />
        <button type="button">Elsewhere</button>
      </div>,
    );
    await user.tab();
    await screen.findByRole('tooltip');
    await user.tab();
    await waitFor(() => expect(screen.queryByRole('tooltip')).toBeNull());
  });
});
