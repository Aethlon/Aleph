import { useRef, useState } from 'react';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { DictationPartialEvent } from '../../../lib/api/dictation';

const status = vi.hoisted(() => ({
  engine: 'sherpa-onnx',
  engine_version: '2.0.3',
  model_name: 'Parakeet Unified EN 0.6B',
  quantization: 'int8',
  ready: true,
  runtime_present: true,
  model_present: true,
  setup_supported: true,
  capture_supported: true,
  privacy: 'local' as const,
  install_dir: '/tmp/haru',
  engine_path: '/tmp/haru/sherpa/bin/sherpa-onnx-c-api.dll',
  model_path: '/tmp/haru/parakeet',
  model_download_bytes: 501_350_460,
  reason: null,
  partial_enabled: true,
  ghost_text_enabled: true,
  mic_device: null,
  shortcut: 'Ctrl+Shift+Space',
  legacy_whisper_bytes: 0,
  engine_choice: 'builtin' as const,
  active_engine: 'builtin' as const,
  builtin_ready: true,
  hex_available: false,
  hex_path: null,
  hex_version: null,
  hex_model: 'parakeet_unified_en',
}));

const partialHandler = vi.hoisted(() => ({
  current: null as ((event: DictationPartialEvent) => void) | null,
}));

vi.mock('../../../lib/api/dictation', () => ({
  dictationStatus: vi.fn(),
  dictationAttachPermissions: vi.fn().mockResolvedValue(undefined),
  dictationCancel: vi.fn().mockResolvedValue(undefined),
  dictationSetup: vi.fn(),
  dictationUpdate: vi.fn(),
  dictationRemove: vi.fn(),
  dictationRemoveLegacyWhisper: vi.fn(),
  dictationSaveSettings: vi.fn(),
  dictationHexManage: vi.fn().mockResolvedValue(undefined),
  dictationWarm: vi.fn().mockResolvedValue({ warmed: true, warmup_ms: 1 }),
  dictationTranscribe: vi.fn(),
  dictationPartial: vi.fn(),
  onDictationSetupProgress: vi.fn().mockResolvedValue(() => {}),
  onDictationPartial: vi.fn(async (handler: (event: DictationPartialEvent) => void) => {
    partialHandler.current = handler;
    return () => {};
  }),
}));

import {
  dictationCancel,
  dictationPartial,
  dictationStatus,
  dictationTranscribe,
  dictationWarm,
} from '../../../lib/api/dictation';
import { useDictation } from '../useDictation';

function Harness({ live }: { live?: boolean }) {
  const rootRef = useRef<HTMLDivElement>(null);
  const textareaRef = useRef<HTMLTextAreaElement>(null);
  const [value, setValue] = useState('draft ');
  const dictation = useDictation({
    rootRef,
    textareaRef,
    getValue: () => value,
    setValue,
    live,
  });
  return (
    <div ref={rootRef}>
      <textarea
        ref={textareaRef}
        aria-label="draft"
        value={value}
        onChange={(event) => setValue(event.target.value)}
      />
      <button type="button" onClick={() => dictation.start()}>
        start
      </button>
      <button type="button" onClick={() => dictation.stop()}>
        stop
      </button>
      <button type="button" onClick={() => dictation.cancel()}>
        cancel
      </button>
      <button type="button" onClick={() => dictation.warm()}>
        warm
      </button>
      <button type="button" onClick={() => dictation.manageHex()}>
        manage
      </button>
      <span data-testid="phase">{dictation.phase}</span>
      <span data-testid="engine">{dictation.engineState}</span>
      <span data-testid="unavailable">{dictation.unavailable?.title ?? ''}</span>
      <span data-testid="warming">{dictation.warming ? 'yes' : 'no'}</span>
      <span data-testid="ready">{dictation.status?.ready ? 'yes' : 'no'}</span>
      <span data-testid="error">{dictation.error?.message ?? ''}</span>
      <span data-testid="partial">{dictation.partial}</span>
      <span data-testid="inserted">{dictation.inserted ? 'yes' : 'no'}</span>
    </div>
  );
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason?: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

const EMPTY_PARTIAL: DictationPartialEvent = {
  take: 1,
  seq: 1,
  text: '',
  latency_ms: 0,
  dropped: false,
};

describe('useDictation live pipeline', () => {
  const track = { stop: vi.fn() };
  let scriptNode: {
    connect: ReturnType<typeof vi.fn>;
    disconnect: ReturnType<typeof vi.fn>;
    onaudioprocess: ((event: unknown) => void) | null;
  };
  let fakeContext: Record<string, unknown>;

  const feedSpeech = (seconds: number) => {
    const frame = new Float32Array(4096);
    for (let index = 0; index < frame.length; index += 1) {
      frame[index] = Math.sin(index * 0.12) * 0.3;
    }
    const calls = Math.ceil((seconds * 48_000) / 4096);
    for (let call = 0; call < calls; call += 1) {
      scriptNode.onaudioprocess?.({ inputBuffer: { getChannelData: () => frame } });
    }
  };

  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(dictationPartial).mockReset();
    vi.mocked(dictationTranscribe).mockReset();
    vi.mocked(dictationWarm).mockResolvedValue({ warmed: true, warmup_ms: 1 });
    partialHandler.current = null;
    track.stop.mockClear();
    scriptNode = {
      connect: vi.fn(),
      disconnect: vi.fn(),
      onaudioprocess: null,
    };
    const sourceNode = { connect: vi.fn(), disconnect: vi.fn() };
    fakeContext = {
      audioWorklet: { addModule: vi.fn().mockRejectedValue(new Error('blocked by CSP')) },
      createScriptProcessor: vi.fn(() => scriptNode),
      createMediaStreamSource: vi.fn(() => sourceNode),
      createAnalyser: vi.fn(() => ({
        fftSize: 1024,
        connect: vi.fn(),
        disconnect: vi.fn(),
        getByteTimeDomainData: vi.fn(),
      })),
      createGain: vi.fn(() => ({
        gain: { value: 1 },
        connect: vi.fn(),
        disconnect: vi.fn(),
      })),
      close: vi.fn().mockResolvedValue(undefined),
      resume: vi.fn().mockResolvedValue(undefined),
      destination: {},
      sampleRate: 48_000,
    };
    Object.defineProperty(window, 'AudioContext', {
      configurable: true,
      value: function FakeAudioContext() {
        return fakeContext;
      },
    });
    Object.defineProperty(window, 'requestAnimationFrame', {
      configurable: true,
      value: vi.fn(() => 1),
    });
    Object.defineProperty(window, 'cancelAnimationFrame', {
      configurable: true,
      value: vi.fn(),
    });
    Object.defineProperty(navigator, 'mediaDevices', {
      configurable: true,
      value: {
        getUserMedia: vi.fn().mockResolvedValue({ getTracks: () => [track] }),
      },
    });
    vi.mocked(dictationStatus).mockResolvedValue(status);
  });

  it('keeps one inference in flight and drops stale windows', async () => {
    const first = deferred<DictationPartialEvent>();
    const second = deferred<DictationPartialEvent>();
    vi.mocked(dictationPartial)
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(second.promise);

    render(<Harness />);
    await waitFor(() => expect(screen.getByTestId('ready')).toHaveTextContent('yes'));
    fireEvent.click(screen.getByText('start'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('listening'));

    feedSpeech(2.2);
    expect(dictationPartial).toHaveBeenCalledTimes(1);
    const firstSeq = vi.mocked(dictationPartial).mock.calls[0][1];

    // Two more windows arrive while the first is still decoding: only the
    // newest is kept, never a queue.
    feedSpeech(1.8);
    feedSpeech(1.8);
    expect(dictationPartial).toHaveBeenCalledTimes(1);

    first.resolve(EMPTY_PARTIAL);
    await waitFor(() => expect(dictationPartial).toHaveBeenCalledTimes(2));
    const secondSeq = vi.mocked(dictationPartial).mock.calls[1][1];
    expect(secondSeq).toBe(firstSeq + 2);
    second.resolve(EMPTY_PARTIAL);
    fireEvent.click(screen.getByText('cancel'));
  });

  it('shows stabilized partials, then replaces them with one final insert', async () => {
    vi.mocked(dictationPartial).mockResolvedValue(EMPTY_PARTIAL);
    vi.mocked(dictationTranscribe).mockResolvedValue({
      text: 'final words',
      duration_ms: 2000,
      no_speech: false,
      engine: 'sherpa-onnx',
      latency_ms: 300,
    });

    render(<Harness />);
    await waitFor(() => expect(screen.getByTestId('ready')).toHaveTextContent('yes'));
    fireEvent.click(screen.getByText('start'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('listening'));

    partialHandler.current?.({ take: 1, seq: 1, text: 'ghost words', latency_ms: 180, dropped: false });
    await waitFor(() => expect(screen.getByTestId('partial')).toHaveTextContent('ghost words'));

    feedSpeech(1.5);
    const active = screen.getByLabelText('draft') as HTMLTextAreaElement;
    active.setSelectionRange(active.value.length, active.value.length);
    fireEvent.click(screen.getByText('stop'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('idle'));
    expect(dictationTranscribe).toHaveBeenCalledTimes(1);
    const field = screen.getByLabelText('draft') as HTMLTextAreaElement;
    expect(field.value).toBe('draft final words');
    expect(field.value).not.toContain('ghost');
    expect(screen.getByTestId('partial')).toHaveTextContent('');
    expect(screen.getByTestId('inserted')).toHaveTextContent('yes');
  });

  it('ignores partials during IME composition', async () => {
    vi.mocked(dictationPartial).mockResolvedValue(EMPTY_PARTIAL);
    render(<Harness />);
    await waitFor(() => expect(screen.getByTestId('ready')).toHaveTextContent('yes'));
    fireEvent.click(screen.getByText('start'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('listening'));

    const field = screen.getByLabelText('draft');
    fireEvent.compositionStart(field);
    partialHandler.current?.({ take: 1, seq: 1, text: 'composing text', latency_ms: 100, dropped: false });
    await new Promise((resolve) => setTimeout(resolve, 150));
    expect(screen.getByTestId('partial').textContent).toBe('');

    fireEvent.compositionEnd(field);
    partialHandler.current?.({ take: 1, seq: 2, text: 'after compose', latency_ms: 100, dropped: false });
    await waitFor(() => expect(screen.getByTestId('partial')).toHaveTextContent('after compose'));
    fireEvent.click(screen.getByText('cancel'));
  });

  it('cancel discards partials, stops the mic and leaves the draft alone', async () => {
    const pending = deferred<DictationPartialEvent>();
    vi.mocked(dictationPartial).mockReturnValue(pending.promise);

    render(<Harness />);
    await waitFor(() => expect(screen.getByTestId('ready')).toHaveTextContent('yes'));
    fireEvent.click(screen.getByText('start'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('listening'));
    partialHandler.current?.({ take: 1, seq: 1, text: 'never inserted', latency_ms: 100, dropped: false });
    feedSpeech(2.2);

    fireEvent.click(screen.getByText('cancel'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('idle'));
    expect(dictationCancel).toHaveBeenCalled();
    expect(track.stop).toHaveBeenCalled();
    expect(dictationTranscribe).not.toHaveBeenCalled();
    expect((screen.getByLabelText('draft') as HTMLTextAreaElement).value).toBe('draft ');
    expect(screen.getByTestId('partial').textContent).toBe('');
  });

  it('keeps the single-shot path when live mode is off', async () => {
    vi.mocked(dictationTranscribe).mockResolvedValue({
      text: 'single shot',
      duration_ms: 1200,
      no_speech: false,
      engine: 'sherpa-onnx',
      latency_ms: 200,
    });

    render(<Harness live={false} />);
    await waitFor(() => expect(screen.getByTestId('ready')).toHaveTextContent('yes'));
    fireEvent.click(screen.getByText('start'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('listening'));
    feedSpeech(1.2);
    expect(dictationPartial).not.toHaveBeenCalled();

    const active = screen.getByLabelText('draft') as HTMLTextAreaElement;
    active.setSelectionRange(active.value.length, active.value.length);
    fireEvent.click(screen.getByText('stop'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('idle'));
    expect(dictationTranscribe).toHaveBeenCalledTimes(1);
    expect((screen.getByLabelText('draft') as HTMLTextAreaElement).value).toBe('draft single shot');
  });

  it('falls back to bounded ScriptProcessor capture when the worklet is rejected and cleans up', async () => {
    render(<Harness />);
    await waitFor(() => expect(screen.getByTestId('ready')).toHaveTextContent('yes'));
    fireEvent.click(screen.getByText('start'));

    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('listening'));
    expect(fakeContext.createScriptProcessor).toHaveBeenCalledWith(4096, 1, 1);
    expect(screen.getByTestId('error').textContent).toBe('');

    fireEvent.click(screen.getByText('cancel'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('idle'));
    expect(track.stop).toHaveBeenCalled();
    expect(fakeContext.close).toHaveBeenCalled();
    expect(scriptNode.disconnect).toHaveBeenCalled();
  });

  it('switches a running worklet to ScriptProcessor and disconnects the failed node', async () => {
    const workletNode = {
      port: { onmessage: null as ((event: MessageEvent<Float32Array>) => void) | null },
      connect: vi.fn(),
      disconnect: vi.fn(),
      onprocessorerror: null as (() => void) | null,
    };
    Object.defineProperty(globalThis, 'AudioWorkletNode', {
      configurable: true,
      value: function FakeAudioWorkletNode() {
        return workletNode;
      },
    });
    (fakeContext.audioWorklet as { addModule: ReturnType<typeof vi.fn> }).addModule.mockResolvedValue(undefined);

    render(<Harness />);
    await waitFor(() => expect(screen.getByTestId('ready')).toHaveTextContent('yes'));
    fireEvent.click(screen.getByText('start'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('listening'));
    expect(fakeContext.createScriptProcessor).not.toHaveBeenCalled();

    workletNode.onprocessorerror?.();
    expect(fakeContext.createScriptProcessor).toHaveBeenCalledWith(4096, 1, 1);
    expect(workletNode.disconnect).toHaveBeenCalled();

    fireEvent.click(screen.getByText('cancel'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('idle'));
    expect(track.stop).toHaveBeenCalled();
    expect(scriptNode.disconnect).toHaveBeenCalled();
  });

  it('shows a human capture error and releases the microphone when both paths fail', async () => {
    (fakeContext.createScriptProcessor as ReturnType<typeof vi.fn>).mockImplementation(() => {
      throw new Error('Failed to load worklet module script: blob:http://private.invalid/abc');
    });

    render(<Harness />);
    await waitFor(() => expect(screen.getByTestId('ready')).toHaveTextContent('yes'));
    fireEvent.click(screen.getByText('start'));

    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('error'));
    expect(screen.getByTestId('error').textContent).toBe(
      'Audio capture could not start. Check your microphone and try again.',
    );
    expect(screen.getByTestId('error').textContent).not.toContain('blob:');
    expect(track.stop).toHaveBeenCalled();
    expect(fakeContext.close).toHaveBeenCalled();
  });

  it('reports Hex not found instead of listening', async () => {
    vi.mocked(dictationStatus).mockResolvedValue({
      ...status,
      ready: false,
      reason: 'hex_missing',
      engine_choice: 'hex',
      active_engine: 'hex',
      hex_available: false,
      builtin_ready: true,
    });
    render(<Harness />);
    await waitFor(() => expect(screen.getByTestId('engine')).toHaveTextContent('unavailable'));
    expect(screen.getByTestId('unavailable')).toHaveTextContent('Hex not found');

    fireEvent.click(screen.getByText('start'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('error'));
    expect(screen.getByTestId('error')).toHaveTextContent('Hex not found');
    expect(navigator.mediaDevices.getUserMedia).not.toHaveBeenCalled();
  });

  it('bounds a start that never gets a microphone', async () => {
    render(<Harness />);
    await waitFor(() => expect(screen.getByTestId('ready')).toHaveTextContent('yes'));
    // Only the timers the start bound uses: the capture mocks own rAF.
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
    try {
      (navigator.mediaDevices.getUserMedia as unknown as ReturnType<typeof vi.fn>).mockReturnValue(
        new Promise(() => {}),
      );
      fireEvent.click(screen.getByText('start'));
      await act(async () => {
        await vi.advanceTimersByTimeAsync(20_000);
      });
      await act(async () => {
        await Promise.resolve();
      });
      expect(screen.getByTestId('phase')).toHaveTextContent('error');
      expect(screen.getByTestId('error')).toHaveTextContent(/microphone did not start/i);
    } finally {
      vi.useRealTimers();
    }
  });

  it('wakes Hex, shows its partial, and commits one final insert', async () => {
    vi.mocked(dictationStatus).mockResolvedValue({
      ...status,
      engine: 'hex',
      engine_choice: 'hex',
      active_engine: 'hex',
      hex_available: true,
      hex_path: 'C:/hex/hex.com',
      hex_version: '3.8.1',
      reason: null,
      ready: true,
      builtin_ready: false,
    });
    vi.mocked(dictationWarm).mockResolvedValue({ warmed: true, warmup_ms: 12 });
    vi.mocked(dictationPartial).mockResolvedValue(EMPTY_PARTIAL);
    vi.mocked(dictationTranscribe).mockResolvedValue({
      text: 'hex final',
      duration_ms: 1800,
      no_speech: false,
      engine: 'hex',
      latency_ms: 240,
    });

    render(<Harness />);
    await waitFor(() => expect(screen.getByTestId('ready')).toHaveTextContent('yes'));
    fireEvent.click(screen.getByText('start'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('listening'));
    expect(dictationWarm).toHaveBeenCalled();

    partialHandler.current?.({ take: 1, seq: 1, text: 'hex partial', latency_ms: 90, dropped: false });
    await waitFor(() => expect(screen.getByTestId('partial')).toHaveTextContent('hex partial'));

    feedSpeech(1.5);
    const active = screen.getByLabelText('draft') as HTMLTextAreaElement;
    active.setSelectionRange(active.value.length, active.value.length);
    fireEvent.click(screen.getByText('stop'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('idle'));
    expect(dictationTranscribe).toHaveBeenCalledTimes(1);
    expect((screen.getByLabelText('draft') as HTMLTextAreaElement).value).toBe('draft hex final');
  });

  it('shows a warming state while Hex wakes', async () => {
    const warm = deferred<{ warmed: boolean; warmup_ms: number }>();
    vi.mocked(dictationWarm).mockReturnValue(warm.promise);
    render(<Harness />);
    await waitFor(() => expect(screen.getByTestId('ready')).toHaveTextContent('yes'));
    fireEvent.click(screen.getByText('warm'));
    await waitFor(() => expect(screen.getByTestId('warming')).toHaveTextContent('yes'));
    warm.resolve({ warmed: true, warmup_ms: 5 });
    await waitFor(() => expect(screen.getByTestId('warming')).toHaveTextContent('no'));
  });

  it('clears the ghost as soon as stop begins, before the final pass resolves', async () => {
    const final = deferred<{
      text: string;
      duration_ms: number;
      no_speech: boolean;
      engine: string;
      latency_ms: number;
    }>();
    vi.mocked(dictationPartial).mockResolvedValue(EMPTY_PARTIAL);
    vi.mocked(dictationTranscribe).mockReturnValue(final.promise);

    render(<Harness />);
    await waitFor(() => expect(screen.getByTestId('ready')).toHaveTextContent('yes'));
    fireEvent.click(screen.getByText('start'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('listening'));
    partialHandler.current?.({ take: 1, seq: 1, text: 'open guess', latency_ms: 100, dropped: false });
    await waitFor(() => expect(screen.getByTestId('partial')).toHaveTextContent('open guess'));
    feedSpeech(1.5);

    const field = screen.getByLabelText('draft') as HTMLTextAreaElement;
    field.setSelectionRange(field.value.length, field.value.length);
    fireEvent.click(screen.getByText('stop'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('transcribing'));
    expect(screen.getByTestId('partial').textContent).toBe('');

    final.resolve({
      text: 'settled final',
      duration_ms: 1500,
      no_speech: false,
      engine: 'hex',
      latency_ms: 200,
    });
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('idle'));
    expect((screen.getByLabelText('draft') as HTMLTextAreaElement).value).toBe('draft settled final');
  });

  it('shows a short engine reason and recovers on retry', async () => {
    vi.mocked(dictationTranscribe)
      .mockRejectedValueOnce(new Error('The Hex voice engine did not answer in time. Try again.'))
      .mockResolvedValueOnce({
        text: 'second try',
        duration_ms: 1400,
        no_speech: false,
        engine: 'hex',
        latency_ms: 180,
      });

    render(<Harness />);
    await waitFor(() => expect(screen.getByTestId('ready')).toHaveTextContent('yes'));
    fireEvent.click(screen.getByText('start'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('listening'));
    feedSpeech(1.2);
    fireEvent.click(screen.getByText('stop'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('error'));
    expect(screen.getByTestId('error')).toHaveTextContent('The Hex voice engine did not answer in time.');

    fireEvent.click(screen.getByText('start'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('listening'));
    feedSpeech(1.2);
    const active = screen.getByLabelText('draft') as HTMLTextAreaElement;
    active.setSelectionRange(active.value.length, active.value.length);
    fireEvent.click(screen.getByText('stop'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('idle'));
    expect((screen.getByLabelText('draft') as HTMLTextAreaElement).value).toBe('draft second try');
  });

  it('cancels with Escape and clears the ghost', async () => {
    vi.mocked(dictationPartial).mockResolvedValue(EMPTY_PARTIAL);
    render(<Harness />);
    await waitFor(() => expect(screen.getByTestId('ready')).toHaveTextContent('yes'));
    fireEvent.click(screen.getByText('start'));
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('listening'));
    partialHandler.current?.({ take: 1, seq: 1, text: 'discard me', latency_ms: 80, dropped: false });
    await waitFor(() => expect(screen.getByTestId('partial')).toHaveTextContent('discard me'));

    fireEvent.keyDown(document, { key: 'Escape' });
    await waitFor(() => expect(screen.getByTestId('phase')).toHaveTextContent('idle'));
    expect(screen.getByTestId('partial').textContent).toBe('');
    expect(dictationTranscribe).not.toHaveBeenCalled();
    expect((screen.getByLabelText('draft') as HTMLTextAreaElement).value).toBe('draft ');
  });
});
