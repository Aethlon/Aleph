import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import KnowledgeTab from '../KnowledgeTab';
import type {
  VantaMemory,
  VantaMemoryCount,
  VantaNote,
  VantaNoteSyncReport,
} from '../../lib/api/vantaKnowledge';

const { recallMock, treeMock, listMock, syncMock } = vi.hoisted(() => ({
  recallMock: vi.fn(),
  treeMock: vi.fn(),
  listMock: vi.fn(),
  syncMock: vi.fn(),
}));

vi.mock('../../lib/api/vantaKnowledge', () => ({
  vantaMemoryRecall: (...args: unknown[]) => recallMock(...args),
  vantaMemoryTree: (...args: unknown[]) => treeMock(...args),
  vantaNotesList: (...args: unknown[]) => listMock(...args),
  vantaNotesSync: (...args: unknown[]) => syncMock(...args),
}));

const memory: VantaMemory = {
  id: 'm1',
  kind: 'decision',
  scope: 'repo',
  scope_id: '/repo',
  text: 'The callback stays local.',
  source: 'agent',
  source_ref: null,
  confidence: 0.9,
  status: 'active',
  created_ms: 1,
  updated_ms: 1,
  as_of_revision: 4,
  half_life_days: 30,
  corroboration: 1,
  links: [{ target_kind: 'file', target_id: 'src/auth.rs', relation: 'about' }],
  stale_reason: null,
  rank: 0.7,
};

const note: VantaNote = {
  id: 7,
  kind: 'note',
  file: 'src/auth.rs',
  symbol: null,
  revision: 4,
  evidence: 'read src/auth.rs',
  author: 'agent',
  confidence: 0.8,
  body: 'PKCE is required.',
  content_hash: 'abc',
  file_hash: 'def',
  status: 'active',
  path: '/repo/.vanta/notes/0007-note.md',
  updated_ms: 1,
  stale: false,
  stale_reason: null,
};

const counts: VantaMemoryCount[] = [{ kind: 'decision', scope: 'repo', count: 1 }];

function catalog(notes: VantaNote[] = [note]) {
  recallMock.mockResolvedValue([memory]);
  treeMock.mockResolvedValue(counts);
  listMock.mockResolvedValue(notes);
}

describe('KnowledgeTab', () => {
  beforeEach(() => {
    recallMock.mockReset();
    treeMock.mockReset();
    listMock.mockReset();
    syncMock.mockReset();
  });

  it('shows memories with scope, confidence and links', async () => {
    catalog();
    render(<KnowledgeTab dir="/repo" />);
    expect(await screen.findByText('The callback stays local.')).toBeInTheDocument();
    expect(screen.getByText('decision')).toBeInTheDocument();
    expect(screen.getByText('src/auth.rs')).toBeInTheDocument();
    expect(screen.getByText('90%')).toBeInTheDocument();
  });

  it('switches to notes and shows the commit-able prose', async () => {
    const user = userEvent.setup();
    catalog();
    render(<KnowledgeTab dir="/repo" />);
    await screen.findByText('The callback stays local.');
    await user.click(screen.getByRole('tab', { name: /Notes/i }));
    expect(await screen.findByText('PKCE is required.')).toBeInTheDocument();
    expect(screen.getByText('#7')).toBeInTheDocument();
  });

  it('imports markdown edits through the sync command', async () => {
    const user = userEvent.setup();
    const report: VantaNoteSyncReport = {
      imported: 1,
      updated: 0,
      unchanged: 0,
      conflicts: 0,
      retracted: 0,
      skipped: 0,
      notes: [{ ...note, id: 9, body: 'Imported from markdown.' }],
    };
    catalog();
    syncMock.mockResolvedValue(report);
    render(<KnowledgeTab dir="/repo" />);
    await screen.findByText('The callback stays local.');
    await user.click(screen.getByRole('tab', { name: /Notes/i }));
    await user.click(screen.getByRole('button', { name: /Sync edits/i }));
    await waitFor(() => expect(syncMock).toHaveBeenCalledWith('/repo'));
    expect(await screen.findByText(/Imported 1, updated 0/)).toBeInTheDocument();
    expect(await screen.findByText('Imported from markdown.')).toBeInTheDocument();
  });

  it('surfaces a backend failure instead of an empty knowledge base', async () => {
    recallMock.mockRejectedValue(new Error('store unavailable'));
    treeMock.mockResolvedValue([]);
    listMock.mockResolvedValue([]);
    render(<KnowledgeTab dir="/repo" />);
    expect(await screen.findByRole('alert')).toHaveTextContent('store unavailable');
  });

  it('says what to do when the agent has not written anything yet', async () => {
    recallMock.mockResolvedValue([]);
    treeMock.mockResolvedValue([]);
    listMock.mockResolvedValue([]);
    render(<KnowledgeTab dir="/repo" />);
    expect(await screen.findByText('No memories match')).toBeInTheDocument();
  });
});
