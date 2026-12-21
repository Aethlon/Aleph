// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { globalEventBus } from '../../../lib/agent/stream/event-bus';

const qualityCheck = vi.hoisted(() => vi.fn());
const qualityBaselineUpdate = vi.hoisted(() => vi.fn());

vi.mock('../../../lib/api/quality', async (importOriginal) => {
  const actual = await importOriginal<typeof import('../../../lib/api/quality')>();
  return {
    ...actual,
    qualityCheck,
    qualityBaselineUpdate,
  };
});

import QualityPanel from '../QualityPanel';
import type { QualityFinding, QualityReport } from '../../../lib/api/quality';

function finding(over: Partial<QualityFinding> = {}): QualityFinding {
  return {
    rule: 'cycle:src/a.rs|src/b.rs',
    level: 'strict',
    file: 'src/a.rs',
    line: 3,
    message: 'dependency cycle: src/a.rs -> src/b.rs -> src/a.rs',
    baseline: false,
    ...over,
  };
}

function report(over: Partial<QualityReport> = {}): QualityReport {
  return {
    level: 'strict',
    checks: [
      { name: 'boundaries', status: 'ran', detail: '4 file(s), 2 edge(s)', duration_ms: 3 },
      { name: 'validators', status: 'skipped', detail: 'no validator', duration_ms: 0 },
    ],
    findings: [],
    affected_tests: [],
    duration_ms: 12,
    truncated: false,
    ...over,
  };
}

beforeEach(() => {
  qualityCheck.mockReset();
  qualityBaselineUpdate.mockReset();
  globalEventBus.clear();
});

describe('QualityPanel', () => {
  it('renders a passing report with advisory findings and affected tests', async () => {
    qualityCheck.mockResolvedValue(
      report({
        findings: [finding({ rule: 'file_size', level: 'advisory', message: 'file has 450 lines' })],
        affected_tests: ['src/math.test.ts'],
      }),
    );
    render(<QualityPanel projectDir="C:/proj" />);
    fireEvent.click(screen.getByRole('button', { name: /Run quality gate/i }));

    expect(await screen.findByText('Pass')).toBeTruthy();
    expect(screen.getByText('1 advisory')).toBeTruthy();
    expect(screen.getByText('0 baselined')).toBeTruthy();
    expect(screen.getByText('src/math.test.ts')).toBeTruthy();
    expect(screen.getByText('file has 450 lines')).toBeTruthy();
  });

  it('separates strict blockers from baselined debt', async () => {
    qualityCheck.mockResolvedValue(
      report({
        findings: [
          finding({ message: 'new dependency cycle' }),
          finding({
            rule: 'raw_color',
            message: 'raw colour #ff0000',
            baseline: true,
          }),
        ],
      }),
    );
    render(<QualityPanel projectDir="C:/proj" />);
    fireEvent.click(screen.getByRole('button', { name: /Run quality gate/i }));

    expect(await screen.findByText('1 strict blocker')).toBeTruthy();
    expect(screen.getByText('Strict blockers')).toBeTruthy();
    expect(screen.getByText('Baselined (existing debt)')).toBeTruthy();
    expect(screen.getByText('raw colour #ff0000')).toBeTruthy();
  });

  it('requires explicit confirmation before recording the baseline', async () => {
    qualityCheck.mockResolvedValue(report({ findings: [finding()] }));
    qualityBaselineUpdate.mockResolvedValue(report({ findings: [finding({ baseline: true })] }));
    render(<QualityPanel projectDir="C:/proj" />);
    fireEvent.click(screen.getByRole('button', { name: /Run quality gate/i }));
    await screen.findByText('1 strict blocker');

    fireEvent.click(screen.getByRole('button', { name: 'Record baseline' }));
    expect(qualityBaselineUpdate).not.toHaveBeenCalled();
    const dialog = screen.getByRole('alertdialog');
    expect(within(dialog).getByText(/Record 1 current finding/i)).toBeTruthy();

    fireEvent.click(within(dialog).getByRole('button', { name: 'Record baseline' }));
    await waitFor(() => expect(qualityBaselineUpdate).toHaveBeenCalledTimes(1));
    expect(qualityBaselineUpdate).toHaveBeenCalledWith('C:/proj', {
      type: 'changed_files',
    }, 'C:/proj');
    expect(await screen.findByText(/Baseline recorded/i)).toBeTruthy();
    expect(screen.queryByRole('alertdialog')).toBeNull();
  });

  it('sends the worktree as project and the base project as baseline', async () => {
    qualityCheck.mockResolvedValue(report());
    render(<QualityPanel projectDir="C:/wt" baselineDir="C:/proj" />);
    fireEvent.click(screen.getByRole('button', { name: /Run quality gate/i }));

    await screen.findByText('Pass');
    expect(qualityCheck).toHaveBeenCalledWith('C:/wt', { type: 'changed_files' }, 'C:/proj');
  });

  it('degrades to a notice when the command is unavailable', async () => {
    qualityCheck.mockRejectedValue(new Error('Command quality_check not found'));
    render(<QualityPanel projectDir="C:/proj" />);
    fireEvent.click(screen.getByRole('button', { name: /Run quality gate/i }));

    expect(await screen.findByTestId('quality-unavailable')).toBeTruthy();
    expect(screen.queryByText('Pass')).toBeNull();
  });

  it('keeps a real check failure visible', async () => {
    qualityCheck.mockRejectedValue(new Error('validator exploded'));
    render(<QualityPanel projectDir="C:/proj" />);
    fireEvent.click(screen.getByRole('button', { name: /Run quality gate/i }));

    expect(await screen.findByText('validator exploded')).toBeTruthy();
    expect(screen.queryByTestId('quality-unavailable')).toBeNull();
  });

  it('sends the selected scope and can render a truncated report', async () => {
    qualityCheck.mockResolvedValue(report({ truncated: true }));
    render(<QualityPanel projectDir="C:/proj" />);
    fireEvent.change(screen.getByRole('combobox'), {
      target: { value: 'project' },
    });
    fireEvent.click(screen.getByRole('button', { name: /Run quality gate/i }));

    await screen.findByText('Pass');
    expect(qualityCheck).toHaveBeenCalledWith('C:/proj', { type: 'project' }, 'C:/proj');
    expect(screen.getByText('truncated')).toBeTruthy();
  });

  it('follows live bus events for its project, dedupes them and unsubscribes', async () => {
    const { unmount } = render(<QualityPanel projectDir="C:/proj" />);
    expect(globalEventBus.listenerCount('quality.check.started')).toBe(1);

    act(() => {
      globalEventBus.emit('quality.check.started', {
        type: 'quality_check_started',
        project_dir: 'C:/proj',
        baseline_dir: 'C:/proj',
        scope: { type: 'changed_files' },
        level: 'strict',
        depth: 2,
      });
    });
    expect(await screen.findByText(/Quality gate running/i)).toBeTruthy();

    const violation = {
      type: 'quality_violation',
      project_dir: 'C:/proj',
      rule: 'raw_color',
      level: 'strict',
      file: 'src/a.tsx',
      line: 4,
      message: 'raw colour #fff',
      baseline: false,
    };
    act(() => {
      globalEventBus.emit('quality.violation', violation);
      // The same event twice is one finding.
      globalEventBus.emit('quality.violation', violation);
      // Another project's event is not ours.
      globalEventBus.emit('quality.violation', {
        ...violation,
        project_dir: 'C:/other',
        message: 'other project',
      });
    });
    expect(screen.getAllByText('raw colour #fff').length).toBe(1);
    expect(screen.queryByText('other project')).toBeNull();

    act(() => {
      globalEventBus.emit('quality.check.completed', {
        type: 'quality_check_completed',
        project_dir: 'C:/proj',
        level: 'strict',
        passed: false,
        findings: 1,
        new_findings: 1,
        baselined: 0,
        strict: 1,
        advisory: 0,
        affected_tests: 0,
        duration_ms: 9,
        truncated: false,
      });
    });
    expect(screen.queryByText(/Quality gate running/i)).toBeNull();
    expect(screen.getByText(/Live run has 1 new/i)).toBeTruthy();

    unmount();
    expect(globalEventBus.listenerCount('quality.check.started')).toBe(0);
    expect(globalEventBus.listenerCount('quality.violation')).toBe(0);
    expect(globalEventBus.listenerCount('quality.check.completed')).toBe(0);
  });

  it('reconciles the on-demand report with live findings without duplicates', async () => {
    qualityCheck.mockResolvedValue(report({ findings: [finding({ message: 'shared finding' })] }));
    render(<QualityPanel projectDir="C:/proj" />);

    act(() => {
      globalEventBus.emit('quality.violation', {
        type: 'quality_violation',
        project_dir: 'C:/proj',
        ...finding({ message: 'shared finding' }),
      });
    });
    expect(screen.getAllByText('shared finding').length).toBe(1);

    fireEvent.click(screen.getByRole('button', { name: /Run quality gate/i }));
    await screen.findByText('1 strict blocker');
    await waitFor(() => expect(screen.getAllByText('shared finding').length).toBe(1));
  });
});
