import { useCallback, useEffect, useRef, useState } from 'react';
import {
  ArrowClockwiseIcon,
  CheckCircleIcon,
  DownloadSimpleIcon,
  GearIcon,
  LockKeyIcon,
  MicrophoneIcon,
  TrashIcon,
  WarningCircleIcon,
} from '@phosphor-icons/react';
import { PhosphorIcon } from '../PhosphorIcon';
import { Loader } from '../../packages/motion';
import {
  dictationHexManage,
  dictationHexModels,
  dictationRemove,
  dictationRemoveLegacyWhisper,
  dictationSaveSettings,
  dictationSetup,
  dictationStatus,
  dictationUpdate,
  onDictationSetupProgress,
  type DictationSetupProgress,
  type DictationStatus,
  type HexModelCatalog,
} from '../../lib/api/dictation';
import {
  dictationProgressDetail,
  dictationProgressPercent,
  dictationStageLabel,
  formatDictationBytes,
} from './dictationCore';
import './dictation.css';

const MIC_TEST_MS = 8_000;

type MicTestState = 'idle' | 'starting' | 'live' | 'done' | 'error';

/**
 * A bounded local microphone check: live RMS while it runs, an explicit
 * result when it stops, and the stream released on stop, timeout or unmount.
 * Audio is never sent anywhere.
 */
function MicTest({ deviceId }: { deviceId: string | null }) {
  const [state, setState] = useState<MicTestState>('idle');
  const [level, setLevel] = useState(0);
  const [message, setMessage] = useState('');
  const sessionRef = useRef<{
    stream: MediaStream;
    context: AudioContext;
    source: MediaStreamAudioSourceNode;
    analyser: AnalyserNode;
    intervalId: number;
    stopTimerId: number;
    peak: number;
  } | null>(null);

  const release = useCallback((): number => {
    const session = sessionRef.current;
    sessionRef.current = null;
    if (!session) return 0;
    window.clearInterval(session.intervalId);
    window.clearTimeout(session.stopTimerId);
    for (const track of session.stream.getTracks()) track.stop();
    try {
      session.source.disconnect();
      session.analyser.disconnect();
    } catch {
      // Already detached.
    }
    void session.context.close().catch(() => {});
    return session.peak;
  }, []);

  const stop = useCallback(
    (final: MicTestState = 'done') => {
      const peak = release();
      setLevel(0);
      setState(final);
      if (final === 'done') {
        setMessage(peak > 0.05 ? 'Microphone works.' : 'No signal heard. Check the input.');
      }
    },
    [release],
  );

  useEffect(
    () => () => {
      release();
    },
    [release],
  );

  const start = async () => {
    if (sessionRef.current || state === 'starting') return;
    setState('starting');
    setMessage('Starting the microphone…');
    let stream: MediaStream | null = null;
    let context: AudioContext | null = null;
    try {
      stream = await navigator.mediaDevices.getUserMedia({
        audio: {
          deviceId: deviceId ? { exact: deviceId } : undefined,
          channelCount: 1,
          echoCancellation: true,
          noiseSuppression: true,
          autoGainControl: true,
        },
      });
      const AudioContextCtor =
        window.AudioContext ??
        (window as typeof window & { webkitAudioContext?: typeof AudioContext }).webkitAudioContext;
      if (!AudioContextCtor) throw new Error('Audio capture is not available in this webview.');
      context = new AudioContextCtor();
      await context.resume();
      const source = context.createMediaStreamSource(stream);
      const analyser = context.createAnalyser();
      analyser.fftSize = 1024;
      source.connect(analyser);
      const data = new Uint8Array(analyser.fftSize);
      const active = {
        stream,
        context,
        source,
        analyser,
        intervalId: 0,
        stopTimerId: 0,
        peak: 0,
      };
      sessionRef.current = active;
      setState('live');
      setMessage('Speak now.');
      active.intervalId = window.setInterval(() => {
        if (sessionRef.current !== active) return;
        analyser.getByteTimeDomainData(data);
        let sum = 0;
        for (let index = 0; index < data.length; index += 1) {
          const sample = (data[index] - 128) / 128;
          sum += sample * sample;
        }
        const rms = Math.sqrt(sum / data.length);
        active.peak = Math.max(active.peak, rms);
        const next = Math.min(1, rms * 4);
        setLevel(next);
        setMessage(next > 0.06 ? 'Hearing you.' : 'Speak now.');
      }, 100);
      // Bounded: the test never holds the microphone open indefinitely.
      active.stopTimerId = window.setTimeout(() => stop('done'), MIC_TEST_MS);
    } catch (reason) {
      for (const track of stream?.getTracks() ?? []) track.stop();
      try {
        await context?.close();
      } catch {
        // Already closed.
      }
      const name = reason instanceof DOMException ? reason.name : '';
      setState('error');
      setMessage(
        name === 'NotAllowedError' || name === 'SecurityError'
          ? 'Microphone permission was denied.'
          : name === 'NotFoundError'
            ? 'No microphone was found.'
            : name === 'NotReadableError'
              ? 'The microphone is busy in another app.'
              : 'The microphone could not be started.',
      );
    }
  };

  const active = state === 'starting' || state === 'live';
  return (
    <div className="haru-dictation-mic-test" data-state={state}>
      <div className="haru-dictation-mic-test-row">
        <button
          type="button"
          className="haru-dictation-action"
          aria-pressed={active}
          onClick={() => (active ? stop('done') : void start())}
        >
          <PhosphorIcon icon={MicrophoneIcon} size={13} strokeWidth={1.9} color="currentColor" />
          <span>{active ? 'Stop test' : 'Test mic'}</span>
        </button>
        <span className="haru-dictation-level haru-dictation-level-wide" aria-hidden>
          {Array.from({ length: 10 }, (_, index) => (
            <i key={index} style={{ height: `${level >= (index + 1) / 10 ? 100 : 22}%` }} />
          ))}
        </span>
      </div>
      <span
        className="haru-dictation-mic-test-status"
        data-tone={state}
        role="status"
        aria-live="polite"
      >
        {message || 'Not tested yet.'}
      </span>
    </div>
  );
}

function Toggle({
  on,
  label,
  onChange,
}: {
  on: boolean;
  label: string;
  onChange: (next: boolean) => void;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={on}
      aria-label={label}
      className="haru-dictation-switch"
      data-on={on}
      onClick={() => onChange(!on)}
    >
      <span className="haru-dictation-switch-thumb" />
    </button>
  );
}

/**
 * The one place that manages the Parakeet install and the persisted dictation
 * settings. Mounted in the mic popover and in Settings → Agent → Dictation, so
 * both surfaces show the same status and write the same HARU-owned config.
 */
export function DictationSettingsPanel({
  onChanged,
  compact = false,
}: {
  onChanged?: () => void;
  compact?: boolean;
}) {
  const [status, setStatus] = useState<DictationStatus | null>(null);
  const [hexCatalog, setHexCatalog] = useState<HexModelCatalog | null>(null);
  const [hexBusy, setHexBusy] = useState(false);
  const [progress, setProgress] = useState<DictationSetupProgress | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [devices, setDevices] = useState<MediaDeviceInfo[]>([]);
  const [shortcutDraft, setShortcutDraft] = useState('');
  const [hexPathDraft, setHexPathDraft] = useState('');
  const busyRef = useRef(false);

  const apply = useCallback(
    (next: DictationStatus) => {
      setStatus(next);
      setShortcutDraft(next.shortcut);
      setHexPathDraft(next.hex_path ?? '');
      onChanged?.();
    },
    [onChanged],
  );

  const refresh = useCallback(() => {
    void dictationStatus()
      .then(apply)
      .catch((reason: unknown) => {
        setError(reason instanceof Error ? reason.message : String(reason));
      });
  }, [apply]);

  const refreshHex = useCallback(() => {
    void dictationHexModels()
      .then(setHexCatalog)
      .catch((reason: unknown) => {
        setHexCatalog({
          path: null,
          version: null,
          models: [],
          error: reason instanceof Error ? reason.message : String(reason),
        });
      });
  }, []);

  useEffect(() => {
    refresh();
    refreshHex();
  }, [refresh, refreshHex]);

  useEffect(() => {
    let alive = true;
    let unlisten: (() => void) | undefined;
    void onDictationSetupProgress((next) => {
      if (alive) setProgress(next);
    })
      .then((fn) => {
        if (alive) unlisten = fn;
        else fn();
      })
      .catch(() => {});
    return () => {
      alive = false;
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    let alive = true;
    const pending = navigator.mediaDevices?.enumerateDevices?.();
    if (!pending) return;
    void pending
      .then((list) => {
        if (alive) setDevices(list.filter((device) => device.kind === 'audioinput'));
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, []);

  const run = async (action: () => Promise<DictationStatus>) => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    setError(null);
    setConfirmRemove(false);
    try {
      apply(await action());
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
      refresh();
    } finally {
      busyRef.current = false;
      setBusy(false);
      setProgress(null);
    }
  };

  const save = async (patch: Parameters<typeof dictationSaveSettings>[0]) => {
    setError(null);
    try {
      const saved = await dictationSaveSettings(patch);
      setStatus((current) =>
        current
          ? {
              ...current,
              partial_enabled: saved.partial_enabled,
              ghost_text_enabled: saved.ghost_text_enabled,
              mic_device: saved.mic_device,
              shortcut: saved.shortcut,
              engine_choice: saved.engine,
              hex_path: saved.hex_path,
              hex_model: saved.hex_model,
            }
          : current,
      );
      setShortcutDraft((current) => saved.shortcut ?? current);
      setHexPathDraft(saved.hex_path ?? '');
      onChanged?.();
      refresh();
      if (patch.engine !== undefined || patch.hex_path !== undefined || patch.hex_model !== undefined) {
        refreshHex();
      }
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    }
  };

  const manageHex = async () => {
    setHexBusy(true);
    setError(null);
    try {
      await dictationHexManage();
    } catch (reason) {
      setError(reason instanceof Error ? reason.message : String(reason));
    } finally {
      setHexBusy(false);
    }
  };

  const parakeetReady = Boolean(status?.builtin_ready);
  const hexReady = Boolean(status?.hex_available);
  const engineChoice = status?.engine_choice ?? 'auto';
  const hexSelected =
    engineChoice === 'hex' || (engineChoice === 'auto' && status?.active_engine === 'hex');
  const percent = progress ? dictationProgressPercent(progress.received, progress.total) : null;
  const installedHexModels = (hexCatalog?.models ?? []).filter((model) => model.installed);
  const parakeetState = !status
    ? 'Checking…'
    : parakeetReady
      ? 'Installed · runs on this device'
      : status.model_present && !status.runtime_present
        ? 'Runtime not installed'
        : status.runtime_present && !status.model_present
          ? 'Model not installed'
          : status.model_present
            ? 'Files are incomplete'
            : 'Not installed';

  return (
    <div className="haru-dictation-panel" data-compact={compact}>
      <div
        className="haru-dictation-engine-choice"
        role="radiogroup"
        aria-label="Voice engine"
      >
        <button
          type="button"
          role="radio"
          aria-checked={hexSelected}
          className="haru-dictation-engine-option"
          data-active={hexSelected}
          disabled={!status || busy}
          onClick={() => void save({ engine: 'hex' })}
        >
          <span className="haru-dictation-engine-option-title">
            Hex
            {hexSelected && (
              <PhosphorIcon icon={CheckCircleIcon} size={12} strokeWidth={2} color="currentColor" />
            )}
          </span>
          <span className="haru-dictation-engine-option-sub">
            {hexReady ? `Recommended when installed${status?.hex_version ? ` · v${status.hex_version}` : ''}` : 'Not found on this device'}
          </span>
        </button>
        <button
          type="button"
          role="radio"
          aria-checked={!hexSelected}
          className="haru-dictation-engine-option"
          data-active={!hexSelected}
          disabled={!status || busy}
          onClick={() => void save({ engine: 'builtin' })}
        >
          <span className="haru-dictation-engine-option-title">
            Built-in Parakeet
            {!hexSelected && (
              <PhosphorIcon icon={CheckCircleIcon} size={12} strokeWidth={2} color="currentColor" />
            )}
          </span>
          <span className="haru-dictation-engine-option-sub">Always available fallback</span>
        </button>
      </div>
      <div className="haru-dictation-engine-automatic">
        <span>
          {engineChoice === 'auto'
            ? 'Automatic · Hex when installed, built-in otherwise'
            : 'A specific engine is selected'}
        </span>
        {engineChoice !== 'auto' && (
          <button type="button" className="haru-dictation-link" onClick={() => void save({ engine: 'auto' })}>
            Use automatic
          </button>
        )}
      </div>

      <div className="haru-dictation-engine-card">
        <div className="haru-dictation-engine-head">
          <span className="haru-dictation-engine-icon">
            <PhosphorIcon icon={GearIcon} size={15} strokeWidth={1.7} color="currentColor" />
          </span>
          <div className="haru-dictation-engine-title">
            <span>Hex{status?.hex_version ? ` ${status.hex_version}` : ''}</span>
            <span className="haru-dictation-engine-sub">
              {status
                ? hexReady
                  ? hexSelected
                    ? 'Active engine · runs on this device'
                    : 'Installed · available'
                  : 'Not found · install Hex or point Aleph at it'
                : 'Checking…'}
            </span>
          </div>
          {status && (
            <span className="haru-dictation-engine-state" data-ready={hexReady}>
              {hexReady ? (
                <PhosphorIcon icon={CheckCircleIcon} size={14} strokeWidth={1.8} color="var(--success)" />
              ) : (
                <PhosphorIcon icon={WarningCircleIcon} size={14} strokeWidth={1.8} color="var(--warning)" />
              )}
            </span>
          )}
        </div>

        {hexSelected && !hexReady && status && (
          <p className="haru-dictation-engine-note" role="status">
            Hex not found. Install Hex, set its path below, or switch to the built-in engine.
          </p>
        )}

        {status && (
          <div className="haru-dictation-engine-meta">
            <span title={status.hex_path ?? undefined}>
              {status.hex_path ?? 'No Hex executable detected'}
            </span>
          </div>
        )}

        <div className="haru-dictation-engine-actions">
          <input
            className="haru-dictation-input"
            aria-label="Hex executable path"
            placeholder="Auto-detect"
            value={hexPathDraft}
            spellCheck={false}
            onChange={(event) => setHexPathDraft(event.target.value)}
            onBlur={() => {
              if (status && hexPathDraft.trim() !== (status.hex_path ?? '')) {
                void save({ hex_path: hexPathDraft.trim() });
              }
            }}
            onKeyDown={(event) => {
              if (event.key === 'Enter') event.currentTarget.blur();
            }}
          />
          {hexPathDraft && (
            <button
              type="button"
              className="haru-dictation-action"
              onClick={() => {
                setHexPathDraft('');
                void save({ hex_path: '' });
              }}
            >
              Auto
            </button>
          )}
          <button
            type="button"
            className="haru-dictation-action"
            disabled={!hexReady || hexBusy}
            title={hexReady ? "Open Hex's model manager" : 'Hex was not found on this device'}
            onClick={() => void manageHex()}
          >
            <PhosphorIcon icon={GearIcon} size={13} strokeWidth={1.9} color="currentColor" />
            <span>Manage in Hex</span>
          </button>
        </div>

        {hexCatalog && (
          <div className="haru-dictation-hex-models">
            {hexCatalog.error && (
              <p className="haru-dictation-inline-error" role="alert">
                {hexCatalog.error}
              </p>
            )}
            {installedHexModels.length > 0 ? (
              <label className="haru-dictation-hex-model">
                <span>Hex model</span>
                <select
                  className="haru-dictation-select"
                  aria-label="Hex model"
                  value={status?.hex_model ?? ''}
                  onChange={(event) => void save({ hex_model: event.target.value })}
                >
                  {!installedHexModels.some((model) => model.id === status?.hex_model) && (
                    <option value={status?.hex_model ?? ''}>{status?.hex_model ?? 'Default'}</option>
                  )}
                  {installedHexModels.map((model) => (
                    <option key={model.id} value={model.id}>
                      {model.name} · {model.size}
                    </option>
                  ))}
                </select>
              </label>
            ) : (
              !hexCatalog.error && (
                <p className="haru-dictation-detail">
                  No Hex speech models are installed. Use Manage in Hex to add one.
                </p>
              )
            )}
          </div>
        )}
      </div>

      <div className="haru-dictation-engine-card">
        <div className="haru-dictation-engine-head">
          <span className="haru-dictation-engine-icon">
            <PhosphorIcon icon={MicrophoneIcon} size={15} strokeWidth={1.7} color="currentColor" />
          </span>
          <div className="haru-dictation-engine-title">
            <span>Built-in Parakeet</span>
            <span className="haru-dictation-engine-sub">{parakeetState}</span>
          </div>
          {status && (
            <span className="haru-dictation-engine-state" data-ready={parakeetReady}>
              {parakeetReady ? (
                <PhosphorIcon icon={CheckCircleIcon} size={14} strokeWidth={1.8} color="var(--success)" />
              ) : (
                <PhosphorIcon icon={WarningCircleIcon} size={14} strokeWidth={1.8} color="var(--warning)" />
              )}
            </span>
          )}
        </div>

        {status && (
          <div className="haru-dictation-engine-meta">
            <span title={status.model_path}>{status.model_path}</span>
          </div>
        )}

        {progress && (
          <div className="haru-dictation-progress" role="status" aria-live="polite" aria-busy="true">
            <div className="haru-dictation-progress-head">
              <span>{dictationStageLabel(progress.stage)}</span>
              <span>{dictationProgressDetail(progress)}</span>
            </div>
            <div
              className="haru-dictation-progress-track"
              role="progressbar"
              aria-label={dictationStageLabel(progress.stage)}
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={percent ?? undefined}
              aria-valuetext={dictationProgressDetail(progress)}
              data-indeterminate={percent === null ? 'true' : undefined}
            >
              <div
                className="haru-dictation-progress-fill"
                style={percent !== null ? { width: `${percent}%` } : undefined}
              />
            </div>
          </div>
        )}

        <div className="haru-dictation-engine-actions">
          {!parakeetReady && status?.setup_supported && (
            <button
              type="button"
              className="haru-dictation-action is-primary"
              disabled={busy}
              onClick={() => void run(dictationSetup)}
            >
              {busy ? <Loader variant="dots" size={2} /> : <PhosphorIcon icon={DownloadSimpleIcon} size={13} strokeWidth={1.9} color="currentColor" />}
              <span>{busy ? 'Installing…' : status?.model_present || status?.runtime_present ? 'Finish install' : 'Install Parakeet'}</span>
            </button>
          )}
          {parakeetReady && (
            <button
              type="button"
              className="haru-dictation-action"
              disabled={busy}
              onClick={() => void run(dictationUpdate)}
            >
              <PhosphorIcon icon={ArrowClockwiseIcon} size={13} strokeWidth={1.9} color="currentColor" />
              <span>{busy ? 'Working…' : 'Update'}</span>
            </button>
          )}
          {parakeetReady && !confirmRemove && (
            <button
              type="button"
              className="haru-dictation-action"
              disabled={busy}
              onClick={() => setConfirmRemove(true)}
            >
              <PhosphorIcon icon={TrashIcon} size={13} strokeWidth={1.9} color="currentColor" />
              <span>Remove</span>
            </button>
          )}
          {parakeetReady && confirmRemove && (
            <span className="haru-dictation-confirm" role="group" aria-label="Confirm remove">
              <span>Remove {formatDictationBytes(status?.model_download_bytes ?? 0)}?</span>
              <button type="button" className="haru-dictation-action is-danger" disabled={busy} onClick={() => void run(dictationRemove)}>
                Remove
              </button>
              <button type="button" className="haru-dictation-action" onClick={() => setConfirmRemove(false)}>
                Keep
              </button>
            </span>
          )}
          {!busy && (
            <button type="button" className="haru-dictation-action" onClick={refresh} aria-label="Check again">
              <PhosphorIcon icon={ArrowClockwiseIcon} size={13} strokeWidth={1.9} color="currentColor" />
            </button>
          )}
        </div>

        {!status?.setup_supported && status?.capture_supported && (
          <p className="haru-dictation-detail">
            Automatic setup is Windows x64 only. Place the official sherpa-onnx runtime and Parakeet int8 model in:
            {'\n'}
            {status?.install_dir}
          </p>
        )}
        {error && <p className="haru-dictation-inline-error" role="alert">{error}</p>}
      </div>

      <div className="haru-dictation-settings">
        <div className="haru-dictation-setting-row">
          <div className="haru-dictation-setting-label">
            <span>Live partial transcription</span>
            <small>Show words while you speak; off means one pass at stop.</small>
          </div>
          <Toggle
            on={status?.partial_enabled ?? true}
            label="Live partial transcription"
            onChange={(next) => void save({ partial_enabled: next })}
          />
        </div>
        <div className="haru-dictation-setting-row">
          <div className="haru-dictation-setting-label">
            <span>Show live ghost text</span>
            <small>Inline preview at the caret. Never inserted until you stop.</small>
          </div>
          <Toggle
            on={status?.ghost_text_enabled ?? true}
            label="Show live ghost text"
            onChange={(next) => void save({ ghost_text_enabled: next })}
          />
        </div>
        <div className="haru-dictation-setting-row">
          <div className="haru-dictation-setting-label">
            <span>Microphone</span>
            <small>Applied the next time you start dictation.</small>
          </div>
          <select
            className="haru-dictation-select"
            aria-label="Microphone"
            value={status?.mic_device ?? ''}
            onChange={(event) => void save({ mic_device: event.target.value || null })}
          >
            <option value="">System default</option>
            {devices.map((device, index) => (
              <option key={device.deviceId || index} value={device.deviceId}>
                {device.label || `Microphone ${index + 1}`}
              </option>
            ))}
          </select>
        </div>
        {status?.capture_supported && (
          <div className="haru-dictation-setting-row">
            <div className="haru-dictation-setting-label">
              <span>Test microphone</span>
              <small>A short local check of the selected input.</small>
            </div>
            <MicTest deviceId={status?.mic_device ?? null} />
          </div>
        )}
        <div className="haru-dictation-setting-row">
          <div className="haru-dictation-setting-label">
            <span>Shortcut</span>
            <small>While the composer is focused. Example: Ctrl+Shift+Space.</small>
          </div>
          <input
            className="haru-dictation-input"
            aria-label="Dictation shortcut"
            value={shortcutDraft}
            spellCheck={false}
            onChange={(event) => setShortcutDraft(event.target.value)}
            onBlur={() => {
              if (status && shortcutDraft.trim() && shortcutDraft !== status.shortcut) {
                void save({ shortcut: shortcutDraft });
              }
            }}
            onKeyDown={(event) => {
              if (event.key === 'Enter') event.currentTarget.blur();
            }}
          />
        </div>
      </div>

      {status && status.legacy_whisper_bytes > 0 && (
        <div className="haru-dictation-legacy" role="group" aria-label="Old voice files">
          <span>
            Old whisper.cpp voice files use {formatDictationBytes(status.legacy_whisper_bytes)}. They are no longer
            used.
          </span>
          <button type="button" className="haru-dictation-action" onClick={() => void dictationRemoveLegacyWhisper().then(apply).catch(() => {})}>
            Delete old files
          </button>
        </div>
      )}

      <p className="haru-dictation-privacy">
        <PhosphorIcon icon={LockKeyIcon} size={12} strokeWidth={1.8} color="currentColor" />
        <span>
          Audio stays in memory on this device. Aleph never sends it to a model provider, and the transcript is only
          inserted into your draft - never sent for you.
        </span>
      </p>
    </div>
  );
}
