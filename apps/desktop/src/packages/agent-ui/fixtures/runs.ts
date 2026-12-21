import type { HarnessTaskSection } from '../../../lib/api/harness';
import type { ThreadMarker } from '../../../lib/api/markers';

/**
 * Transcript run fixtures shared by the regression tests. Each one reproduces
 * a real terminal shape: an answer stored beside events, a stopped run, a
 * failed image run, a model switch marker and an image attachment.
 */
export type RunFixtureKind =
  | 'completed'
  | 'events-only'
  | 'stopped'
  | 'failed'
  | 'model-switched'
  | 'image-attachment';

export interface RunFixture {
  section: HarnessTaskSection;
  marker?: ThreadMarker;
}

const base = {
  task_seq: 1,
  session_id: 's1',
  thread_id: 't1',
  started_at_ms: 1_000,
  ended_at_ms: 2_000,
  turns_used: 3,
  files_changed: [],
};

export const RUN_FIXTURES: Record<RunFixtureKind, RunFixture> = {
  completed: {
    section: {
      ...base,
      goal: 'Fix the parser',
      status: 'completed',
      messages: [
        { seq: 1, role: 'user', content: 'Fix the parser', ts: 1_000 },
        {
          seq: 2,
          role: 'assistant',
          content: 'The parser now handles quoted strings.',
          ts: 1_900,
          // Events exist but none of them carries the answer: the old renderer
          // dropped `content` whenever this array was non-empty.
          parts: {
            reasoning: 'The tokenizer was the cause.',
            events: [
              { kind: 'reasoning', text: 'The tokenizer was the cause.', ts: 1_800 },
              { kind: 'tool', name: 'read_file', status: 'ok', arguments: { path: 'parser.ts' }, ts: 1_850 },
            ],
          },
        },
      ],
    },
  },
  'events-only': {
    section: {
      ...base,
      goal: 'Rename the symbol',
      status: 'completed',
      messages: [
        { seq: 1, role: 'user', content: 'Rename the symbol', ts: 1_000 },
        {
          seq: 2,
          role: 'assistant',
          content: '',
          ts: 1_900,
          parts: {
            events: [
              { kind: 'tool', name: 'grep', status: 'ok', arguments: { pattern: 'oldName' }, ts: 1_400 },
              { kind: 'message', text: 'Renamed oldName to newName in 3 files.', ts: 1_900 },
            ],
          },
        },
      ],
    },
  },
  stopped: {
    section: {
      ...base,
      goal: 'Long refactor',
      status: 'aborted',
      error: 'Session aborted by user.',
      messages: [
        { seq: 1, role: 'user', content: 'Long refactor', ts: 1_000 },
        {
          seq: 2,
          role: 'assistant',
          content: 'Partial answer before the stop: two of the four call sites are migrated.',
          ts: 1_900,
        },
      ],
    },
  },
  failed: {
    section: {
      ...base,
      goal: 'Read the screenshot',
      status: 'failed',
      error: 'HTTP 400: image_url is not supported by this model',
      messages: [
        {
          seq: 1,
          role: 'user',
          content: 'What is in this screenshot?',
          ts: 1_000,
          parts: { attachments: [{ path: 'shots/ui.png', media_type: 'image/png' }] },
        },
        {
          seq: 2,
          role: 'assistant',
          content: 'I could not read the image with this model.',
          ts: 1_900,
        },
      ],
    },
  },
  'model-switched': {
    section: {
      ...base,
      goal: 'Try a stronger model',
      status: 'completed',
      messages: [
        { seq: 1, role: 'user', content: 'Try a stronger model', ts: 1_000 },
        { seq: 2, role: 'assistant', content: 'Switched and finished the task.', ts: 1_900 },
      ],
    },
    marker: {
      id: 'mark-1',
      thread_id: 't1',
      session_id: 's1',
      kind: 'profile',
      payload: { from_model: 'gpt-5', to_model: 'claude-sonnet-4' },
      created_at_ms: 1_500,
    },
  },
  'image-attachment': {
    section: {
      ...base,
      goal: 'Describe the mockup',
      status: 'completed',
      messages: [
        {
          seq: 1,
          role: 'user',
          content: 'Describe the mockup',
          ts: 1_000,
          parts: { attachments: [{ path: 'shots/mockup.png', media_type: 'image/png' }] },
        },
        {
          seq: 2,
          role: 'assistant',
          content: 'The mockup shows a two-column settings dialog.',
          ts: 1_900,
        },
      ],
    },
  },
};
