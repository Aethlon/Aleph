import { describe, expect, it } from 'vitest';
import { createElement } from 'react';
import { act, render, screen } from '@testing-library/react';
import { screenshotPath, ToolTrace, toolDisplayStatus, toolOutputText } from '../tool-trace';
import { useAgentRunStore, type AgentRun } from '../../../store/agentRunStore';

it('shows a delegated worker as one minimal row with its live progress', () => {
  const base: AgentRun = {
    id: 'test-worker', dir: 'C:/project', projectName: 'HARU', goal: 'Check the UI',
    kind: 'verify', status: 'running', currentTool: 'npm test', turnsUsed: 1,
    timeMs: 0, startedAt: 10, source: 'spawn', parentSessionId: 'first-session',
  };
  const other: AgentRun = {
    ...base, id: 'research-worker', kind: 'research', parentSessionId: 'second-session',
    currentTool: 'search docs',
  };
  const original = useAgentRunStore.getState().runs;
  useAgentRunStore.setState({ runs: [other, base] });
  const view = render(createElement(ToolTrace, {
    tool: { name: 'delegate_task', status: 'ok', sessionId: base.parentSessionId,
      input: { goal: base.goal }, output: JSON.stringify({ sub_agent_id: base.id }) },
  }));
  try {
    expect(screen.getByText('Delegating')).toBeInTheDocument();
    expect(screen.getByText('Check the UI')).toBeInTheDocument();
    expect(screen.getByText('verify')).toBeInTheDocument();
    expect(screen.getByText('Running · npm test')).toBeInTheDocument();
    expect(screen.queryByText('Running · search docs')).toBeNull();
    // No mascot card or persona names: the row is plain text.
    expect(view.container.querySelector('.haru-agent-bot')).toBeNull();
    expect(view.container.querySelector('.haru-delegate-card')).toBeNull();
    expect(screen.queryByText('Tick')).toBeNull();
    expect(screen.queryByText('Orbit')).toBeNull();
    act(() => useAgentRunStore.setState({ runs: [other, { ...base, status: 'completed' }] }));
    expect(screen.getByText('Delegated')).toBeInTheDocument();
    expect(screen.getByText('Done')).toBeInTheDocument();
    expect(view.container.querySelector('.haru-agent-bot')).toBeNull();
  } finally {
    view.unmount();
    useAgentRunStore.setState({ runs: original });
  }
});

describe('toolDisplayStatus', () => {
  it('uses one status vocabulary for the row and the error reason', () => {
    expect(toolDisplayStatus({ status: 'started' })).toBe('running');
    expect(toolDisplayStatus({ status: 'failed' })).toBe('error');
    expect(toolDisplayStatus({ status: 'completed', output: 'Tool error: denied' })).toBe('error');
    expect(toolDisplayStatus({ status: 'cancelled' })).toBe('ok');
  });
});

describe('toolOutputText', () => {
  it('unwraps a bounded result and labels a partial excerpt', () => {
    expect(toolOutputText(JSON.stringify({
      ok: true,
      output: '  const selected = option.id;',
      original_chars: 20000,
      truncated: true,
    }))).toBe('  const selected = option.id;\n… output truncated');
  });

  it('preserves a JSON file that happens to contain an output field', () => {
    const source = '{"output":"keep the source intact"}';
    expect(toolOutputText(source)).toBe(source);
  });

  it('unwraps a nested routed result and a JSON-encoded payload', () => {
    const inner = JSON.stringify({ haru_tool_result: true, output: '```genui\n{}\n```' });
    expect(
      toolOutputText(JSON.stringify({ ok: true, original_chars: 12, output: inner })),
    ).toBe('```genui\n{}\n```');
    expect(toolOutputText(JSON.stringify('plain text'))).toBe('plain text');
  });
});

describe('screenshotPath', () => {
  it('reads a direct browser_screenshot result', () => {
    expect(
      screenshotPath({
        name: 'browser_screenshot',
        status: 'ok',
        output: JSON.stringify({ ok: true, path: 'C:/shots/t1.png' }),
      }),
    ).toBe('C:/shots/t1.png');
  });

  it('unwraps the router output envelope', () => {
    expect(
      screenshotPath({
        name: 'browser_screenshot',
        status: 'ok',
        output: JSON.stringify({
          ok: true,
          original_chars: 120,
          output: JSON.stringify({ ok: true, path: 'C:/shots/t2.png' }),
        }),
      }),
    ).toBe('C:/shots/t2.png');
  });

  it('ignores other tools and malformed output', () => {
    expect(screenshotPath({ name: 'read_file', status: 'ok', output: '{"path":"x"}' })).toBeNull();
    expect(screenshotPath({ name: 'browser_screenshot', status: 'ok', output: 'nope' })).toBeNull();
  });
});
