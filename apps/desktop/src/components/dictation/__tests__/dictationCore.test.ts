import { describe, expect, it, vi } from 'vitest';
import {
  bytesToBase64,
  canUseDictationShortcut,
  cleanTranscript,
  concatFrames,
  dictationKeyAction,
  dictationProgressDetail,
  dictationProgressPercent,
  dictationShortcutLabel,
  dictationStageLabel,
  dictationUnavailableReason,
  downsampleMono,
  formatDictationBytes,
  formatDictationElapsed,
  insertAtSelection,
  matchesDictationBinding,
  matchesDictationShortcut,
  parseDictationBinding,
  pcm16FromFloat,
  shortDictationError,
  withTimeout,
} from '../dictationCore';

describe('dictation audio helpers', () => {
  it('concatenates worklet frames in order', () => {
    const result = concatFrames([new Float32Array([0.1, 0.2]), new Float32Array([0.3])]);
    expect(result.length).toBe(3);
    expect(result[0]).toBeCloseTo(0.1, 5);
    expect(result[1]).toBeCloseTo(0.2, 5);
    expect(result[2]).toBeCloseTo(0.3, 5);
  });

  it('downsamples 48 kHz mono to 16 kHz', () => {
    const input = new Float32Array(4800);
    for (let i = 0; i < input.length; i += 1) input[i] = i;
    const result = downsampleMono(input, 48_000, 16_000);
    expect(result.length).toBe(1600);
    expect(result[0]).toBeCloseTo(0, 5);
    expect(result[1]).toBeCloseTo(3, 5);
  });

  it('clamps PCM16 samples to the signed range', () => {
    const pcm = pcm16FromFloat(new Float32Array([-2, -1, 0, 1, 2]));
    expect(Array.from(pcm)).toEqual([-32768, -32768, 0, 32767, 32767]);
  });

  it('base64-encodes in chunks without changing bytes', () => {
    const bytes = new Uint8Array([0, 1, 2, 253, 254, 255]);
    expect(atob(bytesToBase64(bytes))).toBe(String.fromCharCode(...bytes));
  });
});

describe('dictation transcript insertion', () => {
  it('inserts at the caret and keeps the rest of the draft', () => {
    const result = insertAtSelection('draft  tail', 6, 6, 'hello');
    expect(result.value).toBe('draft hello tail');
    expect(result.caret).toBe(11);
  });

  it('replaces a selection without adding spaces to the replaced word', () => {
    const result = insertAtSelection('run the tests', 4, 7, 'all');
    expect(result.value).toBe('run all tests');
    expect(result.caret).toBe(7);
  });

  it('adds a leading space only when the caret is inside a word', () => {
    const result = insertAtSelection('hello world', 5, 5, 'big');
    expect(result.value).toBe('hello big world');
  });

  it('does not append a trailing space at the end of the draft', () => {
    const result = insertAtSelection('hello', 5, 5, 'world');
    expect(result.value).toBe('hello world');
  });

  it('leaves the draft untouched for an empty transcript', () => {
    const result = insertAtSelection('unchanged', 3, 3, '   ');
    expect(result.value).toBe('unchanged');
    expect(result.caret).toBe(3);
  });

  it('normalizes out-of-order and out-of-range selections', () => {
    const result = insertAtSelection('abc', 99, -1, 'x');
    expect(result.value).toBe('x');
    expect(result.caret).toBe(1);
  });
});

describe('dictation transcript cleanup', () => {
  it('normalizes whitespace without rewriting words', () => {
    expect(cleanTranscript('  add   a test\tfor login ')).toBe('add a test for login');
  });

  it('drops non-speech markers instead of inserting them', () => {
    expect(cleanTranscript('[BLANK_AUDIO]')).toBe('');
    expect(cleanTranscript('(silence)')).toBe('');
    expect(cleanTranscript('[Music]')).toBe('');
    expect(cleanTranscript('(clippers whirring)')).toBe('');
    expect(cleanTranscript('***')).toBe('');
  });

  it('keeps real speech that mentions a marker word', () => {
    expect(cleanTranscript('play the music')).toBe('play the music');
  });
});

describe('dictation shortcut', () => {
  it('matches Ctrl/Cmd+Shift+Space and rejects OS-reserved or plain Space', () => {
    const base = { code: 'Space', key: ' ', shiftKey: true, altKey: false };
    expect(matchesDictationShortcut({ ...base, ctrlKey: true, metaKey: false })).toBe(true);
    expect(matchesDictationShortcut({ ...base, ctrlKey: false, metaKey: true })).toBe(true);
    expect(matchesDictationShortcut({ ...base, ctrlKey: false, metaKey: false })).toBe(false);
    expect(matchesDictationShortcut({ ...base, ctrlKey: true, metaKey: false, shiftKey: false })).toBe(false);
    expect(matchesDictationShortcut({ ...base, ctrlKey: true, metaKey: false, altKey: true })).toBe(false);
  });

  it('uses truthful platform labels', () => {
    expect(dictationShortcutLabel(true)).toBe('⌘⇧Space');
    expect(dictationShortcutLabel(false)).toBe('Ctrl+Shift+Space');
  });

  it('formats bounded elapsed time', () => {
    expect(formatDictationElapsed(0)).toBe('0:00');
    expect(formatDictationElapsed(7_400)).toBe('0:07');
    expect(formatDictationElapsed(65_000)).toBe('1:05');
  });

  it('parses and matches the persisted binding', () => {
    const base = { code: 'Space', key: ' ', ctrlKey: true, metaKey: false, shiftKey: true, altKey: false };
    expect(matchesDictationBinding(base, 'Ctrl+Shift+Space')).toBe(true);
    expect(matchesDictationBinding(base, null)).toBe(true);
    expect(matchesDictationBinding({ ...base, shiftKey: false }, 'Ctrl+Shift+Space')).toBe(false);
    expect(
      matchesDictationBinding(
        { code: 'KeyD', key: 'd', ctrlKey: false, metaKey: false, shiftKey: false, altKey: true },
        'Alt+D',
      ),
    ).toBe(true);
    expect(parseDictationBinding('  ')).toEqual({ ctrl: true, meta: false, shift: true, alt: false, key: 'Space' });
    expect(parseDictationBinding('Cmd+Shift+Space').meta).toBe(true);
  });

  it('formats setup bytes, stages and indeterminate progress for humans', () => {
    expect(formatDictationBytes(147_964_211)).toBe('148 MB');
    expect(formatDictationBytes(3_900_000)).toBe('3.9 MB');
    expect(formatDictationBytes(0)).toBe('0 MB');
    expect(dictationStageLabel('engine')).toBe('Downloading the local engine');
    expect(dictationStageLabel('model')).toBe('Downloading the English model');
    expect(dictationStageLabel('verify')).toBe('Verifying downloaded files');
    expect(dictationStageLabel('done')).toBe('Finishing setup');
    expect(dictationProgressPercent(74_000_000, 148_000_000)).toBe(50);
    expect(dictationProgressPercent(1, 0)).toBeNull();
    expect(dictationProgressPercent(200, 100)).toBe(100);
    expect(dictationProgressDetail({ stage: 'model', received: 74_000_000, total: 148_000_000 })).toBe(
      '74 MB of 148 MB · 50%',
    );
    expect(dictationProgressDetail({ stage: 'verify', received: 0, total: 0 })).toBe('checking files');
    expect(dictationProgressDetail({ stage: 'done', received: 0, total: 0 })).toBe('ready');
  });

  it('only owns the shortcut in the focused composer, not other inputs or dialogs', () => {
    const root = document.createElement('div');
    const textarea = document.createElement('textarea');
    const otherInput = document.createElement('input');
    const button = document.createElement('button');
    const dialog = document.createElement('div');
    dialog.setAttribute('role', 'dialog');
    const dialogInput = document.createElement('input');
    dialog.appendChild(dialogInput);
    root.appendChild(textarea);
    root.appendChild(button);
    document.body.append(root, otherInput, dialog);

    expect(canUseDictationShortcut(root, textarea, true)).toBe(true);
    expect(canUseDictationShortcut(root, button, true)).toBe(true);
    expect(canUseDictationShortcut(root, document.body, true)).toBe(true);
    expect(canUseDictationShortcut(root, otherInput, true)).toBe(false);
    expect(canUseDictationShortcut(root, dialogInput, true)).toBe(false);
    expect(canUseDictationShortcut(root, textarea, false)).toBe(false);
  });
});

describe('dictation engine states', () => {
  const base = {
    reason: null as string | null,
    captureSupported: true,
    setupSupported: true,
    hexAvailable: true,
    activeEngine: 'hex',
  };

  it('is ready when nothing is missing', () => {
    expect(dictationUnavailableReason(base)).toBeNull();
  });

  it('names Hex and routes to the Hex action when it is missing', () => {
    const info = dictationUnavailableReason({ ...base, reason: 'hex_missing', hexAvailable: false });
    expect(info?.title).toBe('Hex not found');
    expect(info?.action).toBe('hex');
    expect(info?.detail).toContain('Install Hex');
    // The same answer when the reason lags behind the path check.
    expect(dictationUnavailableReason({ ...base, hexAvailable: false })?.title).toBe('Hex not found');
  });

  it('offers setup for a missing built-in model and nothing unsupported', () => {
    expect(
      dictationUnavailableReason({ ...base, activeEngine: 'builtin', reason: 'runtime_missing' }),
    ).toMatchObject({ title: 'Voice model not installed', action: 'setup' });
    expect(
      dictationUnavailableReason({ ...base, activeEngine: 'builtin', reason: 'model_invalid' }),
    ).toMatchObject({ title: 'Voice files need repair', action: 'setup' });
    expect(
      dictationUnavailableReason({ ...base, captureSupported: false, reason: 'unsupported_platform' }),
    ).toMatchObject({ title: 'Voice input unavailable', action: 'none' });
  });
});

describe('dictation key intent', () => {
  const key = (value: string, modifiers: Partial<KeyboardEvent> = {}) => ({
    key: value,
    shiftKey: false,
    altKey: false,
    ctrlKey: false,
    metaKey: false,
    ...modifiers,
  });

  it('commits on Enter and cancels on Escape only while a take is active', () => {
    expect(dictationKeyAction(key('Enter'), 'listening')).toBe('commit');
    expect(dictationKeyAction(key('Enter'), 'idle')).toBeNull();
    expect(dictationKeyAction(key('Enter'), 'transcribing')).toBeNull();
    expect(dictationKeyAction(key('Enter', { shiftKey: true }), 'listening')).toBeNull();
    expect(dictationKeyAction(key('Enter', { ctrlKey: true }), 'listening')).toBeNull();
    expect(dictationKeyAction(key('Escape'), 'listening')).toBe('cancel');
    expect(dictationKeyAction(key('Escape'), 'transcribing')).toBe('cancel');
    expect(dictationKeyAction(key('Escape'), 'idle')).toBeNull();
  });

  it('leaves keys to an open command menu', () => {
    expect(dictationKeyAction(key('Enter'), 'listening', true)).toBeNull();
    expect(dictationKeyAction(key('Escape'), 'listening', true)).toBeNull();
  });
});

describe('bounded dictation waits', () => {
  it('resolves with the fallback when the engine never answers', async () => {
    vi.useFakeTimers();
    try {
      const pending = withTimeout(new Promise<string>(() => {}), 1_000, 'fallback');
      await vi.advanceTimersByTimeAsync(1_000);
      await expect(pending).resolves.toBe('fallback');
    } finally {
      vi.useRealTimers();
    }
  });

  it('keeps a real value that settles in time', async () => {
    await expect(withTimeout(Promise.resolve('real'), 1_000, 'fallback')).resolves.toBe('real');
  });
});

describe('short dictation errors', () => {
  it('keeps one readable sentence and clamps long ones', () => {
    expect(shortDictationError('The Hex voice engine did not answer in time. Try again.')).toBe(
      'The Hex voice engine did not answer in time.',
    );
    expect(shortDictationError('   ')).toBe('Voice input failed.');
    const clamped = shortDictationError('x'.repeat(300), 20);
    expect(clamped.length).toBe(20);
    expect(clamped.endsWith('…')).toBe(true);
  });
});
