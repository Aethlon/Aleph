import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { expect, it, vi } from 'vitest';
import McpTab from '../McpTab';

const invoke = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/core', () => ({ invoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn(async () => () => {}) }));

it('imports a server into the form, saves its credential reference, and tests the live connection', async () => {
  let saved = false;
  invoke.mockImplementation(async (command: string) => {
    if (command === 'mcp_list_details_cmd') {
      return saved ? [{ name: 'docs', command: 'docs-mcp', args: [], env: {}, connected: true, tool_count: 1 }] : [];
    }
    if (command === 'mcp_list_tools_cmd') return [];
    if (command === 'mcp_save_server_cmd') {
      saved = true;
      return { ok: true, name: 'docs', tool_count: 1 };
    }
    if (command === 'mcp_test_server_cmd') return 1;
    throw new Error(`Unexpected command ${command}`);
  });

  render(<McpTab />);
  await screen.findByText(/No MCP servers configured/);
  fireEvent.click(screen.getAllByRole('button', { name: 'Add server' })[0]);
  fireEvent.click(screen.getByText('Import server JSON'));
  const reference = '${env:DOCS_TOKEN}';
  fireEvent.change(screen.getByLabelText('MCP server configuration'), {
    target: { value: JSON.stringify({ mcpServers: { docs: {
      command: 'docs-mcp', args: ['--projects=a,b'], env: { API_KEY: reference },
    } } }) },
  });
  fireEvent.click(screen.getByRole('button', { name: 'Fill from JSON' }));
  fireEvent.click(screen.getByRole('button', { name: 'Save server' }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('mcp_save_server_cmd', {
    name: 'docs', command: 'docs-mcp', args: ['--projects=a,b'], env: { API_KEY: reference },
  }));
  fireEvent.click(await screen.findByRole('button', { name: 'Test connection' }));
  expect(await screen.findByText('Responded with 1 tool')).toBeInTheDocument();
  expect(invoke).toHaveBeenCalledWith('mcp_test_server_cmd', { name: 'docs' });
});

it('imports hosted MCP URLs without requiring a local executable', async () => {
  invoke.mockImplementation(async (command: string) => {
    if (command === 'mcp_list_details_cmd' || command === 'mcp_list_tools_cmd') return [];
    if (command === 'mcp_save_server_cmd') return { ok: true, name: 'docs', tool_count: 1 };
    throw new Error(`Unexpected command ${command}`);
  });
  render(<McpTab />);
  await screen.findByText(/No MCP servers configured/);
  fireEvent.click(screen.getAllByRole('button', { name: 'Add server' })[0]);
  fireEvent.click(screen.getByText('Import server JSON'));
  const url = 'https://example.com/mcp?project_ref=demo';
  const headers = { Authorization: 'Bearer ${env:DOCS_TOKEN}' };
  fireEvent.change(screen.getByLabelText('MCP server configuration'), {
    target: { value: JSON.stringify({ mcpServers: { docs: { type: 'http', url, headers } } }) },
  });
  fireEvent.click(screen.getByRole('button', { name: 'Fill from JSON' }));
  expect(screen.getByPlaceholderText('https://example.com/mcp')).toHaveValue(url);
  expect(screen.queryByPlaceholderText('npx')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Save server' }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith('mcp_save_server_cmd', {
    name: 'docs', url, headers, command: '', args: [], env: {},
  }));
});
