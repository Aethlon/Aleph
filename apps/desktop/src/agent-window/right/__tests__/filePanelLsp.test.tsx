import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import FilePanel from '../FilePanel';
import type { AgentLspResult } from '../../../lib/api/agentLsp';

const core = vi.hoisted(() => ({ invoke: vi.fn() }));
const lsp = vi.hoisted(() => ({ agentLspView: vi.fn() }));

vi.mock('@tauri-apps/api/core', () => ({
  invoke: core.invoke,
  convertFileSrc: (path: string) => path,
}));

vi.mock('../../../lib/api/agentLsp', () => ({
  agentLspView: lsp.agentLspView,
}));

vi.mock('../../../components/chat-code-lezer', () => ({
  getLanguage: vi.fn(async () => null),
  highlightText: vi.fn(() => []),
}));

function diagnosticsResult(message: string): AgentLspResult {
  return {
    op: 'diagnostics',
    confirmed: true,
    state: 'confirmed',
    version: 1,
    summary: { error_count: 1, warning_count: 0, info_count: 0, hint_count: 0 },
    diagnostics: [
      {
        file_path: 'src/fixture.ts',
        line: 1,
        character: 1,
        end_line: 1,
        end_character: 2,
        severity: 'Error',
        message,
        source: 'fixture-lsp',
        code: 'E_FIXTURE',
      },
    ],
  };
}

function renderPanel(
  initialPath = 'src/fixture.ts',
  options: { root?: string; projectPath?: string | null } = {},
) {
  return render(
    <FilePanel
      root={options.root ?? 'C:/fixture-project'}
      projectPath={options.projectPath ?? 'C:/fixture-project'}
      initialPath={initialPath}
      onOpenInIde={() => {}}
    />,
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  core.invoke.mockImplementation(async (cmd: string, args?: Record<string, unknown>) => {
    if (cmd === 'agent_find_files') {
      return { files: ['src/fixture.ts', 'src/other.ts'] };
    }
    if (cmd === 'agent_read_file') {
      const path = String(args?.path ?? 'src/fixture.ts');
      return {
        path,
        content: `// ${path}\nconst fixture = 1;\n`,
        total_lines: 2,
        truncated: false,
      };
    }
    return null;
  });
  lsp.agentLspView.mockReset();
});

describe('FilePanel LSP surfaces', () => {
  it('offers Symbols and Diagnostics without asking the language server on open', async () => {
    renderPanel();

    expect(await screen.findByRole('button', { name: 'Symbols' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Diagnostics' })).toBeInTheDocument();
    expect(lsp.agentLspView).not.toHaveBeenCalled();
  });

  it('requests symbols against the checkout while resolving policy from the base project', async () => {
    lsp.agentLspView.mockResolvedValue({
      op: 'symbols',
      symbols: [
        { name: 'fixture', kind: 12, detail: 'function', line: 2, character: 1 },
        {
          name: 'nested',
          kind: 13,
          detail: '',
          line: 3,
          character: 1,
          children: [],
        },
      ],
    } satisfies AgentLspResult);
    renderPanel('src/fixture.ts', {
      root: 'C:/worktrees/thread-1',
      projectPath: 'C:/fixture-project',
    });
    await screen.findByRole('button', { name: 'Symbols' });

    fireEvent.click(screen.getByRole('button', { name: 'Symbols' }));

    await waitFor(() =>
      expect(lsp.agentLspView).toHaveBeenCalledWith({
        sandboxRoot: 'C:/worktrees/thread-1',
        projectPath: 'C:/fixture-project',
        path: 'src/fixture.ts',
        op: 'symbols',
      }),
    );
    expect(await screen.findByText('fixture')).toBeInTheDocument();
    expect(screen.getByText('Function')).toBeInTheDocument();
    expect(screen.getByText('L2')).toBeInTheDocument();
  });

  it('calls a confirmed empty diagnostics result clean, with the severity chips', async () => {
    lsp.agentLspView.mockResolvedValue({
      op: 'diagnostics',
      confirmed: true,
      state: 'confirmed',
      version: 2,
      summary: { error_count: 0, warning_count: 0, info_count: 0, hint_count: 0 },
      diagnostics: [],
    } satisfies AgentLspResult);
    renderPanel();
    await screen.findByRole('button', { name: 'Diagnostics' });

    fireEvent.click(screen.getByRole('button', { name: 'Diagnostics' }));

    expect(await screen.findByText('No diagnostics reported.')).toBeInTheDocument();
    expect(screen.getByText('0 errors')).toBeInTheDocument();
    expect(screen.getByText('Confirmed')).toBeInTheDocument();
  });

  it('never presents an unconfirmed empty result as clean', async () => {
    lsp.agentLspView.mockResolvedValue({
      op: 'diagnostics',
      confirmed: false,
      state: 'running, publish pending',
      version: null,
      summary: { error_count: 0, warning_count: 0, info_count: 0, hint_count: 0 },
      diagnostics: [],
    } satisfies AgentLspResult);
    renderPanel();
    await screen.findByRole('button', { name: 'Diagnostics' });

    fireEvent.click(screen.getByRole('button', { name: 'Diagnostics' }));

    expect(await screen.findByText(/running, publish pending/)).toBeInTheDocument();
    expect(screen.getByText(/Waiting for the language server/)).toBeInTheDocument();
    expect(screen.getByText('Not confirmed')).toBeInTheDocument();
    expect(screen.queryByText('No diagnostics reported.')).toBeNull();
  });

  it('refuses to ask for a file outside the thread checkout', async () => {
    renderPanel('../outside.ts');
    await screen.findByRole('button', { name: 'Symbols' });

    fireEvent.click(screen.getByRole('button', { name: 'Symbols' }));

    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('This file is outside the thread checkout.');
    expect(screen.getByText(/Only files inside this thread's checkout are in scope/)).toBeInTheDocument();
    expect(lsp.agentLspView).not.toHaveBeenCalled();
  });

  it('ignores a late answer for the previous file', async () => {
    let resolveFirst!: (value: AgentLspResult) => void;
    const first = new Promise<AgentLspResult>((resolve) => {
      resolveFirst = resolve;
    });
    lsp.agentLspView.mockReturnValueOnce(first);

    const { rerender } = renderPanel();
    await screen.findByRole('button', { name: 'Diagnostics' });
    fireEvent.click(screen.getByRole('button', { name: 'Diagnostics' }));
    await waitFor(() => expect(lsp.agentLspView).toHaveBeenCalledTimes(1));

    rerender(<FilePanel root="C:/fixture-project" initialPath="src/other.ts" targetKey={1} />);
    await screen.findByText('src/other.ts');

    await act(async () => {
      resolveFirst(diagnosticsResult('stale first-file result'));
      await first;
    });
    expect(screen.queryByText('stale first-file result')).toBeNull();

    lsp.agentLspView.mockResolvedValueOnce(diagnosticsResult('fresh second-file result'));
    fireEvent.click(screen.getByRole('button', { name: 'Diagnostics' }));
    expect(await screen.findByText('fresh second-file result')).toBeInTheDocument();
    expect(screen.queryByText('stale first-file result')).toBeNull();
  });
});
