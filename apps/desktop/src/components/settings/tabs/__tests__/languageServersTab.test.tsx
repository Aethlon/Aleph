import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen, waitFor } from '@testing-library/react';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

import LanguageServersTab from '../LanguageServersTab';
import { useLspStore } from '../../../../lib/lsp/lspStore';

beforeEach(() => {
  cleanup();
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(null);
  useLspStore.setState({
    servers: [],
    serversLoaded: true,
    serversError: null,
    privateNpm: null,
    installs: new Map(),
  });
});

afterEach(() => cleanup());

describe('LanguageServersTab', () => {
  it('renders an empty state when list and recipe commands return no data', async () => {
    render(<LanguageServersTab />);

    expect(screen.getByText(/automatic installation/i)).toBeInTheDocument();
    expect(await screen.findByText(/no language servers registered/i)).toBeInTheDocument();
    await waitFor(() => expect(screen.queryByText(/could not be read/i)).toBeNull());
  });
});
