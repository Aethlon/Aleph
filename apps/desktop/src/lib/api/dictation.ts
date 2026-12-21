import { invoke, listen, type UnlistenFn } from '../transport';

/**
 * Dictation is local-only. Two local engines share this contract: Hex (an
 * external MIT-licensed local speech engine, preferred when installed) and the
 * built-in sherpa-onnx runtime with the Parakeet Unified EN 0.6B int8 model.
 * The webview only sends 16 kHz mono PCM and receives text. No transcript or
 * audio is written to telemetry.
 */
export type DictationReason =
  | 'runtime_missing'
  | 'model_missing'
  | 'model_invalid'
  | 'unsupported_platform'
  | 'hex_missing'
  | null;

export type DictationEngineChoice = 'auto' | 'hex' | 'builtin';
export type DictationActiveEngine = 'hex' | 'builtin';

export interface DictationStatus {
  engine: string;
  engine_version: string;
  model_name: string;
  quantization: string;
  ready: boolean;
  runtime_present: boolean;
  model_present: boolean;
  setup_supported: boolean;
  capture_supported: boolean;
  privacy: 'local';
  install_dir: string;
  engine_path: string | null;
  model_path: string;
  model_download_bytes: number;
  reason: DictationReason;
  /** Persisted user settings, mirrored here so one call renders the whole card. */
  partial_enabled: boolean;
  ghost_text_enabled: boolean;
  mic_device: string | null;
  shortcut: string;
  /** Bytes of a pre-Parakeet whisper.cpp install, offered for explicit cleanup. */
  legacy_whisper_bytes: number;
  /** Persisted engine choice; `auto` means Hex when installed. */
  engine_choice: DictationEngineChoice;
  active_engine: DictationActiveEngine;
  /** The built-in Parakeet runtime and model are both usable. */
  builtin_ready: boolean;
  hex_available: boolean;
  hex_path: string | null;
  hex_version: string | null;
  hex_model: string;
}

export interface DictationSettings {
  partial_enabled: boolean;
  ghost_text_enabled: boolean;
  mic_device: string | null;
  shortcut: string;
  engine: DictationEngineChoice;
  hex_path: string | null;
  hex_model: string;
}

export interface HexModelInfo {
  id: string;
  name: string;
  installed: boolean;
  selected: boolean;
  size: string;
  languages: string[];
}

export interface HexModelCatalog {
  path: string | null;
  version: string | null;
  models: HexModelInfo[];
  error: string | null;
}

export interface DictationTranscript {
  text: string;
  duration_ms: number;
  no_speech: boolean;
  engine: string;
  latency_ms: number;
}

export interface DictationPartialEvent {
  take: number;
  seq: number;
  text: string;
  latency_ms: number;
  dropped: boolean;
}

export interface DictationWarmup {
  warmed: boolean;
  warmup_ms: number;
}

export interface DictationSetupProgress {
  stage: 'runtime' | 'model' | 'verify' | 'done';
  received: number;
  total: number;
}

export function dictationStatus(): Promise<DictationStatus> {
  return invoke<DictationStatus>('dictation_status');
}

export function dictationSetup(): Promise<DictationStatus> {
  return invoke<DictationStatus>('dictation_setup');
}

export function dictationUpdate(): Promise<DictationStatus> {
  return invoke<DictationStatus>('dictation_update');
}

export function dictationRemove(): Promise<DictationStatus> {
  return invoke<DictationStatus>('dictation_remove');
}

export function dictationRemoveLegacyWhisper(): Promise<DictationStatus> {
  return invoke<DictationStatus>('dictation_remove_legacy_whisper');
}

export function dictationSaveSettings(settings: Partial<DictationSettings>): Promise<DictationSettings> {
  return invoke<DictationSettings>('dictation_save_settings', { settings });
}

export function dictationHexModels(): Promise<HexModelCatalog> {
  return invoke<HexModelCatalog>('dictation_hex_models');
}

/** Opens Hex's own model manager; the only place Hex models are installed. */
export function dictationHexManage(): Promise<void> {
  return invoke<void>('dictation_hex_manage');
}

export function dictationWarm(): Promise<DictationWarmup> {
  return invoke<DictationWarmup>('dictation_warm');
}

export function dictationTranscribe(pcmBase64: string, sampleRate = 16_000): Promise<DictationTranscript> {
  return invoke<DictationTranscript>('dictation_transcribe', { pcmBase64, sampleRate });
}

export function dictationPartial(
  pcmBase64: string,
  seq: number,
  take: number,
  sampleRate = 16_000,
): Promise<DictationPartialEvent> {
  return invoke<DictationPartialEvent>('dictation_partial', { pcmBase64, sampleRate, seq, take });
}

export function dictationCancel(): Promise<void> {
  return invoke<void>('dictation_cancel');
}

let permissionAttach: Promise<void> | null = null;

/**
 * WebView2 denies media capture unless the host answers PermissionRequested.
 * The Rust shim grants microphone access only to this webview's own origin.
 * Memoise it per webview document so repeated starts do not stack handlers;
 * a recreated window gets a fresh module and re-attaches.
 */
export function dictationAttachPermissions(): Promise<void> {
  if (!permissionAttach) {
    permissionAttach = invoke<void>('dictation_attach_permissions').catch((error) => {
      permissionAttach = null;
      throw error;
    });
  }
  return permissionAttach;
}

export async function onDictationSetupProgress(
  handler: (progress: DictationSetupProgress) => void,
): Promise<UnlistenFn> {
  return listen<DictationSetupProgress>('dictation.setup.progress', (progress) => handler(progress));
}

export async function onDictationPartial(
  handler: (partial: DictationPartialEvent) => void,
): Promise<UnlistenFn> {
  return listen<DictationPartialEvent>('dictation.partial', (partial) => handler(partial));
}
