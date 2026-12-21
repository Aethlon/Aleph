import { useCallback, useEffect, useMemo, useRef, useState, type RefObject } from 'react';
import {
  dictationAttachPermissions,
  dictationCancel,
  dictationHexManage,
  dictationPartial,
  dictationRemove,
  dictationRemoveLegacyWhisper,
  dictationSaveSettings,
  dictationSetup,
  dictationStatus,
  dictationTranscribe,
  dictationUpdate,
  dictationWarm,
  onDictationPartial,
  onDictationSetupProgress,
  type DictationSettings,
  type DictationSetupProgress,
  type DictationStatus,
  type DictationTranscript,
} from '../../lib/api/dictation';
import {
  DICTATION_MAX_MS,
  DICTATION_MIN_MS,
  DICTATION_SAMPLE_RATE,
  bytesToBase64,
  canUseDictationShortcut,
  cleanTranscript,
  concatFrames,
  dictationUnavailableReason,
  downsampleMono,
  insertAtSelection,
  matchesDictationBinding,
  pcm16FromFloat,
  shortDictationError,
  withTimeout,
  type DictationEngineState,
  type DictationUnavailableInfo,
} from './dictationCore';
import {
  StreamResampler,
  WindowSegmenter,
  createPartialThrottle,
  stabilizePartial,
  type LiveWindow,
} from './dictationLive';

export type DictationPhase = 'idle' | 'listening' | 'transcribing' | 'error';

export type DictationErrorKind =
  | 'setup'
  | 'permission'
  | 'no-microphone'
  | 'microphone-busy'
  | 'no-speech'
  | 'timeout'
  | 'busy'
  | 'engine'
  | 'failed';

export interface DictationError {
  kind: DictationErrorKind;
  message: string;
}

export interface UseDictationOptions {
  rootRef: RefObject<HTMLElement | null>;
  textareaRef: RefObject<HTMLTextAreaElement | null>;
  getValue: () => string;
  setValue: (value: string) => void;
  /** Called after insertion so the host can resize/persist the composer. */
  onInserted?: () => void;
  disabled?: boolean;
  /** false keeps the pre-live single-shot path (tests / older hosts). */
  live?: boolean;
}

export interface UseDictationResult {
  phase: DictationPhase;
  /** Explicit engine state for the mic affordance and the status bar. */
  engineState: DictationEngineState;
  /** Why voice input is unavailable (null when it is ready). */
  unavailable: DictationUnavailableInfo | null;
  error: DictationError | null;
  status: DictationStatus | null;
  statusLoading: boolean;
  setupProgress: DictationSetupProgress | null;
  setupBusy: boolean;
  level: number;
  elapsedMs: number;
  /** True for a short, quiet "inserted" confirmation after a transcript. */
  inserted: boolean;
  /** Stabilized live transcript, empty unless listening with partials on. */
  partial: string;
  /** A warmup is in flight: show "Waking voice…" quietly. */
  warming: boolean;
  /** True while a take is listening or transcribing. */
  active: boolean;
  /** The voice settings popover, shared by the mic button and the status bar. */
  settingsOpen: boolean;
  shortcutLabel: string;
  toggle: () => void;
  start: () => void;
  stop: () => void;
  cancel: () => void;
  clearError: () => void;
  setup: () => void;
  update: () => void;
  remove: () => void;
  removeLegacyWhisper: () => void;
  manageHex: () => void;
  saveSettings: (patch: Partial<DictationSettings>) => Promise<DictationSettings | null>;
  warm: () => void;
  refreshStatus: () => void;
  openSettings: () => void;
  closeSettings: () => void;
}

const WORKLET_PROCESSOR = 'haru-dictation-capture';
// Same-origin public asset, copied by Vite. A blob:/data: module is rejected
// by the packaged Tauri CSP (`script-src 'self'`), and a src/ asset is small
// enough that Vite would inline it as a data URL. Keep this in public/.
const WORKLET_BASE = import.meta.env.BASE_URL || '/';
const WORKLET_URL = `${WORKLET_BASE.endsWith('/') ? WORKLET_BASE : `${WORKLET_BASE}/`}dictation-capture.worklet.js`;
const WORKLET_LOAD_TIMEOUT_MS = 3_000;
/** The ghost preview is decorative; ~10 fps is plenty and keeps React calm. */
const PARTIAL_THROTTLE_MS = 100;
/** A start that never gets a live capture is cancelled instead of listening forever. */
const START_TIMEOUT_MS = 20_000;
/** Stop claiming "Waking voice…" after this; the single-flight warm continues. */
const WARM_VISIBLE_TIMEOUT_MS = 30_000;
/** One partial window is bounded (the backend requests are bounded too). */
const PARTIAL_TIMEOUT_MS = 35_000;
/** The final pass is bounded below the backend's own 120 s engine timeout. */
const FINAL_TIMEOUT_MS = 125_000;

interface Capture {
  stream: MediaStream;
  context: AudioContext;
  source: MediaStreamAudioSourceNode;
  analyser: AnalyserNode;
  worklet: AudioWorkletNode | null;
  script: ScriptProcessorNode | null;
  mute: GainNode;
  frames: Float32Array[];
  sampleRate: number;
  timerId: number;
  maxTimerId: number;
  rafId: number;
  levelTick: number;
}

function errorForCapture(error: unknown): DictationError {
  const name = error instanceof DOMException ? error.name : '';
  if (name === 'NotAllowedError' || name === 'SecurityError') {
    return {
      kind: 'permission',
      message: 'Microphone permission was denied. Allow it in your system privacy settings, then try again.',
    };
  }
  if (name === 'NotFoundError' || name === 'DevicesNotFoundError') {
    return { kind: 'no-microphone', message: 'No microphone was found on this device.' };
  }
  if (name === 'NotReadableError' || name === 'TrackStartError') {
    return { kind: 'microphone-busy', message: 'The microphone is busy in another app. Close it or choose another input.' };
  }
  // Never surface a worklet/blob URL or other internal detail in the composer.
  return {
    kind: 'failed',
    message: 'Audio capture could not start. Check your microphone and try again.',
  };
}

function errorForTranscription(error: unknown): DictationError {
  const detail =
    error instanceof Error ? error.message : typeof error === 'string' ? error : 'The local transcribe step failed.';
  const message = shortDictationError(detail);
  const lower = message.toLowerCase();
  const kind: DictationErrorKind =
    lower.includes('already transcribing') || lower.includes('busy')
      ? 'busy'
      : lower.includes('did not answer') || lower.includes('timed out') || lower.includes('timeout')
        ? 'timeout'
        : lower.includes('hex') || lower.includes('voice engine')
          ? 'engine'
          : 'failed';
  return { kind, message };
}

export function useDictation(options: UseDictationOptions): UseDictationResult {
  const { rootRef, textareaRef, getValue, setValue, onInserted, disabled = false, live = true } = options;
  const [phase, setPhaseState] = useState<DictationPhase>('idle');
  const [error, setErrorState] = useState<DictationError | null>(null);
  const [status, setStatusState] = useState<DictationStatus | null>(null);
  const [statusLoading, setStatusLoading] = useState(true);
  const [setupProgress, setSetupProgress] = useState<DictationSetupProgress | null>(null);
  const [setupBusy, setSetupBusy] = useState(false);
  const [inserted, setInsertedState] = useState(false);
  const [level, setLevelState] = useState(0);
  const [elapsedMs, setElapsedMs] = useState(0);
  const [partial, setPartialState] = useState('');
  const [warming, setWarming] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);

  const phaseRef = useRef<DictationPhase>('idle');
  const statusRef = useRef<DictationStatus | null>(null);
  const captureRef = useRef<Capture | null>(null);
  const runIdRef = useRef(0);
  const mountedRef = useRef(true);
  const disabledRef = useRef(disabled);
  const liveOptionRef = useRef(live);
  const setupBusyRef = useRef(false);
  const stoppingRef = useRef(false);
  const insertedTimerRef = useRef<number | null>(null);
  const startTimerRef = useRef<number | null>(null);
  const settingsOpenRef = useRef(false);
  /** Media acquired by a start that has not become a Capture yet. */
  const pendingMediaRef = useRef<{ stream: MediaStream | null; context: AudioContext | null }>({
    stream: null,
    context: null,
  });
  const stopRef = useRef<() => void>(() => {});
  const toggleRef = useRef<() => void>(() => {});
  const insertRef = useRef<(text: string) => void>(() => {});
  const warmPromiseRef = useRef<Promise<void> | null>(null);
  const warmedRef = useRef(false);

  // Live pipeline. Only one inference is ever in flight; a newer window
  // replaces the pending one instead of queueing.
  const liveRef = useRef(false);
  const resamplerRef = useRef<StreamResampler | null>(null);
  const segmenterRef = useRef<WindowSegmenter | null>(null);
  const partialRef = useRef('');
  const lastPartialSeqRef = useRef(0);
  const pendingWindowRef = useRef<LiveWindow | null>(null);
  const partialInFlightRef = useRef<Promise<void> | null>(null);
  const partialThrottleRef = useRef<ReturnType<typeof createPartialThrottle> | null>(null);
  const composingRef = useRef(false);

  useEffect(() => {
    disabledRef.current = disabled;
  }, [disabled]);

  useEffect(() => {
    liveOptionRef.current = live;
  }, [live]);

  useEffect(() => {
    settingsOpenRef.current = settingsOpen;
  }, [settingsOpen]);

  const setPhase = useCallback((next: DictationPhase) => {
    phaseRef.current = next;
    if (mountedRef.current) setPhaseState(next);
  }, []);

  const setError = useCallback((next: DictationError | null) => {
    if (mountedRef.current) setErrorState(next);
  }, []);

  const applyStatus = useCallback((next: DictationStatus | null) => {
    statusRef.current = next;
    if (mountedRef.current) setStatusState(next);
  }, []);

  const refreshStatus = useCallback(() => {
    setStatusLoading(true);
    void dictationStatus()
      .then((next) => {
        if (!mountedRef.current) return;
        applyStatus(next);
      })
      .catch(() => {
        // A webview without the backend still renders the button; starting is
        // what surfaces the honest "not available" state.
      })
      .finally(() => {
        if (mountedRef.current) setStatusLoading(false);
      });
  }, [applyStatus]);

  useEffect(() => {
    refreshStatus();
  }, [refreshStatus]);

  useEffect(() => {
    let alive = true;
    let unlisten: (() => void) | undefined;
    void onDictationSetupProgress((progress) => {
      if (alive) setSetupProgress(progress);
    })
      .then((fn) => {
        if (alive) unlisten = fn;
        else fn();
      })
      .catch(() => {
        // Progress is a nicety; the setup promise is authoritative.
      });
    return () => {
      alive = false;
      unlisten?.();
    };
  }, []);

  // Partial events are scoped to the take that produced them and to the
  // listening phase, so a late event can never leak into the next take.
  useEffect(() => {
    let alive = true;
    let unlisten: (() => void) | undefined;
    void onDictationPartial((event) => {
      if (!alive) return;
      if (event.take !== runIdRef.current) return;
      if (phaseRef.current !== 'listening') return;
      if (composingRef.current) return;
      if (event.dropped || !event.text) return;
      if (event.seq <= lastPartialSeqRef.current) return;
      lastPartialSeqRef.current = event.seq;
      const merged = stabilizePartial(partialRef.current, event.text);
      partialRef.current = merged;
      partialThrottleRef.current?.push(merged);
    })
      .then((fn) => {
        if (alive) unlisten = fn;
        else fn();
      })
      .catch(() => {
        // No event transport (daemon test shim): windows still resolve and the
        // invoke result path in the backend remains authoritative.
      });
    return () => {
      alive = false;
      unlisten?.();
    };
  }, []);

  // IME composition: never update the ghost while the user is composing.
  useEffect(() => {
    const field = textareaRef.current;
    if (!field) return;
    const onStart = () => {
      composingRef.current = true;
    };
    const onEnd = () => {
      composingRef.current = false;
    };
    field.addEventListener('compositionstart', onStart);
    field.addEventListener('compositionend', onEnd);
    return () => {
      field.removeEventListener('compositionstart', onStart);
      field.removeEventListener('compositionend', onEnd);
    };
  }, [textareaRef]);

  const teardownCapture = useCallback(async (): Promise<Capture | null> => {
    if (startTimerRef.current !== null) {
      window.clearTimeout(startTimerRef.current);
      startTimerRef.current = null;
    }
    // A start cancelled before its capture existed still owns a stream and an
    // AudioContext; release them or a timed-out start leaks the microphone.
    const pending = pendingMediaRef.current;
    if (pending.stream || pending.context) {
      pendingMediaRef.current = { stream: null, context: null };
      for (const track of pending.stream?.getTracks() ?? []) track.stop();
      if (pending.context) {
        try {
          await pending.context.close();
        } catch {
          // Already closed.
        }
      }
    }
    const capture = captureRef.current;
    if (!capture) return null;
    captureRef.current = null;
    window.clearInterval(capture.timerId);
    window.clearTimeout(capture.maxTimerId);
    window.cancelAnimationFrame(capture.rafId);
    try {
      if (capture.worklet) {
        capture.worklet.port.onmessage = null;
        capture.worklet.disconnect();
      }
      capture.script?.disconnect();
      capture.source.disconnect();
      capture.analyser.disconnect();
      capture.mute.disconnect();
    } catch {
      // A node may already be disconnected by context.close().
    }
    for (const track of capture.stream.getTracks()) track.stop();
    for (const frame of capture.frames) frame.fill(0);
    capture.frames.length = 0;
    try {
      await capture.context.close();
    } catch {
      // Closing an already-closed context is harmless.
    }
    if (mountedRef.current) setLevelState(0);
    return capture;
  }, []);

  const insertText = useCallback(
    (text: string) => {
      const field = textareaRef.current;
      const value = getValue();
      const start = field?.selectionStart ?? value.length;
      const end = field?.selectionEnd ?? start;
      const result = insertAtSelection(value, start, end, text);
      if (result.value === value) return;
      setValue(result.value);
      window.requestAnimationFrame(() => {
        const latest = textareaRef.current;
        if (!latest) return;
        // Never steal focus or scroll the page. The caret is only moved when
        // the composer already owns focus, which is the normal path.
        if (document.activeElement === latest) {
          latest.setSelectionRange(result.caret, result.caret);
        }
        onInserted?.();
      });
      if (insertedTimerRef.current !== null) {
        window.clearTimeout(insertedTimerRef.current);
      }
      if (mountedRef.current) setInsertedState(true);
      insertedTimerRef.current = window.setTimeout(() => {
        insertedTimerRef.current = null;
        if (mountedRef.current) setInsertedState(false);
      }, 1500);
    },
    [getValue, onInserted, setValue, textareaRef],
  );

  useEffect(() => {
    insertRef.current = insertText;
  }, [insertText]);

  const clearPartial = useCallback(() => {
    partialThrottleRef.current?.dispose();
    partialThrottleRef.current = null;
    pendingWindowRef.current = null;
    partialRef.current = '';
    lastPartialSeqRef.current = 0;
    if (mountedRef.current) setPartialState('');
  }, []);

  const cancel = useCallback(async () => {
    runIdRef.current += 1;
    if (insertedTimerRef.current !== null) {
      window.clearTimeout(insertedTimerRef.current);
      insertedTimerRef.current = null;
    }
    if (mountedRef.current) setInsertedState(false);
    clearPartial();
    if (phaseRef.current === 'transcribing' || partialInFlightRef.current) {
      void dictationCancel().catch(() => {
        // The engine is already idle; the ignored result is the real cancel.
      });
    }
    partialInFlightRef.current = null;
    await teardownCapture();
    if (!mountedRef.current) return;
    setPhase('idle');
    setError(null);
    setElapsedMs(0);
  }, [clearPartial, setError, setPhase, teardownCapture]);

  const dispatchWindow = useCallback(
    async (window: LiveWindow) => {
      const take = runIdRef.current;
      const pcm = pcm16FromFloat(window.samples);
      const payload = bytesToBase64(new Uint8Array(pcm.buffer, pcm.byteOffset, pcm.byteLength));
      pcm.fill(0);
      const request: Promise<void> = dictationPartial(payload, window.seq, take, DICTATION_SAMPLE_RATE)
        .then(() => {})
        .catch(() => {
          // A failed window must not break the recording; the final pass is
          // still authoritative.
        });
      // Bounded: a wedged engine must not freeze the live pipeline forever.
      const promise: Promise<void> = withTimeout(request, PARTIAL_TIMEOUT_MS, undefined).finally(() => {
          if (partialInFlightRef.current !== promise) return;
          partialInFlightRef.current = null;
          const pending = pendingWindowRef.current;
          pendingWindowRef.current = null;
          if (
            pending &&
            runIdRef.current === take &&
            phaseRef.current === 'listening' &&
            liveRef.current
          ) {
            void dispatchWindow(pending);
          }
        });
      partialInFlightRef.current = promise;
      await promise;
    },
    [],
  );

  const queueWindow = useCallback(
    (window: LiveWindow) => {
      if (!liveRef.current || phaseRef.current !== 'listening') return;
      if (partialInFlightRef.current) {
        // Stale window: keep only the newest one.
        pendingWindowRef.current = window;
        return;
      }
      void dispatchWindow(window);
    },
    [dispatchWindow],
  );

  const settleLive = useCallback(async () => {
    pendingWindowRef.current = null;
    const inFlight = partialInFlightRef.current;
    if (!inFlight) return;
    try {
      await dictationCancel();
    } catch {
      // Already finished.
    }
    await inFlight.catch(() => {});
  }, []);

  const warm = useCallback(() => {
    if (!statusRef.current?.ready || warmedRef.current || warmPromiseRef.current) return;
    if (mountedRef.current) setWarming(true);
    // The Rust side bounds every step (10 s startup, 180 s prepare, 60 s lock
    // wait). The UI stops claiming "Waking voice…" sooner and lets the
    // single-flight request finish quietly in the background.
    let hideTimer: number | null = window.setTimeout(() => {
      hideTimer = null;
      if (mountedRef.current) setWarming(false);
    }, WARM_VISIBLE_TIMEOUT_MS);
    const promise = dictationWarm()
      .then((result) => {
        if (result.warmed) warmedRef.current = true;
      })
      .catch(() => {
        // Warmup is an optimization; starting dictation surfaces real errors.
      })
      .finally(() => {
        if (hideTimer !== null) window.clearTimeout(hideTimer);
        warmPromiseRef.current = null;
        if (mountedRef.current) setWarming(false);
      });
    warmPromiseRef.current = promise;
  }, []);

  const start = useCallback(async () => {
    if (disabledRef.current) return;
    if (phaseRef.current === 'listening' || phaseRef.current === 'transcribing') return;
    if (!statusRef.current?.ready) {
      const current = statusRef.current;
      const info = current
        ? dictationUnavailableReason({
            reason: current.reason,
            captureSupported: current.capture_supported,
            setupSupported: current.setup_supported,
            hexAvailable: current.hex_available,
            activeEngine: current.active_engine,
          })
        : null;
      setError({
        kind: 'setup',
        message: info
          ? `${info.title}. ${info.detail}`
          : 'Voice input is not ready on this device. Open voice settings to check the engine.',
      });
      setPhase('error');
      // The status may be stale (Hex installed a moment ago): re-check quietly.
      refreshStatus();
      return;
    }
    if (!navigator.mediaDevices?.getUserMedia) {
      setError({ kind: 'no-microphone', message: 'This webview does not expose microphone capture.' });
      setPhase('error');
      return;
    }

    warm();
    setError(null);
    setInsertedState(false);
    setElapsedMs(0);
    setLevelState(0);
    setPartialState('');
    partialRef.current = '';
    lastPartialSeqRef.current = 0;
    pendingWindowRef.current = null;
    partialThrottleRef.current = createPartialThrottle((text) => {
      if (mountedRef.current) setPartialState(text);
    }, PARTIAL_THROTTLE_MS);
    setPhase('listening');
    setSettingsOpen(false);
    const runId = ++runIdRef.current;
    // Reset the live graph for this take before any worklet frame can arrive.
    liveRef.current = liveOptionRef.current && (statusRef.current?.partial_enabled ?? true);
    resamplerRef.current = null;
    segmenterRef.current = liveRef.current ? new WindowSegmenter() : null;

    // Bounded start: a permission prompt or capture graph that never settles
    // must not leave the UI "listening" forever. Cancelling invalidates the
    // take, so a late getUserMedia result is stopped instead of published.
    if (startTimerRef.current !== null) window.clearTimeout(startTimerRef.current);
    startTimerRef.current = window.setTimeout(() => {
      startTimerRef.current = null;
      if (runId !== runIdRef.current || captureRef.current || !mountedRef.current) return;
      runIdRef.current += 1;
      void teardownCapture();
      if (!mountedRef.current) return;
      setError({
        kind: 'timeout',
        message: 'The microphone did not start in time. Check permission, then try again.',
      });
      setPhase('error');
    }, START_TIMEOUT_MS);

    let stream: MediaStream | null = null;
    let context: AudioContext | null = null;
    try {
      // Installed on first use so the app never grants media capture before
      // the user asks for it. The backend scopes the grant to this origin.
      await dictationAttachPermissions().catch(() => {});
      const device = statusRef.current?.mic_device ?? null;
      stream = await navigator.mediaDevices.getUserMedia({
        audio: {
          deviceId: device ? { exact: device } : undefined,
          channelCount: 1,
          echoCancellation: true,
          noiseSuppression: true,
          autoGainControl: true,
        },
      });
      const mediaStream = stream;
      pendingMediaRef.current.stream = mediaStream;
      if (runId !== runIdRef.current || !mountedRef.current) {
        pendingMediaRef.current.stream = null;
        for (const track of mediaStream.getTracks()) track.stop();
        return;
      }

      const AudioContextCtor =
        window.AudioContext ??
        (window as typeof window & { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
      if (!AudioContextCtor) {
        pendingMediaRef.current.stream = null;
        for (const track of mediaStream.getTracks()) track.stop();
        setError({ kind: 'no-microphone', message: 'Audio capture is not available in this webview.' });
        setPhase('error');
        return;
      }

      const audioContext = new AudioContextCtor();
      context = audioContext;
      pendingMediaRef.current.context = audioContext;
      await audioContext.resume();
      resamplerRef.current = liveRef.current ? new StreamResampler(audioContext.sampleRate) : null;
      const source = audioContext.createMediaStreamSource(mediaStream);
      const analyser = audioContext.createAnalyser();
      analyser.fftSize = 1024;
      source.connect(analyser);

      const frames: Float32Array[] = [];
      let totalSamples = 0;
      const pushFrame = (frame: Float32Array) => {
        frames.push(frame);
        totalSamples += frame.length;
        if (totalSamples > (DICTATION_MAX_MS / 1000) * audioContext.sampleRate) {
          // Timer throttling must not let the buffer grow past its bound.
          window.setTimeout(() => stopRef.current(), 0);
        }
        if (!liveRef.current || runId !== runIdRef.current) return;
        const resampled = resamplerRef.current?.push(frame);
        if (!resampled || resampled.length === 0) return;
        for (const window of segmenterRef.current?.push(resampled) ?? []) {
          queueWindow(window);
        }
      };

      const mute = audioContext.createGain();
      mute.gain.value = 0;

      let activeCapture: Capture | null = null;
      let worklet: AudioWorkletNode | null = null;
      let script: ScriptProcessorNode | null = null;

      const attachScript = () => {
        if (script) return script;
        const node = audioContext.createScriptProcessor(4096, 1, 1);
        node.onaudioprocess = (event) => {
          pushFrame(new Float32Array(event.inputBuffer.getChannelData(0)));
        };
        source.connect(node);
        node.connect(mute);
        script = node;
        worklet = null;
        const current = captureRef.current;
        if (current) {
          current.worklet = null;
          current.script = node;
        }
        return node;
      };

      if (audioContext.audioWorklet && typeof audioContext.audioWorklet.addModule === 'function') {
        try {
          await new Promise<void>((resolve, reject) => {
            const timer = window.setTimeout(
              () => reject(new Error('worklet load timed out')),
              WORKLET_LOAD_TIMEOUT_MS,
            );
            audioContext.audioWorklet.addModule(WORKLET_URL).then(
              () => {
                window.clearTimeout(timer);
                resolve();
              },
              (error: unknown) => {
                window.clearTimeout(timer);
                reject(error);
              },
            );
          });
          worklet = new AudioWorkletNode(audioContext, WORKLET_PROCESSOR);
          worklet.port.onmessage = (event: MessageEvent<Float32Array>) => {
            if (event.data instanceof Float32Array) pushFrame(event.data);
          };
          worklet.onprocessorerror = () => {
            // An error can arrive after cancel/unmount; never reattach nodes
            // to a graph the UI has already torn down.
            if (!worklet || !activeCapture || captureRef.current !== activeCapture) return;
            const failed = worklet;
            try {
              failed.port.onmessage = null;
              source.disconnect(failed);
              failed.disconnect();
            } catch {
              // The node may already be detached.
            }
            attachScript();
          };
        } catch {
          // Production WebView2 can reject a module (CSP/MIME/worker support)
          // or the processor can fail to construct. Keep capturing with the
          // bounded ScriptProcessor fallback instead of surfacing a blob URL.
          worklet = null;
        }
      }

      if (runId !== runIdRef.current || !mountedRef.current) {
        // Cancel/unmount can land during the worklet load or resume. Stop the
        // microphone now instead of building a capture the UI already ended.
        pendingMediaRef.current = { stream: null, context: null };
        for (const track of mediaStream.getTracks()) track.stop();
        try {
          await audioContext.close();
        } catch {
          // Already closed.
        }
        return;
      }

      if (worklet) {
        source.connect(worklet);
        worklet.connect(mute);
      } else {
        attachScript();
      }
      mute.connect(audioContext.destination);

      const startedAt = performance.now();
      const capture: Capture = {
        stream: mediaStream,
        context: audioContext,
        source,
        analyser,
        worklet,
        script,
        mute,
        frames,
        sampleRate: audioContext.sampleRate,
        timerId: 0,
        maxTimerId: 0,
        rafId: 0,
        levelTick: 0,
      };
      activeCapture = capture;
      if (runId !== runIdRef.current || !mountedRef.current) {
        // Cancel/unmount can land while the worklet module is loading. The
        // capture is already built, so tear it down instead of leaking a live
        // microphone after the UI says it stopped.
        captureRef.current = capture;
        await teardownCapture();
        return;
      }
      captureRef.current = capture;
      pendingMediaRef.current = { stream: null, context: null };
      if (startTimerRef.current !== null) {
        window.clearTimeout(startTimerRef.current);
        startTimerRef.current = null;
      }

      // Bound state churn: 60 fps RMS updates re-render the composer and the
      // meter several times per useful frame.
      const analyserData = new Uint8Array(analyser.fftSize);
      const readLevel = () => {
        if (captureRef.current !== capture) return;
        capture.rafId = window.requestAnimationFrame(readLevel);
        capture.levelTick += 1;
        if (capture.levelTick % 3 !== 0) return;
        analyser.getByteTimeDomainData(analyserData);
        let sum = 0;
        for (let i = 0; i < analyserData.length; i += 1) {
          const sample = (analyserData[i] - 128) / 128;
          sum += sample * sample;
        }
        const rms = Math.sqrt(sum / analyserData.length);
        setLevelState(Math.min(1, rms * 4));
      };
      capture.rafId = window.requestAnimationFrame(readLevel);

      capture.timerId = window.setInterval(() => {
        if (captureRef.current !== capture) return;
        setElapsedMs(performance.now() - startedAt);
      }, 200);
      capture.maxTimerId = window.setTimeout(() => {
        if (captureRef.current === capture) stopRef.current();
      }, DICTATION_MAX_MS);
    } catch (err) {
      await teardownCapture();
      for (const track of stream?.getTracks() ?? []) track.stop();
      try {
        await context?.close();
      } catch {
        // Already closed.
      }
      if (runId !== runIdRef.current || !mountedRef.current) return;
      setError(errorForCapture(err));
      setPhase('error');
    }
  }, [queueWindow, refreshStatus, setError, setPhase, teardownCapture, warm]);

  const stop = useCallback(async () => {
    if (phaseRef.current !== 'listening' || stoppingRef.current) return;
    if (!captureRef.current) {
      // Stop before getUserMedia/worklet setup finished: invalidate the start
      // instead of letting it publish a live capture after the UI stopped.
      await cancel();
      return;
    }
    stoppingRef.current = true;
    const capture = captureRef.current;
    // Copy before teardown zeroes the capture buffers; the copy is what the
    // transcription pipeline owns and zeroes again after encoding.
    const frames = capture.frames.map((frame) => frame.slice());
    const inputRate = capture.sampleRate;
    const runId = runIdRef.current;
    liveRef.current = false;
    await teardownCapture();
    if (runId !== runIdRef.current || !mountedRef.current) {
      for (const frame of frames) frame.fill(0);
      stoppingRef.current = false;
      return;
    }
    // Discard the open partial immediately: the ghost must not linger while
    // the final pass runs. Waiting for the in-flight window afterwards keeps
    // one engine slot free for the final decode.
    clearPartial();
    await settleLive();
    setElapsedMs(0);
    try {
      const sampleCount = frames.reduce((total, frame) => total + frame.length, 0);
      const durationMs = inputRate > 0 ? (sampleCount / inputRate) * 1000 : 0;
      if (sampleCount === 0 || durationMs < DICTATION_MIN_MS) {
        for (const frame of frames) frame.fill(0);
        setPhase('idle');
        setError({ kind: 'no-speech', message: 'Nothing was recorded. Your draft is unchanged.' });
        return;
      }

      setPhase('transcribing');
      try {
        const mono = concatFrames(frames);
        for (const frame of frames) frame.fill(0);
        const resampled = downsampleMono(mono, inputRate, DICTATION_SAMPLE_RATE);
        // The stop timer can land one worklet frame past the bound; trim to the
        // same 60 s the backend enforces so a full-length take is not rejected.
        const maxSamples = (DICTATION_SAMPLE_RATE * DICTATION_MAX_MS) / 1000;
        const bounded = resampled.length > maxSamples ? resampled.subarray(0, maxSamples) : resampled;
        const pcm = pcm16FromFloat(bounded);
        // The backend owns the model input. Send raw PCM16 so no WAV header
        // can ever be mistaken for audio samples.
        const pcmBase64 = bytesToBase64(new Uint8Array(pcm.buffer, pcm.byteOffset, pcm.byteLength));
        // Drop the float/Int16 copies as soon as the encoded payload exists.
        mono.fill(0);
        resampled.fill(0);
        pcm.fill(0);
        // Bounded final pass: the backend has its own engine timeout, but a
        // dropped bridge reply must not pin the UI on "Transcribing…".
        const outcome = await withTimeout<{ result?: DictationTranscript; error?: unknown }>(
          dictationTranscribe(pcmBase64, DICTATION_SAMPLE_RATE).then(
            (result) => ({ result }),
            (error: unknown) => ({ error }),
          ),
          FINAL_TIMEOUT_MS,
          { error: new Error('The voice engine did not answer in time. Try again.') },
        );
        if (runId !== runIdRef.current || !mountedRef.current) return;
        if (!outcome.result) throw outcome.error ?? new Error('The voice engine returned no result.');
        const result = outcome.result;
        const text = cleanTranscript(result.text);
        if (!text) {
          setPhase('error');
          setError({ kind: 'no-speech', message: 'No speech was detected. Your draft is unchanged.' });
          return;
        }
        insertRef.current(text);
        setPhase('idle');
        setError(null);
      } catch (err) {
        for (const frame of frames) frame.fill(0);
        if (runId !== runIdRef.current || !mountedRef.current) return;
        setPhase('error');
        setError(errorForTranscription(err));
      }
    } finally {
      stoppingRef.current = false;
    }
  }, [cancel, clearPartial, setError, setPhase, settleLive, teardownCapture]);

  const toggle = useCallback(() => {
    if (phaseRef.current === 'listening') void stop();
    else if (phaseRef.current === 'transcribing') void cancel();
    else void start();
  }, [cancel, start, stop]);

  useEffect(() => {
    stopRef.current = () => void stop();
    toggleRef.current = toggle;
  }, [stop, toggle]);

  const clearError = useCallback(() => {
    setError(null);
    if (phaseRef.current === 'error') setPhase('idle');
  }, [setError, setPhase]);

  const runSetup = useCallback(async () => {
    if (setupBusyRef.current) return;
    setupBusyRef.current = true;
    setSetupBusy(true);
    setSetupProgress({ stage: 'runtime', received: 0, total: 0 });
    setError(null);
    try {
      const next = await dictationSetup();
      applyStatus(next);
      if (!next.ready) {
        setError({ kind: 'setup', message: 'The Parakeet files are installed but not ready yet. Try again.' });
        setPhase('error');
      } else {
        setPhase('idle');
        warm();
      }
    } catch (err) {
      setError({
        kind: 'setup',
        message: err instanceof Error ? err.message : typeof err === 'string' ? err : 'Voice setup failed.',
      });
      setPhase('error');
      // Reflect files that were verified before a later stage failed, so the
      // retry says "Finish setup" and skips what is already installed.
      refreshStatus();
    } finally {
      setupBusyRef.current = false;
      if (mountedRef.current) {
        setSetupBusy(false);
        setSetupProgress(null);
      }
    }
  }, [applyStatus, refreshStatus, setError, setPhase, warm]);

  const runUpdate = useCallback(async () => {
    if (setupBusyRef.current) return;
    setupBusyRef.current = true;
    setSetupBusy(true);
    setSetupProgress({ stage: 'runtime', received: 0, total: 0 });
    setError(null);
    try {
      applyStatus(await dictationUpdate());
      setPhase('idle');
      warm();
    } catch (err) {
      setError({
        kind: 'setup',
        message: err instanceof Error ? err.message : typeof err === 'string' ? err : 'Update failed.',
      });
      setPhase('error');
    } finally {
      setupBusyRef.current = false;
      if (mountedRef.current) {
        setSetupBusy(false);
        setSetupProgress(null);
      }
    }
  }, [applyStatus, setError, setPhase, warm]);

  const runRemove = useCallback(async () => {
    if (setupBusyRef.current) return;
    setupBusyRef.current = true;
    setSetupBusy(true);
    setError(null);
    try {
      applyStatus(await dictationRemove());
      warmedRef.current = false;
      setPhase('idle');
    } catch (err) {
      setError({
        kind: 'setup',
        message: err instanceof Error ? err.message : typeof err === 'string' ? err : 'Remove failed.',
      });
      setPhase('error');
    } finally {
      setupBusyRef.current = false;
      if (mountedRef.current) setSetupBusy(false);
    }
  }, [applyStatus, setError, setPhase]);

  const runRemoveLegacy = useCallback(async () => {
    try {
      applyStatus(await dictationRemoveLegacyWhisper());
    } catch {
      // Best-effort cleanup; the card simply keeps showing the size.
    }
  }, [applyStatus]);

  const manageHex = useCallback(() => {
    void dictationHexManage().catch((err: unknown) => {
      setError({
        kind: 'setup',
        message: shortDictationError(err instanceof Error ? err.message : String(err)),
      });
    });
  }, [setError]);

  const saveSettings = useCallback(
    async (patch: Partial<DictationSettings>): Promise<DictationSettings | null> => {
      try {
        const saved = await dictationSaveSettings(patch);
        if (statusRef.current) {
          applyStatus({
            ...statusRef.current,
            partial_enabled: saved.partial_enabled,
            ghost_text_enabled: saved.ghost_text_enabled,
            mic_device: saved.mic_device,
            shortcut: saved.shortcut,
          });
        }
        return saved;
      } catch (err) {
        setError({
          kind: 'setup',
          message: err instanceof Error ? err.message : typeof err === 'string' ? err : 'Could not save settings.',
        });
        return null;
      }
    },
    [applyStatus, setError],
  );

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented) return;
      // An open voice popover owns Escape first: close it, don't cancel a take.
      if (event.key === 'Escape' && settingsOpenRef.current) return;
      if (event.key === 'Escape' && (phaseRef.current === 'listening' || phaseRef.current === 'transcribing')) {
        event.preventDefault();
        event.stopPropagation();
        void cancel();
        return;
      }
      if (!matchesDictationBinding(event, statusRef.current?.shortcut) || event.repeat) return;
      if (!canUseDictationShortcut(rootRef.current)) return;
      event.preventDefault();
      event.stopPropagation();
      if (phaseRef.current === 'error') clearError();
      toggleRef.current();
    };
    document.addEventListener('keydown', onKeyDown, true);
    return () => document.removeEventListener('keydown', onKeyDown, true);
  }, [cancel, clearError, rootRef]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      runIdRef.current += 1;
      if (insertedTimerRef.current !== null) {
        window.clearTimeout(insertedTimerRef.current);
        insertedTimerRef.current = null;
      }
      if (phaseRef.current === 'transcribing' || partialInFlightRef.current) {
        void dictationCancel().catch(() => {});
      }
      partialThrottleRef.current?.dispose();
      void teardownCapture();
    };
  }, [teardownCapture]);

  const unavailable = useMemo(() => {
    if (!status) return null;
    return dictationUnavailableReason({
      reason: status.reason,
      captureSupported: status.capture_supported,
      setupSupported: status.setup_supported,
      hexAvailable: status.hex_available,
      activeEngine: status.active_engine,
    });
  }, [status]);

  const active = phase === 'listening' || phase === 'transcribing';
  const engineState: DictationEngineState =
    phase === 'listening'
      ? 'listening'
      : phase === 'transcribing'
        ? 'transcribing'
        : phase === 'error'
          ? 'error'
          : !status
            ? statusLoading
              ? 'checking'
              : 'unavailable'
            : !status.ready
              ? 'unavailable'
              : warming
                ? 'warming'
                : 'ready';

  const openSettings = useCallback(() => setSettingsOpen(true), []);
  const closeSettings = useCallback(() => setSettingsOpen(false), []);
  // Stable commands: hosts put them in keyboard-handler dependency lists.
  const startCommand = useCallback(() => {
    void start();
  }, [start]);
  const stopCommand = useCallback(() => {
    void stop();
  }, [stop]);
  const cancelCommand = useCallback(() => {
    void cancel();
  }, [cancel]);
  const setupCommand = useCallback(() => {
    void runSetup();
  }, [runSetup]);
  const updateCommand = useCallback(() => {
    void runUpdate();
  }, [runUpdate]);
  const removeCommand = useCallback(() => {
    void runRemove();
  }, [runRemove]);
  const removeLegacyCommand = useCallback(() => {
    void runRemoveLegacy();
  }, [runRemoveLegacy]);

  return {
    phase,
    engineState,
    unavailable,
    error,
    status,
    statusLoading,
    setupProgress,
    setupBusy,
    level,
    elapsedMs,
    inserted,
    partial,
    warming,
    active,
    settingsOpen,
    shortcutLabel: status?.shortcut ?? (/mac/i.test(navigator.platform || navigator.userAgent) ? '⌘⇧Space' : 'Ctrl+Shift+Space'),
    toggle,
    start: startCommand,
    stop: stopCommand,
    cancel: cancelCommand,
    clearError,
    setup: setupCommand,
    update: updateCommand,
    remove: removeCommand,
    removeLegacyWhisper: removeLegacyCommand,
    manageHex,
    saveSettings,
    warm,
    refreshStatus,
    openSettings,
    closeSettings,
  };
}
