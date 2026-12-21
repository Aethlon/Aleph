import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen } from '@testing-library/react';
import RuntimeTimeline, { chatNotices } from '../RuntimeTimeline';
import { parseRuntimeEvent } from '../../events/parse';
import { useRuntimeEventStore } from '../../../../store/runtimeEventStore';
import { SurfaceSwitchProvider } from '../../../../lib/surfaceContext';
import { resetCountdownTickerForTests } from '../useCountdown';

let seq = 0;

function reset() {
  seq = 0;
  resetCountdownTickerForTests();
  act(() => useRuntimeEventStore.getState().clearAll());
  act(() => useRuntimeEventStore.getState().registerScope('C:/p', 't1', ['s1']));
}

function seed(kind: string, payload: Record<string, unknown> = {}) {
  seq += 1;
  act(() => {
    useRuntimeEventStore.getState().ingest({
      kind,
      payload: { __haru_seq: seq, __haru_ts: 1_000 + seq, ...payload },
    });
  });
}

function seedError(reason = 'boom') {
  seed('ark.run.failed', { status: 'failed', reason });
}

function detailsToggle(container: HTMLElement): HTMLElement {
  const toggle = container.querySelector('.haru-runtime-internal-toggle');
  if (!toggle) throw new Error('no internal details toggle');
  return toggle as HTMLElement;
}

beforeEach(reset);

describe('RuntimeTimeline', () => {
  it('places repeated failures before the next turn and keeps later outcomes separate', () => {
    const events = ['script.js', 'styles.css', 'index.html'].map((file, i) =>
      parseRuntimeEvent({ kind: 'agent.retired', tsMs: 1700000001000 + i * 1000,
        payload: { status: 'failed', goal: `Edit ONLY ${file} (C:\\private\\${file})`, reason: 'Output limit' } })!);
    const slot = chatNotices(events, [1700000000, 1700000002500]);
    render(<>{slot(0)}<span>Start</span>{slot(1)}<span>Follow-up</span>{slot(2)}</>);
    expect(document.body.textContent).toContain('StartAgent failed ×2script.js, styles.css · Output limitFollow-upAgent failedindex.html');
    expect(document.body.textContent).not.toContain('private');
  });
  it('shows worker outcomes as chat notices without a diagnostic disclosure', () => {
    seed('gateway.request.started', { attempt: 1 });
    seed('agent.retired', { status: 'failed', goal: 'Edit script', reason: 'Output limit reached' });
    seed('agent.retired', { status: 'completed', goal: 'Check styles' });
    const { container } = render(<RuntimeTimeline project="C:/p" threadId="t1" surface="agent" />);
    expect(screen.getByText('Agent failed')).toBeInTheDocument();
    expect(screen.getByText(/Output limit reached/)).toBeInTheDocument();
    expect(screen.getByText('Agent retired')).toBeInTheDocument();
    expect(container.querySelector('details, .haru-runtime-internal-toggle, .haru-runtime-error-detail')).toBeNull();
    expect(screen.queryByText(/Details|gateway.request|agent\.retired/)).toBeNull();
  });
  it('renders nothing without runtime events', () => {
    const { container } = render(<RuntimeTimeline project="C:/p" threadId="t1" />);
    expect(container.querySelector('.haru-runtime')).toBeNull();
  });

  it('stays hidden when the thread is idle and there is no error', () => {
    seed('ark.run.started', { status: 'running' });
    seed('memory.stored', { scope: 'project', kind: 'episodic' });
    seed('session.context.snapshot', { session_id: 's1' });
    seed('gateway.request.started', { attempt: 1, max_attempts: 3 });
    const { container } = render(<RuntimeTimeline project="C:/p" threadId="t1" />);
    expect(container.querySelector('.haru-runtime')).toBeNull();
    expect(container.querySelector('.haru-runtime-internal-toggle')).toBeNull();
  });

  it('renders an error as the only visible line, without filter chips', () => {
    seedError('the provider rejected the request');
    seed('memory.stored', { scope: 'project' });
    seed('ark.run.started', { status: 'running' });

    const { container } = render(<RuntimeTimeline project="C:/p" threadId="t1" />);
    expect(screen.getByRole('region', { name: 'Runtime events' })).toBeInTheDocument();
    expect(screen.queryByRole('group', { name: 'Runtime event filters' })).toBeNull();
    expect(container.querySelectorAll('.haru-runtime-primary')).toHaveLength(1);
    expect(screen.getByText('Run failed', { selector: '.haru-runtime-primary-label' })).toBeInTheDocument();
    expect(screen.getByText('the provider rejected the request')).toBeInTheDocument();
    expect(screen.queryByText('Memory updated')).toBeNull();
    expect(screen.queryByText('Run started')).toBeNull();
    expect(detailsToggle(container)).toHaveTextContent('Details · 2');
  });

  it('keeps the error line ultra-light: no chevron, icon, timestamp or status chip', () => {
    seedError();
    const { container } = render(<RuntimeTimeline project="C:/p" threadId="t1" />);
    const line = container.querySelector('.haru-runtime-primary-line') as HTMLElement;
    expect(line.querySelector('.haru-runtime-primary-label')?.textContent).toBe('Run failed');
    expect(line.querySelector('time')).toBeNull();
    expect(line.querySelector('.haru-runtime-chevron')).toBeNull();
    expect(line.querySelector('.haru-runtime-status')).toBeNull();
  });

  it('keeps memory writes behind details', () => {
    seedError();
    seed('memory.stored', { scope: 'project', kind: 'episodic' });
    seed('agent-stream:memory_updated', { scope: 'project', kind: 'reflection' });
    const { container } = render(<RuntimeTimeline project="C:/p" threadId="t1" />);

    expect(screen.queryByText('Memory updated', { selector: '.haru-runtime-primary-label' })).toBeNull();
    const toggle = detailsToggle(container);
    expect(toggle).toHaveTextContent('Details · 2');
    fireEvent.click(toggle);
    const panel = document.getElementById(toggle.getAttribute('aria-controls') as string) as HTMLElement;
    const group = panel.querySelector('.haru-runtime-group') as HTMLElement;
    expect(group.querySelector('.haru-runtime-label')?.textContent).toBe('Memory');
    expect(group.querySelector('.haru-runtime-count')?.textContent).toBe('2');
  });

  it('collapses internal events behind one details toggle, collapsed by default', () => {
    seedError();
    seed('context.snapshot', { session_id: 's1' });
    seed('gateway.request.started', { attempt: 1, max_attempts: 4 });
    const { container } = render(<RuntimeTimeline project="C:/p" threadId="t1" />);

    const toggle = detailsToggle(container);
    expect(toggle).toHaveTextContent('Details · 2');
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    const panelId = toggle.getAttribute('aria-controls') as string;
    expect(panelId).toBeTruthy();
    expect(document.getElementById(panelId)).toBeNull();
    // No event rows, chevrons or status chips of the internal events leak out.
    expect(container.querySelectorAll('.haru-runtime-group')).toHaveLength(0);
    expect(container.querySelector('.haru-runtime-status')).toBeNull();

    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
    const panel = document.getElementById(panelId) as HTMLElement;
    expect(panel).not.toBeNull();
    expect(panel).toHaveAttribute('role', 'group');
    expect(panel.querySelectorAll('details.haru-runtime-group')).toHaveLength(2);
    expect(panel.querySelectorAll('.haru-runtime-status').length).toBeGreaterThan(0);

    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(document.getElementById(panelId)).toBeNull();
  });

  it('is keyboard operable through the native button', () => {
    seedError();
    seed('context.snapshot', { session_id: 's1' });
    const { container } = render(<RuntimeTimeline project="C:/p" threadId="t1" />);
    const toggle = detailsToggle(container);
    expect(toggle.tagName).toBe('BUTTON');
    expect(toggle).toHaveAttribute('type', 'button');
    toggle.focus();
    expect(toggle).toHaveFocus();
    // A native button activates on Enter/Space; the click is that activation.
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute('aria-expanded', 'true');
  });

  it('never hides errors: the reason and detail stay visible and expanded', () => {
    seedError('the provider rejected the request');
    seed('context.snapshot', { session_id: 's1' });
    const { container } = render(<RuntimeTimeline project="C:/p" threadId="t1" />);

    expect(screen.getByText('Run failed', { selector: '.haru-runtime-primary-label' })).toBeInTheDocument();
    expect(screen.getByText('the provider rejected the request')).toBeInTheDocument();
    // The error's own event detail is auto-expanded, not behind a toggle.
    const errorRow = container.querySelector('.haru-runtime-primary[data-error]') as HTMLElement;
    expect(errorRow.querySelectorAll('.haru-runtime-event').length).toBeGreaterThan(0);
    // Only the unrelated snapshot is internal.
    expect(detailsToggle(container)).toHaveTextContent('Details · 1');
  });

  it('defaults an unknown kind to the internal details', () => {
    seedError();
    seed('ark.future.thing', { anything: true });
    const { container } = render(<RuntimeTimeline project="C:/p" threadId="t1" />);
    expect(screen.queryByText('Runtime event')).toBeNull();
    const toggle = detailsToggle(container);
    expect(toggle).toHaveTextContent('Details · 1');
    fireEvent.click(toggle);
    expect(screen.getByText('Runtime event')).toBeInTheDocument();
  });

  it('renders the Quality Gate card with verdict, counts, duration and a review link', () => {
    seed('quality.check.started', { project_dir: 'C:/p', scope: { type: 'changed_files' }, level: 'strict' });
    seed('quality.check.completed', {
      project_dir: 'C:/p',
      passed: false,
      findings: 5,
      new_findings: 3,
      baselined: 2,
      strict: 2,
      advisory: 3,
      affected_tests: 4,
      duration_ms: 321,
      truncated: true,
    });
    const onOpenQuality = vi.fn();
    render(<RuntimeTimeline project="C:/p" threadId="t1" onOpenQuality={onOpenQuality} />);

    expect(screen.getByText('Quality gate failed')).toBeInTheDocument();
    expect(screen.getByText('5 findings')).toBeInTheDocument();
    expect(screen.getByText('3 new')).toBeInTheDocument();
    expect(screen.getByText('2 baselined')).toBeInTheDocument();
    expect(screen.getByText('321 ms')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /Open Quality in Review/ }));
    expect(onOpenQuality).toHaveBeenCalledTimes(1);
  });

  it('hides the review link when the host cannot navigate', () => {
    seed('quality.check.completed', { project_dir: 'C:/p', passed: false, findings: 1 });
    render(<RuntimeTimeline project="C:/p" threadId="t1" />);
    expect(screen.getByText('Quality gate failed')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Open Quality/ })).toBeNull();
  });

  it('keeps an instructions update internal, with its sources behind the expansion', () => {
    seedError();
    seed('session.instructions.updated', {
      thread_id: 't1',
      delta: {
        'core/codemode': 'h1',
        'AGENTS.md': 'h2',
        'L7.task': 'h3',
        'old-rule.md': 'removed',
        'other.md': 'h5',
      },
    });
    const { container } = render(<RuntimeTimeline project="C:/p" threadId="t1" />);
    expect(screen.queryByText('Instructions updated')).toBeNull();
    fireEvent.click(detailsToggle(container));
    const summary = container.querySelector('.haru-runtime-group .haru-runtime-row') as HTMLElement;
    expect(summary.querySelector('.haru-runtime-label')?.textContent).toBe('Instructions updated');
    const sources = summary.querySelector('.haru-runtime-summary')?.textContent ?? '';
    expect(sources).toBe('core/codemode, AGENTS.md, L7.task +2 more');
    expect(summary.textContent).not.toContain('{');
    fireEvent.click(summary);
    expect(screen.getByText('revision')).toBeInTheDocument();
  });

  it('keeps revision and hash behind the expansion of a context snapshot', () => {
    seedError();
    seed('session.context.snapshot', {
      session_id: 's1',
      instructions: { revision: 12, total_hash: 'deadbeefcafebabe', layers: { 'L1.base': 'h1' } },
    });
    const { container } = render(<RuntimeTimeline project="C:/p" threadId="t1" />);
    fireEvent.click(detailsToggle(container));
    const summary = container.querySelector('.haru-runtime-group .haru-runtime-row') as HTMLElement;
    // Revision and hash metadata are not on the collapsed group line.
    expect(summary.querySelector('.haru-runtime-meta')).toBeNull();
    expect(summary.querySelector('time')).toBeNull();
    fireEvent.click(summary);
    expect(
      screen.getByText('Context snapshot · rev 12 · deadbeefca', { selector: '.haru-runtime-event-summary' }),
    ).toBeInTheDocument();
    expect(screen.getByText('revision')).toBeInTheDocument();
    expect(screen.getByText('12')).toBeInTheDocument();
    expect(screen.getByText('deadbeefca')).toBeInTheDocument();
  });

  it('keeps recoveries behind details instead of above the answer', () => {
    seedError();
    seed('session.run.recovery', { session_id: 's1', kind: 'provider', attempt: 2, max_attempts: 5 });
    seed('recovery.resumed', { run: 'r1' });
    const { container } = render(<RuntimeTimeline project="C:/p" threadId="t1" />);
    expect(screen.queryByText('Recovered', { selector: '.haru-runtime-primary-label' })).toBeNull();
    fireEvent.click(detailsToggle(container));
    expect(
      screen.getByText('retrying model request · attempt 2/5', { selector: '.haru-runtime-summary' }),
    ).toBeInTheDocument();
  });

  it('counts down the next model attempt inside the expanded details', () => {
    vi.useFakeTimers();
    try {
      seedError();
      seed('session.run.recovery', {
        session_id: 's1',
        kind: 'provider',
        attempt: 1,
        max_attempts: 3,
        wait_seconds: 4,
        timestamp: Date.now(),
      });
      const { container } = render(<RuntimeTimeline project="C:/p" threadId="t1" />);
      fireEvent.click(detailsToggle(container));
      const row = () => container.querySelector('.haru-runtime-group .haru-runtime-row') as HTMLElement;
      const live = () =>
        container.querySelector('.haru-runtime-wait + .haru-sr-only')?.textContent;
      expect(row().querySelector('.haru-runtime-wait')?.textContent).toBe('· next in 4s');
      expect(live()).toBe('');
      act(() => vi.advanceTimersByTime(1_000));
      expect(row().querySelector('.haru-runtime-wait')?.textContent).toBe('· next in 3s');
      // Ticks are visual only; the live region stays quiet.
      expect(live()).toBe('');
      act(() => vi.advanceTimersByTime(3_000));
      expect(row().querySelector('.haru-runtime-wait')?.textContent).toBe('· retrying now');
      expect(live()).toBe('Retrying now');
    } finally {
      vi.useRealTimers();
      resetCountdownTickerForTests();
    }
  });

  it('shows no countdown when the event carried no wait', () => {
    seedError();
    seed('session.run.recovery', { session_id: 's1', kind: 'provider', attempt: 1, max_attempts: 3 });
    const { container } = render(<RuntimeTimeline project="C:/p" threadId="t1" />);
    fireEvent.click(detailsToggle(container));
    expect(container.querySelector('.haru-runtime-wait')).toBeNull();
  });

  it('bounds the expanded details with 1,000 ingested events', () => {
    act(() => {
      for (let index = 0; index < 1_000; index += 1) {
        seq += 1;
        useRuntimeEventStore.getState().ingest({
          kind: index % 2 === 0 ? 'context.snapshot' : 'gateway.request.started',
          payload: { __haru_seq: seq, __haru_ts: 1_000 + seq },
        });
      }
    });
    // The error is the newest event so the bounded ring cannot evict it.
    seedError();
    const { container } = render(<RuntimeTimeline project="C:/p" threadId="t1" />);
    fireEvent.click(detailsToggle(container));
    expect(container.querySelectorAll('.haru-runtime-group').length).toBeLessThanOrEqual(120);
    expect(screen.getByRole('note')).toHaveTextContent(/earlier events hidden/);
  });

  it('renders through the expansion of a group and its JSON detail', () => {
    seedError();
    seed('mailbox.enqueued', { mailbox: 'm1', depth: 2 });
    const { container } = render(<RuntimeTimeline project="C:/p" threadId="t1" />);
    fireEvent.click(detailsToggle(container));
    const row = container.querySelector('details.haru-runtime-group') as HTMLDetailsElement;
    fireEvent.click(row.querySelector('summary') as HTMLElement);
    expect(row.open).toBe(true);
    expect(screen.getByText('mailbox.enqueued')).toBeInTheDocument();
    expect(row.querySelector('.haru-runtime-json > summary')?.textContent).toBe('Details');
    expect(screen.getByText(/"depth": 2/)).toBeInTheDocument();
  });

  it('does not render events while its surface is hidden', () => {
    seedError();
    const agentSurface = { surface: 'agent' as const, switchTo: async () => true };
    const ideSurface = { surface: 'ide' as const, switchTo: async () => true };
    const { container, rerender } = render(
      <SurfaceSwitchProvider value={agentSurface}>
        <RuntimeTimeline project="C:/p" threadId="t1" surface="ide" />
      </SurfaceSwitchProvider>,
    );
    expect(container.querySelector('.haru-runtime')).toBeNull();

    rerender(
      <SurfaceSwitchProvider value={ideSurface}>
        <RuntimeTimeline project="C:/p" threadId="t1" surface="ide" />
      </SurfaceSwitchProvider>,
    );
    expect(container.querySelector('.haru-runtime')).not.toBeNull();
  });
});
