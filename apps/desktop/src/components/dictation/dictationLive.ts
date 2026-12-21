/**
 * Live dictation pipeline (pure, no React and no microphone).
 *
 * The capture graph hands raw device-rate frames here. Three stages run in
 * order:
 *
 * 1. {@link StreamResampler} - stateful linear resampling to 16 kHz.
 * 2. {@link WindowSegmenter}  - energy VAD + overlapping speech windows.
 * 3. {@link stabilizePartial} - overlap-aware text merge for the ghost preview.
 *
 * Only speech windows are ever sent to the backend, only one inference runs at
 * a time (the caller owns the single in-flight slot), and the segmenter keeps a
 * bounded sliding buffer. Nothing here writes audio anywhere.
 */

export const LIVE_SAMPLE_RATE = 16_000;
export const LIVE_FRAME_MS = 20;
export const LIVE_FRAME_SAMPLES = (LIVE_SAMPLE_RATE * LIVE_FRAME_MS) / 1000;
export const LIVE_WINDOW_MS = 2_000;
export const LIVE_OVERLAP_MS = 250;
export const LIVE_HOP_MS = LIVE_WINDOW_MS - LIVE_OVERLAP_MS;
export const LIVE_MIN_WINDOW_MS = 400;
export const LIVE_PRE_ROLL_MS = 150;
export const LIVE_SPEECH_HANGOVER_MS = 400;
export const LIVE_ONSET_MS = 60;
export const LIVE_MAX_BUFFER_MS = 5_000;

export interface LiveWindow {
  /** Monotonic across a take; the backend echoes it on the partial. */
  seq: number;
  /** Absolute sample offsets in the 16 kHz stream (diagnostics/tests). */
  startSample: number;
  endSample: number;
  samples: Float32Array;
}

/**
 * Stateful linear resampler. Keeping the fractional phase across frames avoids
 * the small pitch drift of resampling each worklet frame independently.
 */
export class StreamResampler {
  private readonly ratio: number;
  private carry = new Float32Array(0);
  private position = 0;

  constructor(
    inputRate: number,
    targetRate: number = LIVE_SAMPLE_RATE,
  ) {
    this.ratio = inputRate > 0 ? inputRate / targetRate : 1;
  }

  push(input: Float32Array): Float32Array {
    if (input.length === 0) return new Float32Array(0);
    if (!Number.isFinite(this.ratio) || this.ratio <= 0) return input.slice();
    if (this.ratio === 1) return input.slice();

    const joined = new Float32Array(this.carry.length + input.length);
    joined.set(this.carry, 0);
    joined.set(input, this.carry.length);

    const out: number[] = [];
    let position = this.position;
    // Interpolation needs a right-hand neighbour; the last sample is carried
    // to the next push instead of being approximated.
    while (position + 1 < joined.length) {
      const left = Math.floor(position);
      const fraction = position - left;
      out.push(joined[left] * (1 - fraction) + joined[left + 1] * fraction);
      position += this.ratio;
    }
    const consumed = Math.min(Math.floor(position), joined.length);
    this.position = position - consumed;
    this.carry = joined.slice(consumed);
    return Float32Array.from(out);
  }

  reset(): void {
    this.carry = new Float32Array(0);
    this.position = 0;
  }
}

export interface VadReading {
  /** Frame energy is above the adaptive threshold. */
  speech: boolean;
  /** Speech including the hangover, used to keep a window open. */
  active: boolean;
  rms: number;
  threshold: number;
}

/**
 * Energy VAD with an adaptive noise floor. The floor only learns from
 * non-speech frames, so a long sentence cannot raise the threshold above the
 * speaker's own voice. The absolute floor keeps a digitally silent room from
 * making the gate hypersensitive.
 */
export class EnergyVad {
  private noiseFloor = 0.002;
  private aboveMs = 0;
  private belowMs = 0;
  private active = false;

  constructor(
    private readonly options: {
      frameMs?: number;
      minSpeechRms?: number;
      noiseMultiplier?: number;
      onsetMs?: number;
      hangoverMs?: number;
    } = {},
  ) {}

  push(samples: Float32Array): VadReading {
    let sum = 0;
    for (let index = 0; index < samples.length; index += 1) {
      sum += samples[index] * samples[index];
    }
    const rms = samples.length > 0 ? Math.sqrt(sum / samples.length) : 0;
    const frameMs = this.options.frameMs ?? LIVE_FRAME_MS;
    const threshold = Math.max(
      this.options.minSpeechRms ?? 0.006,
      this.noiseFloor * (this.options.noiseMultiplier ?? 3.2),
    );
    const speech = rms >= threshold;

    if (speech) {
      this.aboveMs += frameMs;
      this.belowMs = 0;
      if (this.aboveMs >= (this.options.onsetMs ?? LIVE_ONSET_MS)) this.active = true;
    } else {
      this.aboveMs = 0;
      this.belowMs += frameMs;
      // Learn the room only while it is not speech, and slowly enough that a
      // single quiet syllable does not move the gate.
      this.noiseFloor = this.noiseFloor * 0.95 + rms * 0.05;
      if (this.belowMs >= (this.options.hangoverMs ?? LIVE_SPEECH_HANGOVER_MS)) {
        this.active = false;
      }
    }
    return { speech, active: this.active, rms, threshold };
  }

  reset(): void {
    this.noiseFloor = 0.002;
    this.aboveMs = 0;
    this.belowMs = 0;
    this.active = false;
  }
}

interface Chunk {
  start: number;
  data: Float32Array;
}

interface SegmenterOptions {
  sampleRate?: number;
  windowMs?: number;
  overlapMs?: number;
  minWindowMs?: number;
  preRollMs?: number;
  hangoverMs?: number;
  maxBufferMs?: number;
}

/**
 * Turns a continuous 16 kHz stream into overlapping speech windows.
 *
 * - A window is only emitted while the VAD says speech is active.
 * - Windows are `windowMs` long and advance by `windowMs - overlapMs` while
 *   speech continues, so the next inference sees the tail of the previous one.
 * - When speech pauses past the hangover, the last window ends at the speech
 *   tail instead of running through silence, and a short utterance still gets
 *   exactly one window.
 * - The buffer is capped at `maxBufferMs`; older chunks are dropped instead of
 *   growing with the utterance.
 */
export class WindowSegmenter {
  private readonly sampleRate: number;
  private readonly windowSamples: number;
  private readonly hopSamples: number;
  private readonly minWindowSamples: number;
  private readonly preRollSamples: number;
  private readonly maxBufferSamples: number;
  private readonly vad: EnergyVad;
  private chunks: Chunk[] = [];
  private bufferStart = 0;
  private received = 0;
  private vadLeftover: number[] = [];
  private seq = 0;
  private speechActive = false;
  private nextWindowStart = -1;

  constructor(options: SegmenterOptions = {}) {
    this.sampleRate = options.sampleRate ?? LIVE_SAMPLE_RATE;
    const msToSamples = (ms: number) => Math.round((ms / 1000) * this.sampleRate);
    this.windowSamples = msToSamples(options.windowMs ?? LIVE_WINDOW_MS);
    this.hopSamples = this.windowSamples - msToSamples(options.overlapMs ?? LIVE_OVERLAP_MS);
    this.minWindowSamples = msToSamples(options.minWindowMs ?? LIVE_MIN_WINDOW_MS);
    this.preRollSamples = msToSamples(options.preRollMs ?? LIVE_PRE_ROLL_MS);
    this.maxBufferSamples = msToSamples(options.maxBufferMs ?? LIVE_MAX_BUFFER_MS);
    this.vad = new EnergyVad({ hangoverMs: options.hangoverMs ?? LIVE_SPEECH_HANGOVER_MS });
  }

  push(input: Float32Array): LiveWindow[] {
    if (input.length === 0) return [];
    this.chunks.push({ start: this.received, data: input.slice() });
    this.received += input.length;

    // Frame the stream for the VAD. Leftover samples carry to the next push.
    const frame: number[] = this.vadLeftover.slice();
    for (let index = 0; index < input.length; index += 1) frame.push(input[index]);
    const windows: LiveWindow[] = [];
    const frameBase = this.received - frame.length;
    let consumed = 0;
    while (frame.length - consumed >= LIVE_FRAME_SAMPLES) {
      const chunk = Float32Array.from(frame.slice(consumed, consumed + LIVE_FRAME_SAMPLES));
      const frameStart = frameBase + consumed;
      consumed += LIVE_FRAME_SAMPLES;
      windows.push(...this.onVadFrame(frameStart, this.vad.push(chunk)));
    }
    this.vadLeftover = frame.slice(consumed);
    this.trim();
    return windows;
  }

  private onVadFrame(frameStart: number, reading: VadReading): LiveWindow[] {
    const out: LiveWindow[] = [];
    if (reading.active && !this.speechActive) {
      this.speechActive = true;
      this.nextWindowStart = Math.max(this.bufferStart, frameStart - this.preRollSamples);
    }
    if (reading.active && this.nextWindowStart >= 0) {
      while (frameStart + LIVE_FRAME_SAMPLES - this.nextWindowStart >= this.windowSamples) {
        out.push(this.take(this.nextWindowStart, this.nextWindowStart + this.windowSamples));
        this.nextWindowStart += this.hopSamples;
      }
    }
    if (!reading.active && this.speechActive) {
      this.speechActive = false;
      if (this.nextWindowStart >= 0) {
        const end = Math.min(this.received, frameStart + LIVE_FRAME_SAMPLES + this.preRollSamples);
        if (end - this.nextWindowStart >= this.minWindowSamples) {
          out.push(this.take(this.nextWindowStart, end));
        }
      }
      this.nextWindowStart = -1;
    }
    return out;
  }

  private take(start: number, end: number): LiveWindow {
    this.seq += 1;
    return {
      seq: this.seq,
      startSample: start,
      endSample: end,
      samples: this.slice(start, end),
    };
  }

  private slice(start: number, end: number): Float32Array {
    const from = Math.max(start, this.bufferStart);
    const out = new Float32Array(Math.max(0, end - from));
    let written = 0;
    for (const chunk of this.chunks) {
      const chunkEnd = chunk.start + chunk.data.length;
      if (chunkEnd <= from) continue;
      if (chunk.start >= end) break;
      const localStart = Math.max(0, from - chunk.start);
      const localEnd = Math.min(chunk.data.length, end - chunk.start);
      if (localEnd <= localStart) continue;
      out.set(chunk.data.subarray(localStart, localEnd), written);
      written += localEnd - localStart;
    }
    return written === out.length ? out : out.slice(0, written);
  }

  private trim(): void {
    const keepFrom = this.received - this.maxBufferSamples;
    if (keepFrom <= this.bufferStart) return;
    while (this.chunks.length > 0) {
      const head = this.chunks[0];
      const headEnd = head.start + head.data.length;
      if (headEnd <= keepFrom) {
        this.chunks.shift();
        this.bufferStart = headEnd;
        continue;
      }
      if (head.start < keepFrom) {
        const drop = keepFrom - head.start;
        this.chunks[0] = { start: keepFrom, data: head.data.slice(drop) };
        this.bufferStart = keepFrom;
      }
      break;
    }
  }

  /** Speech is still active when the user stops: expose the open tail. */
  flush(): LiveWindow | null {
    if (this.nextWindowStart < 0) return null;
    const end = this.received;
    if (end - this.nextWindowStart < this.minWindowSamples) return null;
    const window = this.take(this.nextWindowStart, end);
    this.nextWindowStart = -1;
    return window;
  }

  reset(): void {
    this.chunks = [];
    this.bufferStart = 0;
    this.received = 0;
    this.vadLeftover = [];
    this.seq = 0;
    this.speechActive = false;
    this.nextWindowStart = -1;
    this.vad.reset();
  }
}

const STOPWORDS = new Set([
  'the', 'a', 'an', 'and', 'or', 'of', 'to', 'in', 'on', 'it', 'is', 'was',
  'for', 'with', 'that', 'this', 'as', 'at', 'by', 'be', 'are', 'we', 'you', 'i',
]);

function bareToken(token: string): string {
  return token.toLowerCase().replace(/^[^\p{L}\p{N}]+|[^\p{L}\p{N}]+$/gu, '');
}

function tokenize(text: string): string[] {
  return text.trim().split(/\s+/).filter(Boolean);
}

/**
 * How many trailing tokens of `previous` are repeated at the start of `next`.
 * A single matching token is only trusted when it is distinctive: "the" at a
 * window boundary is far more likely to be a fresh word than a repetition.
 */
export function overlapTokenCount(previous: string[], next: string[], maxOverlap = 12): number {
  const max = Math.min(previous.length, next.length, maxOverlap);
  for (let count = max; count >= 1; count -= 1) {
    let matches = true;
    for (let index = 0; index < count; index += 1) {
      if (bareToken(previous[previous.length - count + index]) !== bareToken(next[index])) {
        matches = false;
        break;
      }
    }
    if (!matches) continue;
    if (count === 1) {
      const token = bareToken(next[0]);
      if (token.length < 4 || STOPWORDS.has(token)) continue;
    }
    return count;
  }
  return 0;
}

/**
 * Merge a new window hypothesis into the displayed partial.
 *
 * The overlapping tail of the previous display is replaced by the new text
 * (which re-recognised the same audio with more right context), so words are
 * neither duplicated nor left in their old unstable form. With no overlap the
 * texts are appended, except for a single repeated boundary word.
 */
export function stabilizePartial(previous: string, next: string, maxOverlap = 12): string {
  const nextTokens = tokenize(next);
  if (nextTokens.length === 0) return previous;
  const previousTokens = tokenize(previous);
  if (previousTokens.length === 0) return nextTokens.join(' ');

  const overlap = overlapTokenCount(previousTokens, nextTokens, maxOverlap);
  if (overlap > 0) {
    return [...previousTokens.slice(0, previousTokens.length - overlap), ...nextTokens].join(' ');
  }

  // No exact overlap: if the first new word already ends the previous text,
  // drop that one duplicate instead of showing it twice.
  const boundary = bareToken(nextTokens[0]);
  for (let index = previousTokens.length - 1; index >= Math.max(0, previousTokens.length - 4); index -= 1) {
    if (bareToken(previousTokens[index]) !== boundary) continue;
    if (boundary.length < 4 && !STOPWORDS.has(boundary)) break;
    return [...previousTokens.slice(0, index), ...nextTokens].join(' ');
  }
  return [...previousTokens, ...nextTokens].join(' ');
}

/** Suffix-only display for a bounded ghost line: the newest words matter. */
export function tailEllipsis(text: string, maxChars = 240): string {
  if (text.length <= maxChars) return text;
  return `…${text.slice(text.length - maxChars + 1)}`;
}

/**
 * Coalesces partial updates to at most one per `intervalMs`, keeping only the
 * newest text. The returned function is what the hook hands to React state.
 */
export function createPartialThrottle(
  apply: (text: string) => void,
  intervalMs = 100,
  now: () => number = () => Date.now(),
): { push: (text: string) => void; flush: () => void; dispose: () => void } {
  let last = 0;
  let pending: string | null = null;
  let timer: ReturnType<typeof setTimeout> | null = null;

  const deliver = () => {
    timer = null;
    if (pending === null) return;
    const text = pending;
    pending = null;
    last = now();
    apply(text);
  };

  return {
    push(text: string) {
      pending = text;
      const elapsed = now() - last;
      if (elapsed >= intervalMs) {
        if (timer !== null) {
          clearTimeout(timer);
          timer = null;
        }
        deliver();
        return;
      }
      if (timer === null) timer = setTimeout(deliver, intervalMs - elapsed);
    },
    flush() {
      if (timer !== null) {
        clearTimeout(timer);
        timer = null;
      }
      deliver();
    },
    dispose() {
      if (timer !== null) clearTimeout(timer);
      timer = null;
      pending = null;
    },
  };
}
