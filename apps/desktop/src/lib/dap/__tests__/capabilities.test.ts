import { describe, it, expect, beforeEach } from 'vitest';
import {
  dapErrorText,
  DapUnsupportedError,
  isDapMethodUnsupported,
  isDapUnsupportedError,
  isUnsupportedCommandError,
  resetDapSupportCache,
  unsupportedDapMethods,
  withDapFallback,
} from '../capabilities';

beforeEach(() => {
  resetDapSupportCache();
});

describe('capabilities - dapErrorText', () => {
  it('flattens every shape Tauri rejects with', () => {
    expect(dapErrorText('Command dap_restart not found')).toBe('Command dap_restart not found');
    expect(dapErrorText(new Error('boom'))).toBe('boom');
    expect(dapErrorText({ message: 'm' })).toBe('m');
    expect(dapErrorText({ error: 'e' })).toBe('e');
    expect(dapErrorText({ code: 7 })).toBe('{"code":7}');
    expect(dapErrorText(undefined)).toBe('undefined');
  });
});

describe('capabilities - isUnsupportedCommandError', () => {
  it('recognises the production Tauri rejection (a bare string)', () => {
    expect(isUnsupportedCommandError('Command dap_set_expression not found')).toBe(true);
  });

  it('recognises the browser shim rejection', () => {
    expect(
      isUnsupportedCommandError(
        new Error('window.__TAURI_INTERNALS__.invoke not found on the invoke registry'),
      ),
    ).toBe(true);
  });

  it('recognises an allowlist rejection', () => {
    expect(isUnsupportedCommandError('command dap_restart is not allowed')).toBe(true);
  });

  it('does NOT swallow a real adapter error', () => {
    // debugpy rejecting a frame is a genuine failure the user must see.
    expect(isUnsupportedCommandError('Cannot find frame 42')).toBe(false);
    expect(isUnsupportedCommandError(new Error('DAP request timed out'))).toBe(false);
  });

  it('does NOT swallow a transport failure - that must stay retryable', () => {
    // Caching this would disable a working feature for the rest of the run.
    expect(isUnsupportedCommandError('Debugger backend unavailable')).toBe(false);
    expect(isUnsupportedCommandError('window.__TAURI_INTERNALS__ is undefined')).toBe(false);
  });

  it('is false for an empty error', () => {
    expect(isUnsupportedCommandError('')).toBe(false);
    expect(isUnsupportedCommandError(null)).toBe(false);
  });
});

describe('capabilities - withDapFallback', () => {
  it('passes a successful call straight through and records nothing', async () => {
    const v = await withDapFallback('restart', 'dap_restart', async () => 'done');
    expect(v).toBe('done');
    expect(unsupportedDapMethods()).toEqual([]);
  });

  it('converts "no such command" into a typed unsupported error', async () => {
    await expect(
      withDapFallback('restart', 'dap_restart', async () => {
        throw 'Command dap_restart not found';
      }),
    ).rejects.toBeInstanceOf(DapUnsupportedError);
    expect(isDapMethodUnsupported('restart')).toBe(true);
    expect(unsupportedDapMethods()).toEqual(['restart']);
  });

  it('a transient failure is rethrown unchanged and NOT remembered', async () => {
    await expect(
      withDapFallback('setExpression', 'dap_set_expression', async () => {
        throw new Error('invoke failed');
      }),
    ).rejects.toThrow('invoke failed');
    expect(isDapMethodUnsupported('setExpression')).toBe(false);
  });

  it('does not re-invoke once a method is known missing', async () => {
    await expect(
      withDapFallback('restart', 'dap_restart', async () => {
        throw 'Command dap_restart not found';
      }),
    ).rejects.toBeInstanceOf(DapUnsupportedError);

    let called = false;
    await expect(
      withDapFallback('restart', 'dap_restart', async () => {
        called = true;
        return 'ok';
      }),
    ).rejects.toBeInstanceOf(DapUnsupportedError);
    expect(called).toBe(false);
  });

  it('the error names both the method and the command', async () => {
    try {
      await withDapFallback('setExpression', 'dap_set_expression', async () => {
        throw 'Command dap_set_expression not found';
      });
      expect.unreachable();
    } catch (e) {
      const err = e as DapUnsupportedError;
      expect(isDapUnsupportedError(err)).toBe(true);
      expect(err.method).toBe('setExpression');
      expect(err.command).toBe('dap_set_expression');
      expect(err.message).toContain('setExpression');
    }
  });

  it('resetDapSupportCache clears the memo', async () => {
    await expect(
      withDapFallback('restart', 'dap_restart', async () => {
        throw 'Command dap_restart not found';
      }),
    ).rejects.toBeInstanceOf(DapUnsupportedError);
    expect(unsupportedDapMethods()).toEqual(['restart']);
    resetDapSupportCache();
    expect(unsupportedDapMethods()).toEqual([]);
  });
});
