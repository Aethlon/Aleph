import { describe, it, expect, beforeEach, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import ImpactTab from '../ImpactTab';
import * as api from '../../lib/api/vantaViewer';

/**
 * The Impact tab is the answer to "if I change this, what else has to change?".
 *
 * Three things have to hold for that answer to be trustworthy, and they are what
 * these tests pin: the change class actually reaches the backend (it is the whole
 * answer, not a detail), direct callers are separated from transitive ones (the
 * reader opens those first), and an edge below the confidence floor is shown as
 * uncertain rather than dropped or presented as fact.
 */

const BLAST: api.BlastView = {
  seeds: [
    {
      id: '1',
      name: 'verify_token',
      qualified_name: 'auth::verify_token',
      kind: 'fn',
      file: 'src/auth.rs',
      start_line: 10,
    },
  ],
  files: [
    {
      path: 'src/handler.rs',
      reach: 'direct',
      hops: 1,
      weight: 0.94,
      symbols: [
        {
          id: '2',
          name: 'login',
          qualified_name: 'handler::login',
          kind: 'fn',
          start_line: 22,
          channel: 'callers',
          confidence: 0.94,
          hops: 1,
        },
      ],
    },
    {
      path: 'src/router.rs',
      reach: 'transitive',
      hops: 2,
      weight: 0.81,
      symbols: [
        {
          id: '3',
          name: 'dispatch',
          qualified_name: 'router::dispatch',
          kind: 'fn',
          start_line: 5,
          channel: 'dependencies',
          confidence: 0.81,
          hops: 2,
        },
      ],
    },
  ],
  caveats: [{ other: 'maybe_related', channel: 'callers', confidence: 0.31 }],
  symbol_total: 2,
  file_total: 2,
  truncated: false,
  depth_reached: 2,
  class: 'interface',
  channels: ['callers', 'importers', 'tests'],
};

const HOTSPOTS: api.HotspotView[] = [
  {
    id: '1',
    label: 'verify_token',
    file: 'src/auth.rs',
    line: 10,
    kind: 'fn',
    in_degree: 12,
    out_degree: 3,
    in_cycle: false,
  },
];

beforeEach(() => {
  vi.restoreAllMocks();
  vi.spyOn(api, 'viewerHotspots').mockResolvedValue(HOTSPOTS);
  vi.spyOn(api, 'viewerBlast').mockResolvedValue(BLAST);
});

describe('impact tab', () => {
  it('asks what would change before answering anything', () => {
    render(<ImpactTab dir="C:/proj" />);
    expect(screen.getByText(/What would you change\?/i)).toBeInTheDocument();
  });

  it('offers the load-bearing symbols as one-click starting points', async () => {
    const user = userEvent.setup();
    render(<ImpactTab dir="C:/proj" />);
    await screen.findByRole('button', { name: 'verify_token' });
    await user.click(screen.getByRole('button', { name: 'verify_token' }));
    await waitFor(() =>
      expect(api.viewerBlast).toHaveBeenCalledWith('C:/proj', 'verify_token', {
        class: 'interface',
        depth: 2,
      }),
    );
  });

  it('sends the change class, because it is the whole answer rather than a detail', async () => {
    const user = userEvent.setup();
    render(<ImpactTab dir="C:/proj" />);
    await user.click(await screen.findByRole('button', { name: 'verify_token' }));

    await user.selectOptions(screen.getByRole('combobox'), 'dependency');
    await waitFor(() =>
      expect(api.viewerBlast).toHaveBeenCalledWith('C:/proj', 'verify_token', {
        class: 'dependency',
        depth: 2,
      }),
    );
  });

  it('separates direct callers from transitively reached files', async () => {
    const user = userEvent.setup();
    render(<ImpactTab dir="C:/proj" />);
    await user.click(await screen.findByRole('button', { name: 'verify_token' }));

    expect(await screen.findByText(/Touch these first/i)).toBeInTheDocument();
    expect(screen.getByText(/Reached transitively/i)).toBeInTheDocument();
    expect(screen.getByText('src/handler.rs')).toBeInTheDocument();
    expect(screen.getByText('src/router.rs')).toBeInTheDocument();
  });

  it('names the channel and the confidence behind every affected symbol', async () => {
    const user = userEvent.setup();
    render(<ImpactTab dir="C:/proj" />);
    await user.click(await screen.findByRole('button', { name: 'verify_token' }));

    expect(await screen.findByText('handler::login')).toBeInTheDocument();
    // Scoped to the reported symbol's own row: the change-class picker names the
    // same channels in its help text, and asserting on the whole document would
    // pass whether or not the row carried one.
    const row = screen.getByText('handler::login').closest('li');
    expect(row).toHaveTextContent('callers');
    expect(row).toHaveTextContent('0.94');
    expect(row).toHaveTextContent(':22');
  });

  it('shows a below-floor edge as uncertain rather than dropping it', async () => {
    const user = userEvent.setup();
    render(<ImpactTab dir="C:/proj" />);
    await user.click(await screen.findByRole('button', { name: 'verify_token' }));

    expect(await screen.findByText(/Below the confidence floor/i)).toBeInTheDocument();
    expect(screen.getByText('maybe_related')).toBeInTheDocument();
  });

  it('says nothing is affected rather than showing an empty list', async () => {
    const user = userEvent.setup();
    vi.mocked(api.viewerBlast).mockResolvedValue({
      ...BLAST,
      files: [],
      file_total: 0,
      symbol_total: 0,
      caveats: [],
    });
    render(<ImpactTab dir="C:/proj" />);
    await user.click(await screen.findByRole('button', { name: 'verify_token' }));
    expect(await screen.findByText(/Nothing else is affected/i)).toBeInTheDocument();
  });

  it('explains that a body change is local rather than leaving that unexplained', async () => {
    const user = userEvent.setup();
    vi.mocked(api.viewerBlast).mockResolvedValue({
      ...BLAST,
      files: [],
      file_total: 0,
      symbol_total: 0,
      caveats: [],
      class: 'body',
      channels: [],
    });
    render(<ImpactTab dir="C:/proj" />);
    await user.click(await screen.findByRole('button', { name: 'verify_token' }));
    await user.selectOptions(screen.getByRole('combobox'), 'body');
    expect(await screen.findByText(/observable only inside the symbol/i)).toBeInTheDocument();
  });

  it('surfaces a failed walk instead of an empty answer', async () => {
    const user = userEvent.setup();
    vi.mocked(api.viewerBlast).mockRejectedValue(new Error('unknown symbol: nope'));
    render(<ImpactTab dir="C:/proj" />);
    await user.click(await screen.findByRole('button', { name: 'verify_token' }));
    expect(await screen.findByText(/unknown symbol: nope/i)).toBeInTheDocument();
  });

  it('reports the depth the walk actually reached, not the one requested', async () => {
    const user = userEvent.setup();
    vi.mocked(api.viewerBlast).mockResolvedValue({ ...BLAST, depth_reached: 1 });
    render(<ImpactTab dir="C:/proj" />);
    await user.click(await screen.findByRole('button', { name: 'verify_token' }));
    // Asking for depth 3 and getting 1 back is the honest answer; rendering "3"
    // would claim a thoroughness the report does not have.
    expect(await screen.findByText(/reached 1 hop\b/)).toBeInTheDocument();
  });
});