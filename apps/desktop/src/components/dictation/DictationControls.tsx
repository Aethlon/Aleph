import { useEffect, useRef, type CSSProperties } from 'react';
import { createPortal } from 'react-dom';
import { PhosphorIcon } from '../PhosphorIcon';
import { Loader } from '../../packages/motion';
import {
  CheckCircleIcon,
  MicrophoneIcon,
  MicrophoneSlashIcon,
  MicrophoneStageIcon,
  WaveformIcon,
  WarningCircleIcon,
  XIcon,
} from '@phosphor-icons/react';
import { useNarrowRail } from '../../agent-window/layout';
import {
  dictationProgressDetail,
  dictationStageLabel,
  formatDictationElapsed,
} from './dictationCore';
import { DictationSettingsPanel } from './DictationSettingsPanel';
import type { UseDictationResult } from './useDictation';
import './dictation.css';

function micLabel(dictation: UseDictationResult): string {
  switch (dictation.engineState) {
    case 'checking':
      return 'Checking voice input';
    case 'unavailable':
      return dictation.unavailable?.title ?? 'Voice input unavailable';
    case 'warming':
      return 'Waking voice';
    case 'listening':
      return 'Stop dictation and insert the transcript';
    case 'transcribing':
      return 'Cancel transcription';
    case 'error':
      return 'Voice input error';
    default:
      return 'Dictate';
  }
}

function micTitle(dictation: UseDictationResult): string {
  const shortcut = dictation.shortcutLabel;
  switch (dictation.engineState) {
    case 'checking':
      return 'Checking voice input…';
    case 'unavailable':
      return `${dictation.unavailable?.title ?? 'Voice input unavailable'} · ${dictation.unavailable?.detail ?? 'Open voice settings.'} (${shortcut})`;
    case 'warming':
      return `Waking voice… (${shortcut})`;
    case 'listening':
      return `Stop and insert · Enter or ${shortcut} · Esc cancels`;
    case 'transcribing':
      return 'Transcribing locally · Esc cancels';
    case 'error':
      return `${dictation.error?.message ?? 'Voice input error'} · open voice settings`;
    default:
      return `Dictate (${shortcut}) · right-click for voice settings`;
  }
}

export function DictationButton({
  dictation,
  className = '',
}: {
  dictation: UseDictationResult;
  className?: string;
}) {
  const rootRef = useRef<HTMLDivElement>(null);
  const sheetRef = useRef<HTMLDivElement>(null);
  // Narrow (phone) widths host the same settings panel in a bottom sheet
  // instead of the anchored popover, which grows off the top of the screen.
  const narrow = useNarrowRail();
  const status = dictation.status;
  const ready = Boolean(status?.ready);
  const open = dictation.settingsOpen;
  const closeSettings = dictation.closeSettings;
  const label = micLabel(dictation);
  const title = micTitle(dictation);

  useEffect(() => {
    if (!open) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node;
      // The narrow sheet is portalled to the body, so it is not inside
      // rootRef in the DOM even though React renders it from here.
      if (rootRef.current?.contains(target) || sheetRef.current?.contains(target)) return;
      closeSettings();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        closeSettings();
      }
    };
    document.addEventListener('pointerdown', onPointerDown, true);
    document.addEventListener('keydown', onKeyDown);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown, true);
      document.removeEventListener('keydown', onKeyDown);
    };
  }, [closeSettings, open]);

  const handleClick = () => {
    if (dictation.active) {
      dictation.toggle();
      return;
    }
    if (!ready) {
      if (open) dictation.closeSettings();
      else dictation.openSettings();
      if (!status && !dictation.statusLoading) dictation.refreshStatus();
      return;
    }
    dictation.closeSettings();
    dictation.toggle();
  };

  const icon =
    dictation.engineState === 'unavailable'
      ? MicrophoneSlashIcon
      : dictation.engineState === 'listening'
        ? MicrophoneStageIcon
        : dictation.engineState === 'transcribing'
          ? WaveformIcon
          : dictation.engineState === 'error'
            ? WarningCircleIcon
            : MicrophoneIcon;

  return (
    <div className={`haru-dictation-wrap ${className}`.trim()} ref={rootRef}>
      <button
        type="button"
        className="haru-dictation-button"
        data-state={dictation.engineState}
        data-ready={ready}
        aria-label={label}
        aria-pressed={dictation.phase === 'listening'}
        aria-busy={dictation.engineState === 'transcribing' || undefined}
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-describedby={!ready ? 'haru-dictation-unavailable-reason' : undefined}
        title={title}
        onClick={handleClick}
        onContextMenu={(event) => {
          event.preventDefault();
          dictation.openSettings();
        }}
        onMouseEnter={() => dictation.warm()}
        onFocus={() => dictation.warm()}
        // Keep the composer's focus and caret when the user clicks the mic.
        onMouseDown={(event) => event.preventDefault()}
        style={{ '--haru-dictation-level': dictation.level } as CSSProperties}
      >
        <PhosphorIcon
          icon={icon}
          size={17}
          strokeWidth={1.8}
          color="currentColor"
          filled={dictation.engineState === 'listening'}
        />
        {dictation.engineState === 'listening' && <span className="haru-dictation-live-dot" aria-hidden />}
        {dictation.engineState === 'warming' && <span className="haru-dictation-warm-dot" aria-hidden />}
      </button>
      {!ready && (
        <span id="haru-dictation-unavailable-reason" hidden>
          {dictation.unavailable?.title ?? 'Voice input unavailable'}.{' '}
          {dictation.unavailable?.detail ?? 'Open voice settings to check the engine.'}
        </span>
      )}

      {open && !narrow && (
        <div className="haru-dictation-popover" role="dialog" aria-label="Voice input">
          <div className="haru-dictation-popover-head">
            <span className="haru-dictation-popover-title">Voice input</span>
          </div>
          <DictationSettingsPanel compact onChanged={() => dictation.refreshStatus()} />
        </div>
      )}

      {open &&
        narrow &&
        typeof document !== 'undefined' &&
        createPortal(
          <div
            className="haru-dictation-sheet-backdrop"
            data-testid="haru-dictation-sheet-backdrop"
            onClick={closeSettings}
          >
            <div
              ref={sheetRef}
              className="haru-dictation-popover haru-dictation-popover--sheet"
              role="dialog"
              aria-modal="true"
              aria-label="Voice input"
              data-testid="haru-dictation-sheet"
              onClick={(event) => event.stopPropagation()}
            >
              <div className="haru-dictation-popover-head">
                <span className="haru-dictation-popover-title">Voice input</span>
                <button
                  type="button"
                  className="haru-dictation-close haru-dictation-sheet-close"
                  aria-label="Close voice input settings"
                  onClick={closeSettings}
                >
                  <PhosphorIcon icon={XIcon} size={14} strokeWidth={1.8} color="currentColor" />
                </button>
              </div>
              <DictationSettingsPanel compact onChanged={() => dictation.refreshStatus()} />
            </div>
          </div>,
          document.body,
        )}
    </div>
  );
}

export function DictationStatusBar({ dictation }: { dictation: UseDictationResult }) {
  if (dictation.setupProgress) {
    return (
      <div className="haru-dictation-status" data-tone="busy" role="status" aria-live="polite">
        <Loader variant="dots" size={3} gap={2} />
        <span className="haru-dictation-status-text">
          {dictationStageLabel(dictation.setupProgress.stage)} ·{' '}
          {dictationProgressDetail(dictation.setupProgress)}
        </span>
      </div>
    );
  }

  if (dictation.phase === 'listening') {
    return (
      <div className="haru-dictation-status" data-tone="listening" role="status" aria-live="polite">
        <span className="haru-dictation-status-icon">
          <PhosphorIcon icon={MicrophoneStageIcon} size={15} strokeWidth={1.9} color="currentColor" />
        </span>
        <span className="haru-dictation-status-text">
          Listening{' '}
          <span className="haru-dictation-status-meta" aria-hidden="true">
            {formatDictationElapsed(dictation.elapsedMs)}
          </span>
          {dictation.warming && !dictation.partial && (
            <span className="haru-dictation-status-meta"> · Waking voice…</span>
          )}
        </span>
        <span className="haru-dictation-level" aria-hidden>
          {[0.5, 0.95, 0.7, 1, 0.55].map((weight, index) => (
            <i key={index} style={{ height: `${Math.max(18, Math.min(100, dictation.level * weight * 130))}%` }} />
          ))}
        </span>
        <span className="haru-dictation-status-actions">
          <button
            type="button"
            className="haru-dictation-status-action is-primary"
            title="Stop and insert the transcript (Enter)"
            onClick={dictation.stop}
          >
            Insert
          </button>
          <button
            type="button"
            className="haru-dictation-status-action"
            title="Discard this take (Esc)"
            onClick={dictation.cancel}
          >
            Cancel
          </button>
        </span>
      </div>
    );
  }

  if (dictation.phase === 'transcribing') {
    return (
      <div className="haru-dictation-status" data-tone="busy" role="status" aria-live="polite">
        <Loader variant="dots" size={3} gap={2} />
        <span className="haru-dictation-status-text">Transcribing locally…</span>
        <span className="haru-dictation-status-actions">
          <button type="button" className="haru-dictation-status-action" onClick={dictation.cancel}>
            Cancel
          </button>
        </span>
      </div>
    );
  }

  if (dictation.error) {
    const unavailable = dictation.unavailable;
    const primary =
      !dictation.status?.ready && unavailable?.action === 'hex'
        ? { label: 'Manage', run: dictation.openSettings, disabled: false }
        : !dictation.status?.ready && unavailable?.action === 'setup'
          ? { label: dictation.setupBusy ? 'Setting up…' : 'Set up', run: dictation.setup, disabled: dictation.setupBusy }
          : dictation.status?.ready
            ? { label: 'Retry', run: dictation.toggle, disabled: false }
            : null;
    return (
      <div className="haru-dictation-status" data-tone="error" role="alert">
        <span className="haru-dictation-status-icon">
          <PhosphorIcon icon={WarningCircleIcon} size={15} strokeWidth={1.9} color="currentColor" />
        </span>
        <span className="haru-dictation-status-text">{dictation.error.message}</span>
        <span className="haru-dictation-status-actions">
          {primary && (
            <button
              type="button"
              className="haru-dictation-status-action is-primary"
              onClick={primary.run}
              disabled={primary.disabled}
            >
              {primary.label}
            </button>
          )}
          <button type="button" className="haru-dictation-status-action" onClick={dictation.clearError}>
            Dismiss
          </button>
        </span>
      </div>
    );
  }

  if (dictation.warming) {
    return (
      <div className="haru-dictation-status" data-tone="busy" role="status" aria-live="polite">
        <Loader variant="dots" size={3} gap={2} />
        <span className="haru-dictation-status-text">Waking voice…</span>
      </div>
    );
  }

  if (dictation.inserted) {
    return (
      <div className="haru-dictation-status" data-tone="inserted" role="status" aria-live="polite">
        <span className="haru-dictation-status-icon">
          <PhosphorIcon icon={CheckCircleIcon} size={15} strokeWidth={1.9} color="currentColor" />
        </span>
        <span className="haru-dictation-status-text">Transcript inserted at the caret. Nothing was sent.</span>
      </div>
    );
  }

  return null;
}
