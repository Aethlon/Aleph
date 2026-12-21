import type { RawExecutionEvent } from '../tool-call/events';

/** Raw spellings the harness has emitted for the same lifecycle moments. */
export const RAW_EXECUTION_EVENTS: RawExecutionEvent[] = [
  { id: 'e1', tool: 'run_command', status: 'queued' },
  { id: 'e2', tool: 'run_command', status: 'running' },
  { id: 'e3', tool: 'run_command', status: 'done', output: 'ok' },
  { id: 'e4', tool: 'run_command', status: 'error', error: 'exit 1' },
  { id: 'e5', tool: 'write_to_file', status: 'stopped' },
  { id: 'e6', tool: 'write_to_file', status: 'rejected' },
  { id: 'e7', tool: 'read_file', status: 'completed', reasoning: 'I should read first' },
  { id: 'e8', tool: 'read_file', status: 'completed' },
];
