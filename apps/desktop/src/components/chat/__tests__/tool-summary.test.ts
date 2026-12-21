import { describe, expect, it } from 'vitest';
import {
  baseName,
  formatElapsed,
  friendlyToolName,
  isDiffTool,
  isFileMutatingTool,
  isToolBlocked,
  summarizeToolArgs,
  toolDisplayStatus,
  toolDurationMs,
  toolStatusColor,
  toolStatusLabel,
} from '../tool-summary';

describe('friendlyToolName', () => {
  it('drops the agent_/haru_ namespace and title-cases', () => {
    expect(friendlyToolName('agent_read_file')).toBe('Read File');
    expect(friendlyToolName('haru_apply_patch')).toBe('Apply Patch');
    expect(friendlyToolName('grep')).toBe('Grep');
  });

  it('truncates a very long name', () => {
    const out = friendlyToolName('agent_some_extremely_long_tool_name_for_files');
    expect(out.length).toBeLessThanOrEqual(28);
    expect(out.endsWith('…')).toBe(true);
  });

  it('survives an empty name', () => {
    expect(friendlyToolName('')).toBe('');
  });
});

describe('summarizeToolArgs', () => {
  it('uses the path as the subject, with its parent for context', () => {
    expect(summarizeToolArgs({ path: 'src/lib/api/files.ts' })).toBe('api/files.ts');
  });

  it('uses the command for a shell call', () => {
    expect(summarizeToolArgs({ command: 'cargo check' })).toBe('cargo check');
  });

  it('appends a scalar modifier', () => {
    expect(summarizeToolArgs({ path: 'a/b/c.ts', offset: 40 })).toBe('b/c.ts · offset: 40');
  });

  it('joins an array of paths', () => {
    expect(summarizeToolArgs({ paths: ['a.ts', 'b.ts'] })).toBe('a.ts, b.ts');
  });

  it('summarises a pattern search', () => {
    expect(summarizeToolArgs({ pattern: 'useEffect' })).toBe('useEffect');
  });

  it('falls back to a key list when no argument is a scalar', () => {
    expect(summarizeToolArgs({ edits: {} })).toBe('{ edits }');
  });

  it('annotates array lengths in the key-list fallback', () => {
    expect(summarizeToolArgs({ lines: [1, 2, 3] })).toBe('{ lines [3] }');
  });

  it('elides the tail past three keys', () => {
    expect(summarizeToolArgs({ a: {}, b: {}, c: {}, d: {} })).toBe('{ a, b, c, … }');
  });

  it('is empty for missing or empty arguments', () => {
    expect(summarizeToolArgs(undefined)).toBe('');
    expect(summarizeToolArgs(null)).toBe('');
    expect(summarizeToolArgs({})).toBe('');
  });

  it('never exceeds the limit and never contains a newline', () => {
    const out = summarizeToolArgs({ command: 'x'.repeat(400) });
    expect(out.length).toBeLessThanOrEqual(88);
    expect(out).toContain('…');
    expect(summarizeToolArgs({ command: 'a\nb' })).not.toContain('\n');
  });

  it('honours an explicit limit', () => {
    expect(summarizeToolArgs({ command: 'abcdefghij' }, 6).length).toBeLessThanOrEqual(6);
  });
});

describe('baseName', () => {
  it('keeps the parent folder for context', () => {
    expect(baseName('src/lib/api/files.ts')).toBe('api/files.ts');
  });

  it('normalises backslashes and trailing slashes', () => {
    expect(baseName('C:\\proj\\src\\main.rs')).toBe('src/main.rs');
    expect(baseName('a/b/')).toBe('a/b');
  });

  it('returns a bare name unchanged when it is already long', () => {
    expect(baseName('a-very-long-file-name-indeed.ts')).toBe('a-very-long-file-name-indeed.ts');
  });
});

describe('tool status', () => {
  it('treats pending + error as blocked, not as a failure', () => {
    expect(isToolBlocked({ status: 'pending', error: 'repeated call' })).toBe(true);
    expect(toolDisplayStatus({ status: 'pending', error: 'repeated call' })).toBe('blocked');
  });

  it('does not treat a bare pending as blocked', () => {
    expect(isToolBlocked({ status: 'pending' })).toBe(false);
  });

  it('maps every plain status', () => {
    expect(toolDisplayStatus({ status: 'running' })).toBe('running');
    expect(toolDisplayStatus({ status: 'completed' })).toBe('ok');
    expect(toolDisplayStatus({ status: 'error' })).toBe('failed');
  });

  it('never reports a failed call as blocked', () => {
    expect(toolDisplayStatus({ status: 'error', error: 'boom' })).toBe('failed');
  });

  it('gives every display status a token colour and a label', () => {
    for (const s of ['running', 'ok', 'failed', 'blocked'] as const) {
      expect(toolStatusColor(s)).toMatch(/^var\(--/);
      expect(toolStatusLabel(s)).toBeTruthy();
    }
  });

  it('gives each display status a distinct colour', () => {
    const colors = (['running', 'ok', 'failed', 'blocked'] as const).map(toolStatusColor);
    expect(new Set(colors).size).toBe(4);
  });
});

describe('duration', () => {
  it('formats sub-second, second and minute scales', () => {
    expect(formatElapsed(0)).toBe('0ms');
    expect(formatElapsed(340)).toBe('340ms');
    expect(formatElapsed(1250)).toBe('1.3s');
    expect(formatElapsed(59_000)).toBe('59.0s');
    expect(formatElapsed(125_000)).toBe('2m 5s');
  });

  it('is defensive about bad input', () => {
    expect(formatElapsed(-5)).toBe('0ms');
    expect(formatElapsed(NaN)).toBe('0ms');
  });

  it('is null while the call is in flight', () => {
    expect(toolDurationMs({ status: 'running', startedAt: 1, endedAt: 2 })).toBeNull();
    expect(toolDurationMs({ status: 'pending', startedAt: 1, endedAt: 2 })).toBeNull();
  });

  it('is the wall-clock span once the call has ended', () => {
    expect(toolDurationMs({ status: 'completed', startedAt: 100, endedAt: 1450 })).toBe(1350);
  });

  it('is null when either timestamp is missing or inverted', () => {
    expect(toolDurationMs({ status: 'completed', startedAt: 100 })).toBeNull();
    expect(toolDurationMs({ status: 'completed', endedAt: 100 })).toBeNull();
    expect(toolDurationMs({ status: 'completed', startedAt: 200, endedAt: 100 })).toBeNull();
  });
});

describe('tool classification', () => {
  it('recognises file-mutating tools', () => {
    for (const n of ['agent_write_file', 'apply_patch', 'str_replace', 'create_file', 'agent_edit']) {
      expect(isFileMutatingTool(n)).toBe(true);
    }
  });

  it('does not treat read-only tools as mutating', () => {
    for (const n of ['read_file', 'grep', 'list_dir', 'webfetch']) {
      expect(isFileMutatingTool(n)).toBe(false);
    }
  });

  it('recognises a diff-producing tool by name', () => {
    expect(isDiffTool('git_diff', undefined)).toBe(true);
    expect(isDiffTool('apply_patch', undefined)).toBe(true);
  });

  it('recognises a diff-producing tool by its output shape', () => {
    expect(isDiffTool('run_command', '@@ -1 +1 @@\n-a\n+b')).toBe(true);
    expect(isDiffTool('run_command', 'diff --git a/x b/x')).toBe(true);
  });

  it('leaves ordinary output alone', () => {
    expect(isDiffTool('read_file', 'const a = 1;')).toBe(false);
    expect(isDiffTool('read_file', undefined)).toBe(false);
  });
});
