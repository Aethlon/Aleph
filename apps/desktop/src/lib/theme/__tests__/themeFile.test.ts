import { describe, it, expect, beforeEach, vi } from 'vitest';

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: invokeMock }));

const { openMock, saveMock } = vi.hoisted(() => ({ openMock: vi.fn(), saveMock: vi.fn() }));
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: openMock, save: saveMock }));

import { exportCustomThemeFile, importCustomThemeFile } from '../themeFile';
import { customThemeFromBuiltin, serializeCustomThemeFile } from '../schema';

beforeEach(() => {
  invokeMock.mockReset();
  openMock.mockReset();
  saveMock.mockReset();
});

describe('export', () => {
  it('writes the serialised document to the path the dialog returned', async () => {
    saveMock.mockResolvedValue('C:/themes/nord.haru-theme.json');
    invokeMock.mockResolvedValue(null);
    const document = customThemeFromBuiltin('nord');

    const outcome = await exportCustomThemeFile(document);

    expect(outcome).toEqual({ status: 'saved', path: 'C:/themes/nord.haru-theme.json' });
    expect(saveMock).toHaveBeenCalledWith(
      expect.objectContaining({
        defaultPath: 'nord-custom.haru-theme.json',
        filters: [{ name: 'Aleph theme', extensions: ['json'] }],
      }),
    );
    const [, args] = invokeMock.mock.calls[0];
    expect(args.path).toBe('C:/themes/nord.haru-theme.json');
    expect(args.content).toBe(serializeCustomThemeFile(document));
  });

  it('reports a cancelled dialog without touching the disk', async () => {
    saveMock.mockResolvedValue(null);
    expect(await exportCustomThemeFile(customThemeFromBuiltin('nord'))).toEqual({ status: 'cancelled' });
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it('surfaces a write failure instead of claiming success', async () => {
    saveMock.mockResolvedValue('C:/themes/nord.json');
    invokeMock.mockRejectedValue(new Error('That file could not be written: disk full'));
    const outcome = await exportCustomThemeFile(customThemeFromBuiltin('nord'));
    expect(outcome).toEqual({ status: 'failed', message: 'That file could not be written: disk full' });
  });
});

describe('import', () => {
  const good = JSON.stringify({
    version: 1,
    name: 'Shared',
    mode: 'dark',
    appearance: 'base',
    base: 'nord',
    tokens: { accent: '#88c0d0' },
  });

  it('returns the parsed document for a valid file', async () => {
    openMock.mockResolvedValue('C:/themes/shared.json');
    invokeMock.mockResolvedValue(good);
    const outcome = await importCustomThemeFile();
    expect(outcome.status).toBe('imported');
    if (outcome.status !== 'imported') return;
    expect(outcome.document.name).toBe('Shared');
    expect(outcome.document.tokens.accent).toBe('#88c0d0');
    expect(outcome.path).toBe('C:/themes/shared.json');
  });

  it('accepts the array shape a multi-select dialog can return', async () => {
    openMock.mockResolvedValue(['C:/themes/shared.json']);
    invokeMock.mockResolvedValue(good);
    const outcome = await importCustomThemeFile();
    expect(outcome.status).toBe('imported');
  });

  it('reports a cancelled dialog', async () => {
    openMock.mockResolvedValue(null);
    expect(await importCustomThemeFile()).toEqual({ status: 'cancelled' });
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it('returns field paths for an invalid document rather than throwing', async () => {
    openMock.mockResolvedValue('C:/themes/bad.json');
    invokeMock.mockResolvedValue(JSON.stringify({ name: '', mode: 'sideways', tokens: { nope: '#fff' } }));
    const outcome = await importCustomThemeFile();
    expect(outcome.status).toBe('invalid');
    if (outcome.status !== 'invalid') return;
    const paths = outcome.errors.map((e) => e.path);
    expect(paths).toContain('name');
    expect(paths).toContain('mode');
    expect(paths).toContain('tokens.nope');
    expect(outcome.path).toBe('C:/themes/bad.json');
  });

  it('reports a JSON syntax error as a validation error', async () => {
    openMock.mockResolvedValue('C:/themes/bad.json');
    invokeMock.mockResolvedValue('{ oops');
    const outcome = await importCustomThemeFile();
    expect(outcome.status).toBe('invalid');
    if (outcome.status !== 'invalid') return;
    expect(outcome.errors[0].message).toMatch(/Not valid JSON/);
  });

  it('reports a read failure with the path it failed on', async () => {
    openMock.mockResolvedValue('C:/themes/locked.json');
    invokeMock.mockRejectedValue(new Error('That file could not be read: access denied'));
    const outcome = await importCustomThemeFile();
    expect(outcome).toEqual({
      status: 'failed',
      path: 'C:/themes/locked.json',
      message: 'That file could not be read: access denied',
    });
  });
});
