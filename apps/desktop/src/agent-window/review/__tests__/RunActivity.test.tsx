import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import type { TurnItem } from '../../../lib/api/runs';
import { RunActivity } from '../RunsPanel';

function tool(name: string, payload: string): TurnItem {
  return {
    id: name, run_id: 'run', thread_id: 'thread', project_dir: '/project', seq: 3,
    item_type: 'tool', role: 'assistant', text: name, tool_name: name,
    status: 'completed', payload_json: payload, created_at_ms: 1000,
  };
}

describe('run activity', () => {
  it('uses event time, deduplicates modified paths and hides raw tool output', () => {
    render(<RunActivity items={[tool('apply_patch', JSON.stringify({
      ts: 2000, arguments: { path: 'src/a.ts' }, modified_file: 'src/a.ts',
      modified_files: ['src/a.ts', 'src\\b.ts'], output: 'private result',
    }))]} />);
    expect(screen.getByText('a.ts')).toHaveAttribute('title', 'src/a.ts');
    expect(screen.getByText('b.ts')).toHaveAttribute('title', 'src\\b.ts');
    expect(screen.queryByText('private result')).toBeNull();
    expect(screen.getByRole('time')).toHaveAttribute('datetime', new Date(2000).toISOString());
  });

  it('branches only for an identified delegation and tolerates truncated events', () => {
    const output = JSON.stringify({ output: JSON.stringify({ sub_agent_id: 'worker-1' }) });
    render(<RunActivity items={[
      tool('delegate_task', output), tool('view_file', output), tool('delegate', '{'),
    ]} />);
    expect(screen.getAllByRole('listitem')).toHaveLength(3);
    expect(screen.getByText('Subagent')).toHaveTextContent('Subagent');
    expect(screen.getByText('worker-1')).toBeInTheDocument();
    expect(screen.getAllByRole('time')[2]).toHaveAttribute('datetime', new Date(1000).toISOString());
  });
});
