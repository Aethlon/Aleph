/**
 * Pure dictation helpers. Keeping capture, resampling and caret insertion out
 * of the React hook makes the parts that can corrupt a draft testable without
 * a microphone or a live Tauri process.
 */

export const DICTATION_SAMPLE_RATE = 16_000;
export const DICTATION_MAX_MS = 60_000;
export const DICTATION_MIN_MS = 350;

export function formatDictationBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 MB';
  const megabytes = bytes / 1_000_000;
  if (megabytes >= 100) return `${Math.round(megabytes)} MB`;
  const tenths = megabytes.toFixed(1);
  return `${tenths.endsWith('.0') ? tenths.slice(0, -2) : tenths} MB`;
}

export function dictationStageLabel(stage: string): string {
  switch (stage) {
    case 'engine':
      return 'Downloading the local engine';
    case 'model':
      return 'Downloading the English model';
    case 'verify':
      return 'Verifying downloaded files';
    case 'done':
      return 'Finishing setup';
    default:
      return 'Preparing voice input';
  }
}

/** null means the server did not report a total; render an indeterminate bar. */
export function dictationProgressPercent(received: number, total: number): number | null {
  if (!Number.isFinite(total) || total <= 0 || !Number.isFinite(received)) return null;
  return Math.max(0, Math.min(100, Math.round((received / total) * 100)));
}

export function dictationProgressDetail(
  progress: { stage: string; received: number; total: number },
): string {
  const percent = dictationProgressPercent(progress.received, progress.total);
  if (percent === null) {
    if (progress.stage === 'verify') return 'checking files';
    if (progress.stage === 'done') return 'ready';
    return formatDictationBytes(progress.received);
  }
  return `${formatDictationBytes(progress.received)} of ${formatDictationBytes(progress.total)} · ${percent}%`;
}

/** Concatenate the worklet's Float32 frames into one mono buffer. */
export function concatFrames(frames: Float32Array[]): Float32Array {
  let total = 0;
  for (const frame of frames) total += frame.length;
  const out = new Float32Array(total);
  let offset = 0;
  for (const frame of frames) {
    out.set(frame, offset);
    offset += frame.length;
  }
  return out;
}

/**
 * Linear resampling is enough here: the source is speech downmixed to mono and
 * the model's own frontend re-frames it. This keeps the capture graph free of a
 * native resampler and works at every WebView2 device rate.
 */
export function downsampleMono(input: Float32Array, inputRate: number, targetRate = DICTATION_SAMPLE_RATE): Float32Array {
  if (input.length === 0) return new Float32Array(0);
  if (!Number.isFinite(inputRate) || inputRate <= 0) return input.slice();
  if (inputRate === targetRate) return input.slice();
  const ratio = inputRate / targetRate;
  const length = Math.max(1, Math.round(input.length / ratio));
  const out = new Float32Array(length);
  for (let i = 0; i < length; i += 1) {
    const position = i * ratio;
    const left = Math.floor(position);
    const right = Math.min(left + 1, input.length - 1);
    const fraction = position - left;
    out[i] = input[left] * (1 - fraction) + input[right] * fraction;
  }
  return out;
}

/** Convert [-1, 1] floats to clamped little-endian 16-bit PCM samples. */
export function pcm16FromFloat(input: Float32Array): Int16Array {
  const out = new Int16Array(input.length);
  for (let i = 0; i < input.length; i += 1) {
    const sample = Math.max(-1, Math.min(1, input[i]));
    out[i] = sample < 0 ? Math.round(sample * 0x8000) : Math.round(sample * 0x7fff);
  }
  return out;
}

/** Chunked base64: a 2 MB utterance must not spread into `String.fromCharCode`. */
export function bytesToBase64(bytes: Uint8Array): string {
  let binary = '';
  const chunk = 0x8000;
  for (let index = 0; index < bytes.length; index += chunk) {
    binary += String.fromCharCode(...bytes.subarray(index, index + chunk));
  }
  return btoa(binary);
}

/**
 * ASR models occasionally emit a non-speech marker instead of an empty
 * string. Treat those as "no speech" rather than inserting `[BLANK_AUDIO]`
 * into a prompt. Real transcripts are only whitespace-normalised.
 */
export function cleanTranscript(raw: string): string {
  const text = raw.split('\u0000').join('').replace(/[ \t]+/g, ' ').trim();
  if (!text) return '';
  // A bracketed sound event on silence/noise is a marker, not speech. Drop
  // the whole marker; the PCM energy gate handles the more common "you".
  if ((text.startsWith('[') && text.endsWith(']')) || (text.startsWith('(') && text.endsWith(')'))) return '';
  if (/^\[(?:blank_audio|silence|music|noise|sound|inaudible)\]$/i.test(text)) return '';
  if (/^\((?:silence|music|noise|inaudible)\)$/i.test(text)) return '';
  // A transcript with no letters or digits is a marker, not speech.
  if (!/[\p{L}\p{N}]/u.test(text)) return '';
  return text;
}

export interface InsertionResult {
  value: string;
  caret: number;
}

/**
 * Insert at the caret (or replace the selection) without disturbing the rest
 * of the draft. Spaces are added only where two words would otherwise touch.
 */
export function insertAtSelection(value: string, start: number, end: number, text: string): InsertionResult {
  const cleaned = text.trim();
  if (!cleaned) return { value, caret: Math.max(0, Math.min(value.length, start)) };
  const safeStart = Math.max(0, Math.min(value.length, Math.min(start, end)));
  const safeEnd = Math.max(safeStart, Math.min(value.length, Math.max(start, end)));
  const before = value.slice(0, safeStart);
  const after = value.slice(safeEnd);
  const prefix = before.length > 0 && !/\s$/.test(before) ? ' ' : '';
  const suffix = after.length > 0 && !/^\s/.test(after) ? ' ' : '';
  const inserted = `${prefix}${cleaned}${suffix}`;
  return {
    value: `${before}${inserted}${after}`,
    caret: safeStart + inserted.length,
  };
}

/**
 * A focused-app shortcut must never take over another input or a dialog. The
 * composer root is the only text area that may own the gesture; body focus is
 * allowed so the shortcut still works before the composer is clicked.
 */
export function canUseDictationShortcut(
  root: HTMLElement | null,
  active: Element | null = document.activeElement,
  focused = document.hasFocus(),
): boolean {
  if (!focused) return false;
  if (!active || active === document.body || active === document.documentElement) return true;
  if (root && root.contains(active)) return true;
  if (active.closest('[role="dialog"], [aria-modal="true"]')) return false;
  const tag = active.tagName.toLowerCase();
  if (tag === 'input' || tag === 'textarea' || tag === 'select') return false;
  if ((active as HTMLElement).isContentEditable) return false;
  return true;
}

/** The reliable focused-app fallback. Cmd/Ctrl+Space is reserved by many OSes. */
export function matchesDictationShortcut(event: Pick<KeyboardEvent, 'code' | 'key' | 'ctrlKey' | 'metaKey' | 'shiftKey' | 'altKey'>): boolean {
  if (event.altKey) return false;
  if (!(event.ctrlKey || event.metaKey) || !event.shiftKey) return false;
  return event.code === 'Space' || event.key === ' ';
}

export interface DictationBinding {
  ctrl: boolean;
  meta: boolean;
  shift: boolean;
  alt: boolean;
  key: string;
}

/**
 * Parse a persisted binding such as "Ctrl+Shift+Space", "Alt+D" or
 * "Cmd+Shift+Space". Unknown parts are ignored; a binding with no key falls
 * back to the default so a hand-edited config can never disable dictation.
 */
export function parseDictationBinding(label: string | null | undefined): DictationBinding {
  const fallback: DictationBinding = { ctrl: true, meta: false, shift: true, alt: false, key: 'Space' };
  const text = (label ?? '').trim();
  if (!text) return fallback;
  const parts = text.split('+').map((part) => part.trim()).filter(Boolean);
  if (parts.length === 0) return fallback;
  const binding: DictationBinding = { ctrl: false, meta: false, shift: false, alt: false, key: '' };
  for (const part of parts) {
    switch (part.toLowerCase()) {
      case 'ctrl':
      case 'control':
        binding.ctrl = true;
        break;
      case 'cmd':
      case 'meta':
      case 'super':
        binding.meta = true;
        break;
      case 'shift':
        binding.shift = true;
        break;
      case 'alt':
      case 'option':
        binding.alt = true;
        break;
      default:
        binding.key = part;
    }
  }
  return binding.key ? binding : fallback;
}

/** Match a keyboard event against a parsed binding (default modifiers). */
export function matchesDictationBinding(
  event: Pick<KeyboardEvent, 'code' | 'key' | 'ctrlKey' | 'metaKey' | 'shiftKey' | 'altKey'>,
  label: string | null | undefined,
): boolean {
  const binding = parseDictationBinding(label);
  if (event.ctrlKey !== binding.ctrl) return false;
  if (event.metaKey !== binding.meta) return false;
  if (event.shiftKey !== binding.shift) return false;
  if (event.altKey !== binding.alt) return false;
  const key = binding.key.toLowerCase();
  if (key === 'space') return event.code === 'Space' || event.key === ' ';
  return event.key.toLowerCase() === key || event.code.toLowerCase() === `key${key}`;
}

export function dictationShortcutLabel(isMac = /mac/i.test(navigator.platform || navigator.userAgent)): string {
  return isMac ? '⌘⇧Space' : 'Ctrl+Shift+Space';
}

export function formatDictationElapsed(ms: number): string {
  const totalSeconds = Math.max(0, Math.floor(ms / 1000));
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  return `${minutes}:${String(seconds).padStart(2, '0')}`;
}

/** The explicit, minimal engine states the mic affordance and status bar show. */
export type DictationEngineState =
  | 'checking'
  | 'unavailable'
  | 'warming'
  | 'ready'
  | 'listening'
  | 'transcribing'
  | 'error';

export interface DictationUnavailableInfo {
  /** Short state title, e.g. "Hex not found". */
  title: string;
  /** One sentence explaining what the person can do. */
  detail: string;
  /** Which action the UI should offer next. */
  action: 'hex' | 'setup' | 'none';
}

/**
 * Map the backend status to one honest unavailable state. Returns null when
 * voice input is ready. Pure so every surface (mic button, status bar,
 * settings) says the same thing.
 */
export function dictationUnavailableReason(input: {
  reason: string | null;
  captureSupported: boolean;
  setupSupported: boolean;
  hexAvailable: boolean;
  activeEngine: string;
}): DictationUnavailableInfo | null {
  const { reason, captureSupported, setupSupported, hexAvailable, activeEngine } = input;
  if (!captureSupported || reason === 'unsupported_platform') {
    return {
      title: 'Voice input unavailable',
      detail: 'This platform has no microphone bridge in Aleph yet.',
      action: 'none',
    };
  }
  if (reason === 'hex_missing' || (activeEngine === 'hex' && !hexAvailable)) {
    return {
      title: 'Hex not found',
      detail: 'Install Hex, point Aleph at it, or switch to the built-in engine.',
      action: 'hex',
    };
  }
  if (reason === 'runtime_missing' || reason === 'model_missing') {
    return {
      title: 'Voice model not installed',
      detail: 'The built-in Parakeet engine needs its one-time download.',
      action: setupSupported ? 'setup' : 'none',
    };
  }
  if (reason === 'model_invalid') {
    return {
      title: 'Voice files need repair',
      detail: 'Reinstall the built-in Parakeet files.',
      action: setupSupported ? 'setup' : 'none',
    };
  }
  if (reason === null) return null;
  return {
    title: 'Voice input unavailable',
    detail: 'Open voice settings to check the engine.',
    action: 'none',
  };
}

export type DictationKeyAction = 'commit' | 'cancel' | null;

/**
 * Enter while dictating commits the take (instead of sending the message);
 * Escape cancels it. A popup menu keeps the keys first, so choosing a slash
 * command or mention is never hijacked.
 */
export function dictationKeyAction(
  event: Pick<KeyboardEvent, 'key' | 'shiftKey' | 'altKey' | 'ctrlKey' | 'metaKey'>,
  phase: 'idle' | 'listening' | 'transcribing' | 'error',
  menuOpen = false,
): DictationKeyAction {
  if (menuOpen) return null;
  if (event.key === 'Escape') {
    return phase === 'listening' || phase === 'transcribing' ? 'cancel' : null;
  }
  if (event.key !== 'Enter') return null;
  if (event.shiftKey || event.altKey || event.ctrlKey || event.metaKey) return null;
  return phase === 'listening' ? 'commit' : null;
}

/**
 * Resolve with the promise's value, or with `fallback` after `ms`. Used to keep
 * every dictation wait bounded in the UI even when a native engine is slow.
 */
export function withTimeout<T>(promise: Promise<T>, ms: number, fallback: T): Promise<T> {
  return new Promise<T>((resolve) => {
    const timer = setTimeout(() => resolve(fallback), ms);
    promise.then(
      (value) => {
        clearTimeout(timer);
        resolve(value);
      },
      () => {
        clearTimeout(timer);
        resolve(fallback);
      },
    );
  });
}

/** One readable line for an error from the engine, never a stack or a URL. */
export function shortDictationError(message: string, max = 140): string {
  const text = message.replace(/\s+/g, ' ').trim();
  if (!text) return 'Voice input failed.';
  const sentence = text.match(/^.*?[.!?](?:\s|$)/)?.[0]?.trim() ?? text;
  if (sentence.length <= max) return sentence;
  return `${sentence.slice(0, max - 1).trimEnd()}…`;
}
