/**
 * Blast-radius panel - error states.
 *
 * The dangerous failure for this surface is a *wrong* one: an error rendered as
 * "nothing uses this symbol". The backend errors for an unknown name
 * (impact_analyzer.rs:236) rather than returning an empty result, so the panel
 * has to keep that distinction visible - and a backend outage must never be
 * mistaken for a clean graph.
 */
import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

const h = vi.hoisted(() => ({ getImpactAnalysis: vi.fn(), getDependencyMap: vi.fn() }));

vi.mock('../../../lib/api/impact', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../../lib/api/impact')>()),
  getImpactAnalysis: h.getImpactAnalysis,
  getDependencyMap: h.getDependencyMap,
}));

import ImpactPanel from '../ImpactPanel';
import type { ImpactResult } from '../../../lib/api/impact';

const DIR = 'C:/proj';

function result(over: Partial<ImpactResult> = {}): ImpactResult {
  return {
    direct_deps: [{ name: 'formatMoney', file_path: 'src/util/money.ts', kind: 'function', line: 12 }],
    dependents: [
      { name: 'renderInvoice', file_path: 'src/ui/invoice.ts', kind: 'function', line: 42 },
      { name: 'printInvoice', file_path: 'src/ui/print.ts', kind: 'function', line: 8 },
    ],
    transitive_impact: [
      { path: 'src/api/invoices.ts', affected_symbols: ['fetchInvoices'], depth: 2 },
      { path: 'src/reports/daily.ts', affected_symbols: ['dailyReport'], depth: 3 },
    ],
    risk_score: 3.4,
    in_cycle: false,
    cycle_members: [],
    ...over,
  };
}

beforeEach(() => {
  h.getImpactAnalysis.mockReset().mockResolvedValue(result());
  h.getDependencyMap.mockReset().mockResolvedValue('');
});

describe('ImpactPanel - happy path', () => {
  it('renders the depth-ordered tree, the risk band, and the raw score', async () => {
    render(<ImpactPanel dir={DIR} symbol="computeTotal" filePath="src/billing/total.ts" />);
    expect(await screen.findByText('Direct dependents · 2')).toBeInTheDocument();
    expect(screen.getByText('One hop out · 1')).toBeInTheDocument();
    expect(screen.getByText('Two hops out · 1')).toBeInTheDocument();
    expect(screen.getByText('Moderate risk')).toBeInTheDocument();
    expect(screen.getByText('3.4')).toBeInTheDocument();
    expect(screen.getByText(/2 symbols reference this directly, reaching 4 files up to 3 hops out/)).toBeInTheDocument();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('passes the file through so the backend cannot resolve the wrong one', async () => {
    render(<ImpactPanel dir={DIR} symbol="computeTotal" filePath="src/billing/total.ts" />);
    await waitFor(() => {
      expect(h.getImpactAnalysis).toHaveBeenCalledWith(DIR, 'computeTotal', 'src/billing/total.ts');
    });
    expect(screen.getByText(/resolved in src\/billing\/total\.ts/)).toBeInTheDocument();
  });

  it('says "nothing in the index" for a symbol with no dependents', async () => {
    h.getImpactAnalysis.mockResolvedValue(
      result({ dependents: [], transitive_impact: [], direct_deps: [], risk_score: 0 }),
    );
    render(<ImpactPanel dir={DIR} symbol="orphan" />);
    expect(await screen.findByText('Nothing in the index references this symbol.')).toBeInTheDocument();
    expect(screen.getByText(/Dynamic dispatch, reflection, and cross-repo calls/)).toBeInTheDocument();
  });

  it('surfaces the cycle members and escalates the band', async () => {
    h.getImpactAnalysis.mockResolvedValue(
      result({ in_cycle: true, cycle_members: ['ping', 'pong'], risk_score: 0.5 }),
    );
    render(<ImpactPanel dir={DIR} symbol="ping" />);
    expect(await screen.findByText('In a dependency cycle')).toBeInTheDocument();
    // Once as the queried symbol, once as a chip in the cycle membership list.
    expect(screen.getAllByText('ping').length).toBeGreaterThanOrEqual(1);
    expect(screen.getByText('High risk')).toBeInTheDocument();
  });

  it('jumps to a dependent when the host supplies a file opener', async () => {
    const onOpenFile = vi.fn();
    render(<ImpactPanel dir={DIR} symbol="computeTotal" onOpenFile={onOpenFile} />);
    const row = await screen.findByTitle('src/ui/invoice.ts');
    await userEvent.click(row);
    expect(onOpenFile).toHaveBeenCalledWith('src/ui/invoice.ts');
  });

  it('prompts for a symbol when it is mounted with no target', () => {
    render(<ImpactPanel dir={DIR} autoRun={false} />);
    expect(screen.getByText('Name a symbol to see everything that has to be rechecked when it changes.')).toBeInTheDocument();
    expect(h.getImpactAnalysis).not.toHaveBeenCalled();
  });

  it('runs whatever the user types', async () => {
    const user = userEvent.setup();
    render(<ImpactPanel dir={DIR} autoRun={false} />);
    await user.type(screen.getByLabelText('Symbol to analyse'), 'loadConfig');
    await user.click(screen.getByTitle('Analyse this symbol'));
    await waitFor(() => {
      expect(h.getImpactAnalysis).toHaveBeenCalledWith(DIR, 'loadConfig', null);
    });
  });
});

describe('ImpactPanel - every command failure renders a real error state', () => {
  it('distinguishes "not indexed" from "safe to change"', async () => {
    h.getImpactAnalysis.mockRejectedValue(new Error("Symbol 'computeTotal' not found in 'src/billing/total.ts'"));
    render(<ImpactPanel dir={DIR} symbol="computeTotal" filePath="src/billing/total.ts" />);
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent(/The indexer has never seen this symbol/);
    expect(alert).toHaveTextContent(/not a name nothing uses/);
    // The raw backend text stays visible for diagnosis.
    expect(alert).toHaveTextContent("Symbol 'computeTotal' not found");
    // Crucially, no blast-radius summary is drawn over the top of it.
    expect(screen.queryByText(/reference this/)).not.toBeInTheDocument();
  });

  it('renders a backend failure as an error, with the detail and a retry', async () => {
    const user = userEvent.setup();
    h.getImpactAnalysis.mockRejectedValue(new Error('get_impact_analysis join failed: db is locked'));
    render(<ImpactPanel dir={DIR} symbol="computeTotal" />);
    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('Impact analysis failed.');
    expect(alert).toHaveTextContent('get_impact_analysis join failed: db is locked');
    await user.click(screen.getByTitle('Try again'));
    await waitFor(() => {
      expect(h.getImpactAnalysis.mock.calls.length).toBeGreaterThan(1);
    });
  });

  it('clears a previous failure when a later run succeeds', async () => {
    const user = userEvent.setup();
    h.getImpactAnalysis.mockRejectedValueOnce(new Error('Symbol nope not found'));
    render(<ImpactPanel dir={DIR} symbol="nope" />);
    expect(await screen.findByRole('alert')).toBeInTheDocument();
    h.getImpactAnalysis.mockResolvedValue(result());
    await user.click(screen.getByTitle('Run the analysis again'));
    await waitFor(() => {
      expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    });
    expect(screen.getByText('Direct dependents · 2')).toBeInTheDocument();
  });

  it('does not run at all without a directory', async () => {
    render(<ImpactPanel dir="" symbol="computeTotal" />);
    expect(h.getImpactAnalysis).not.toHaveBeenCalled();
  });
});
