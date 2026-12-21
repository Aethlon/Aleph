import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/react';
import RunFeedback from '../RunFeedback';
import { sendRunFeedback } from '../../../lib/api/telemetry';

vi.mock('../../../lib/api/telemetry', () => ({
  sendRunFeedback: vi.fn().mockResolvedValue(undefined),
}));

const mockedSend = vi.mocked(sendRunFeedback);

describe('RunFeedback', () => {
  beforeEach(() => {
    localStorage.clear();
    mockedSend.mockClear();
  });

  afterEach(() => {
    localStorage.clear();
  });

  it('asks once and records yes', () => {
    render(<RunFeedback storageKey="feedback:yes" threadId="t1" project="C:/work" />);
    expect(screen.getByText('Did Aleph get the work done?')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Yes' }));

    expect(mockedSend).toHaveBeenCalledWith('yes', {
      project: 'C:/work',
      threadId: 't1',
      sessionId: undefined,
    });
    expect(screen.queryByText('Did Aleph get the work done?')).not.toBeInTheDocument();
    expect(localStorage.getItem('feedback:yes')).toBe('yes');
  });

  it('records no and passes the session id', () => {
    render(
      <RunFeedback storageKey="feedback:no" threadId="t2" sessionId="s9" project="C:/work" />,
    );
    fireEvent.click(screen.getByRole('button', { name: 'No' }));
    expect(mockedSend).toHaveBeenCalledWith('no', {
      project: 'C:/work',
      threadId: 't2',
      sessionId: 's9',
    });
    expect(localStorage.getItem('feedback:no')).toBe('no');
  });

  it('stays hidden when this turn was already answered', () => {
    localStorage.setItem('feedback:done', 'yes');
    render(<RunFeedback storageKey="feedback:done" threadId="t3" />);
    expect(screen.queryByText('Did Aleph get the work done?')).not.toBeInTheDocument();
  });
});
