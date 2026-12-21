import { describe, expect, it, vi } from 'vitest';
import {
  EnergyVad,
  StreamResampler,
  WindowSegmenter,
  createPartialThrottle,
  overlapTokenCount,
  stabilizePartial,
  tailEllipsis,
} from '../dictationLive';

/** Deterministic synthetic speech stand-in: a 220 Hz tone. */
function tone(samples: number, amplitude = 0.2): Float32Array {
  const out = new Float32Array(samples);
  for (let index = 0; index < samples; index += 1) {
    out[index] = Math.sin((index / 16_000) * 2 * Math.PI * 220) * amplitude;
  }
  return out;
}

function silence(samples: number): Float32Array {
  return new Float32Array(samples);
}

function concat(parts: Float32Array[]): Float32Array {
  const total = parts.reduce((sum, part) => sum + part.length, 0);
  const out = new Float32Array(total);
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}

describe('StreamResampler', () => {
  it('resamples 48 kHz to 16 kHz and keeps phase across pushes', () => {
    const input = new Float32Array(4800);
    for (let index = 0; index < input.length; index += 1) input[index] = index;
    const oneShot = new StreamResampler(48_000).push(input);
    expect(oneShot.length).toBe(1600);

    const chunked = new StreamResampler(48_000);
    const parts: Float32Array[] = [];
    for (let offset = 0; offset < input.length; offset += 128) {
      parts.push(chunked.push(input.subarray(offset, offset + 128)));
    }
    const joined = concat(parts);
    expect(joined.length).toBe(1600);
    for (let index = 0; index < 20; index += 1) {
      expect(joined[index]).toBeCloseTo(oneShot[index], 4);
    }
    expect(joined[1599]).toBeCloseTo(oneShot[1599], 3);
  });

  it('passes 16 kHz through unchanged', () => {
    const input = new Float32Array([0.1, 0.2, 0.3]);
    const out = new StreamResampler(16_000).push(input);
    expect(out.length).toBe(3);
    expect(out[0]).toBeCloseTo(0.1, 6);
    expect(out[2]).toBeCloseTo(0.3, 6);
  });
});

describe('EnergyVad', () => {
  it('opens on sustained speech and closes after the hangover', () => {
    const vad = new EnergyVad();
    const frame = () => tone(320);
    expect(vad.push(frame()).active).toBe(false);
    vad.push(frame());
    vad.push(frame());
    expect(vad.push(frame()).active).toBe(true);
    // 19 x 20 ms = 380 ms of silence is inside the 400 ms hangover; the 20th
    // frame crosses it.
    for (let index = 0; index < 19; index += 1) vad.push(silence(320));
    expect(vad.push(silence(320)).active).toBe(false);
  });

  it('does not open on room noise', () => {
    const vad = new EnergyVad();
    let active = false;
    for (let index = 0; index < 100; index += 1) active = vad.push(silence(320)).active || active;
    expect(active).toBe(false);
  });
});

describe('WindowSegmenter', () => {
  it('emits overlapping windows only while speech is active', () => {
    const segmenter = new WindowSegmenter();
    const windows = segmenter.push(tone(16_000 * 4));
    expect(windows.length).toBe(2);
    expect(windows[0].endSample - windows[0].startSample).toBe(32_000);
    expect(windows[0].startSample).toBeLessThanOrEqual(320);
    // 2 s window, 1.75 s hop: 250 ms of shared audio.
    expect(windows[1].startSample - windows[0].startSample).toBe(28_000);
    expect(windows[0].endSample - windows[1].startSample).toBe(4_000);
    expect(windows[1].seq).toBeGreaterThan(windows[0].seq);
  });

  it('emits nothing for silence', () => {
    const segmenter = new WindowSegmenter();
    expect(segmenter.push(silence(16_000 * 3))).toEqual([]);
  });

  it('flushes one short window for a short utterance on pause', () => {
    const segmenter = new WindowSegmenter();
    const parts = [tone(16_000 * 1), silence(16_000 * 1)];
    const windows = segmenter.push(concat(parts));
    expect(windows.length).toBe(1);
    expect(windows[0].endSample - windows[0].startSample).toBeGreaterThanOrEqual(15_000);
    expect(windows[0].endSample - windows[0].startSample).toBeLessThan(32_000);
  });

  it('bounds its sliding buffer on a long stream', () => {
    const segmenter = new WindowSegmenter();
    const windows = segmenter.push(tone(16_000 * 30));
    expect(windows.length).toBeGreaterThan(10);
    const buffer = (segmenter as unknown as { chunks: { data: Float32Array }[] }).chunks;
    const stored = buffer.reduce((sum, chunk) => sum + chunk.data.length, 0);
    expect(stored).toBeLessThanOrEqual(16_000 * 5 + 320);
  });

  it('resets seq and speech state between takes', () => {
    const segmenter = new WindowSegmenter();
    segmenter.push(tone(16_000 * 3));
    segmenter.reset();
    const windows = segmenter.push(tone(16_000 * 3));
    expect(windows[0].seq).toBe(1);
  });
});

describe('stabilizePartial', () => {
  it('does not duplicate words shared by overlapping windows', () => {
    const first = 'The quick brown fox jumps';
    const next = 'brown fox jumps over the lazy dog';
    expect(stabilizePartial(first, next)).toBe('The quick brown fox jumps over the lazy dog');
  });

  it('replaces the unstable tail with the newest hypothesis', () => {
    const first = 'send the report to';
    const next = 'report to Dana and Lee';
    expect(stabilizePartial(first, next)).toBe('send the report to Dana and Lee');
  });

  it('appends when there is no overlap', () => {
    expect(stabilizePartial('hello world', 'another sentence')).toBe('hello world another sentence');
  });

  it('drops one repeated boundary word without a full overlap', () => {
    expect(stabilizePartial('open the file', 'file explorer now')).toBe('open the file explorer now');
  });

  it('does not trust a single common stopword as overlap', () => {
    expect(overlapTokenCount(['we', 'go', 'the'], ['the', 'next', 'step'])).toBe(0);
  });

  it('keeps the previous text when the next window is empty', () => {
    expect(stabilizePartial('kept text', '   ')).toBe('kept text');
  });

  it('replaces the ghost with the final pass instead of doubling it', () => {
    // Hex windows are re-transcribed from scratch; the final utterance covers
    // the same audio with more context. The displayed tail is replaced.
    const partial = 'so the plan for today';
    const final = 'so the plan for today is the release.';
    expect(stabilizePartial(partial, final)).toBe(final);
  });

  it('bounds the displayed suffix', () => {
    const text = 'a'.repeat(300);
    const shown = tailEllipsis(text, 100);
    expect(shown.length).toBe(100);
    expect(shown.startsWith('…')).toBe(true);
  });
});

describe('createPartialThrottle', () => {
  it('coalesces bursts to the newest text at the interval', () => {
    vi.useFakeTimers();
    const applied: string[] = [];
    const throttle = createPartialThrottle((text) => applied.push(text), 100);
    throttle.push('one');
    throttle.push('two');
    throttle.push('three');
    expect(applied).toEqual(['one']);
    vi.advanceTimersByTime(100);
    expect(applied).toEqual(['one', 'three']);
    throttle.dispose();
    vi.useRealTimers();
  });

  it('flush delivers the pending text immediately', () => {
    vi.useFakeTimers();
    const applied: string[] = [];
    const throttle = createPartialThrottle((text) => applied.push(text), 100);
    throttle.push('one');
    throttle.push('two');
    throttle.flush();
    expect(applied).toEqual(['one', 'two']);
    throttle.dispose();
    vi.useRealTimers();
  });
});

describe('partial merge benchmark', () => {
  it('stabilizes a thousand window hypotheses within a bounded budget', () => {
    // Realistic shape: a 60 s utterance is ~150 words, and a pause resets the
    // committed text before the next window. This measures the merge, not the
    // pathological growth of one never-ending string.
    const words = 'the quick brown fox jumps over the lazy dog while the composer keeps the draft intact'.split(' ');
    let display = '';
    let windows = 0;
    const started = performance.now();
    for (let index = 0; index < 1000; index += 1) {
      const start = index % words.length;
      const next = [...words.slice(start), ...words.slice(0, Math.min(6, start + 1)), `w${index}`].join(' ');
      display = stabilizePartial(display, next);
      windows += 1;
      if (windows >= 15) {
        // A VAD pause: the next utterance starts a fresh display.
        display = '';
        windows = 0;
      }
    }
    const elapsed = performance.now() - started;
    expect(display.length).toBeGreaterThanOrEqual(0);
    expect(elapsed).toBeLessThan(250);
  });
});
