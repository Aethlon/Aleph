import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { BotPanel } from '../components/BotPanel';
import {
  AGENT_PANEL_SECTIONS,
  type CrewActionContext,
  type CrewPanelSectionConfig,
} from '../config';
import type { CrewAgent, CrewTask } from '../types';

const agent: CrewAgent = {
  id: 'agent-1',
  name: 'Inbox triage',
  description: 'Sorts the inbox and drafts replies.',
  provider: 'anthropic',
  model: 'claude-sonnet-4-5',
  system_prompt: 'You triage the inbox. Never send without approval.',
  cwd: 'C:\\projects\\inbox',
  created_at_ms: 1_700_000_000_000,
  updated_at_ms: 1_700_000_100_000,
  status: 'active',
};

const task = (id: string, turns: number, toolCalls: number): CrewTask => ({
  id,
  kind: 'edit',
  status: 'completed',
  goal: `Run ${id}`,
  dir: agent.cwd,
  created_at_ms: 1_700_000_000_000,
  turns,
  tool_calls: toolCalls,
  files_changed: 2,
  insertions: 6,
  deletions: 1,
  untracked_files: 0,
});

const context: CrewActionContext = { refresh: vi.fn(), notify: vi.fn() };

describe('BotPanel is driven by config', () => {
  it('renders one tab per configured section', () => {
    render(<BotPanel agent={agent} tasks={[]} triggers={[]} context={context} />);
    const tabs = screen.getAllByRole('tab');
    expect(tabs).toHaveLength(AGENT_PANEL_SECTIONS.length);
    for (const section of AGENT_PANEL_SECTIONS) {
      expect(screen.getByRole('tab', { name: new RegExp(section.label) })).toBeInTheDocument();
    }
  });

  it('shows the memory section with the system prompt', () => {
    render(<BotPanel agent={agent} tasks={[]} triggers={[]} context={context} />);
    expect(screen.getByRole('heading', { name: 'What it remembers' })).toBeInTheDocument();
    expect(screen.getByText(/Never send without approval/)).toBeInTheDocument();
  });

  it('switches to usage and sums the loaded runs', async () => {
    render(
      <BotPanel agent={agent} tasks={[task('a', 3, 5), task('b', 2, 4)]} triggers={[]} context={context} />,
    );
    const user = userEvent.setup();
    await user.click(screen.getByRole('tab', { name: /Usage/ }));
    expect(screen.getByRole('heading', { name: 'What it has spent' })).toBeInTheDocument();
    expect(screen.getByText('+12 −2')).toBeInTheDocument();
    expect(screen.getByText('9')).toBeInTheDocument();
  });

  it('renders only the sections it is given', () => {
    const sections: CrewPanelSectionConfig[] = [
      { ...AGENT_PANEL_SECTIONS[3], id: 'only-model', label: 'Only model' },
    ];
    render(
      <BotPanel agent={agent} tasks={[]} triggers={[]} context={context} sections={sections} />,
    );
    expect(screen.getAllByRole('tab')).toHaveLength(1);
    expect(screen.getByRole('tab', { name: /Only model/ })).toBeInTheDocument();
    expect(screen.getByText('anthropic')).toBeInTheDocument();
    expect(screen.queryByRole('tab', { name: /Memory/ })).not.toBeInTheDocument();
  });

  it('wires tabs to their panel with keyboard support', async () => {
    render(<BotPanel agent={agent} tasks={[]} triggers={[]} context={context} />);
    const user = userEvent.setup();
    const first = screen.getAllByRole('tab')[0];
    first.focus();
    await user.keyboard('{ArrowRight}');
    expect(screen.getAllByRole('tab')[1]).toHaveAttribute('aria-selected', 'true');
    const panel = screen.getByRole('tabpanel');
    expect(panel).toHaveAttribute('aria-labelledby', screen.getAllByRole('tab')[1].id);
  });
});
