import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import { Queue, QueueItem, QueueList, QueueSection } from '../queue';

describe('Queue', () => {
  it('opens the queued section and exposes each follow-up with its action', () => {
    const cancel = vi.fn();
    render(
      <Queue>
        <QueueSection label="queued" count={2} defaultOpen>
          <QueueList>
            <QueueItem
              title="Run the suite"
              actions={<button type="button" onClick={cancel}>Cancel</button>}
            >
              Run the suite
            </QueueItem>
            <QueueItem>Update notes</QueueItem>
          </QueueList>
        </QueueSection>
      </Queue>,
    );
    expect(screen.getByText('2 queued')).toBeInTheDocument();
    expect(screen.getByText('Run the suite')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(cancel).toHaveBeenCalledTimes(1);
  });

  it('stays collapsed by default so it does not compete with the stream', () => {
    render(
      <Queue>
        <QueueSection label="queued" count={1}>
          <QueueList>
            <QueueItem>Hidden until opened</QueueItem>
          </QueueList>
        </QueueSection>
      </Queue>,
    );
    expect(screen.queryByText('Hidden until opened')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /1 queued/ }));
    expect(screen.getByText('Hidden until opened')).toBeInTheDocument();
  });
});
