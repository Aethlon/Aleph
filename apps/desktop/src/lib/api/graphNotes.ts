/**
 * Shared graph notes: the collaboration layer between the person in the Graph
 * panel and the agent's `vanta op=graph_note(s)` tool.
 *
 * One table backs both surfaces, so a note written here is already readable by
 * the agent and vice versa. The subject (`label`, `file`, `line`) is stored with
 * the note rather than resolved from the graph: the symbols view is bounded and
 * a note must still name its node after that node falls out of the slice.
 *
 * A note is a pin, not a task: `status` is only `open` | `resolved` here. The
 * agent's tool and these commands share the same validation in Rust.
 */
import { invoke } from '../transport';

export type GraphNoteKind = 'note' | 'risk' | 'question' | 'plan';
export type GraphNoteStatus = 'open' | 'resolved';
export type GraphNoteAuthor = 'user' | 'agent';

export interface GraphNote {
  id: number;
  node_id: string;
  label: string;
  file?: string | null;
  line?: number | null;
  kind: GraphNoteKind;
  body: string;
  author: GraphNoteAuthor;
  status: GraphNoteStatus;
  created_ms: number;
  updated_ms: number;
}

/** What the panel knows when someone pins a note on the focused node. */
export interface GraphNoteDraft {
  nodeId: string;
  label: string;
  file?: string;
  line?: number;
  kind: GraphNoteKind;
  body: string;
}

export interface GraphNoteFilter {
  nodeId?: string;
  status?: GraphNoteStatus | 'all';
  file?: string;
  limit?: number;
}

export const graphNotesApi = {
  list: (dir: string, filter: GraphNoteFilter = {}) =>
    invoke<GraphNote[]>('graph_notes_list', {
      dir,
      nodeId: filter.nodeId ?? null,
      status: filter.status ?? null,
      file: filter.file ?? null,
      limit: filter.limit ?? null,
    }),
  add: (dir: string, draft: GraphNoteDraft, author: GraphNoteAuthor = 'user') =>
    invoke<GraphNote>('graph_note_add', {
      dir,
      nodeId: draft.nodeId,
      label: draft.label,
      file: draft.file ?? null,
      line: draft.line ?? null,
      kind: draft.kind,
      body: draft.body,
      author,
    }),
  setStatus: (dir: string, id: number, status: GraphNoteStatus) =>
    invoke<GraphNote | null>('graph_note_status', { dir, id, status }),
  remove: (dir: string, id: number) =>
    invoke<boolean>('graph_note_delete', { dir, id }),
};

export const GRAPH_NOTE_KINDS: { id: GraphNoteKind; label: string }[] = [
  { id: 'note', label: 'Note' },
  { id: 'risk', label: 'Risk' },
  { id: 'question', label: 'Question' },
  { id: 'plan', label: 'Plan' },
];
