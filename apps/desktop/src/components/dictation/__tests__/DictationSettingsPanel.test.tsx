import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { DictationStatus } from '../../../lib/api/dictation';

const baseStatus = vi.hoisted((): DictationStatus => ({
  engine: 'sherpa-onnx',
  engine_version: '2.0.3',
  model_name: 'Parakeet Unified EN 0.6B',
  quantization: 'int8',
  ready: false,
  runtime_present: false,
  model_present: false,
  setup_supported: true,
  capture_supported: true,
  privacy: 'local',
  install_dir: 'C:/Users/me/.haru/dictation',
  engine_path: null,
  model_path: 'C:/Users/me/.haru/dictation/parakeet',
  model_download_bytes: 501_350_460,
  reason: 'runtime_missing',
  partial_enabled: true,
  ghost_text_enabled: true,
  mic_device: null,
  shortcut: 'Ctrl+Shift+Space',
  legacy_whisper_bytes: 0,
  engine_choice: 'auto',
  active_engine: 'builtin',
  builtin_ready: false,
  hex_available: false,
  hex_path: null,
  hex_version: null,
  hex_model: 'parakeet_unified_en',
}));

vi.mock('../../../lib/api/dictation', () => ({
  dictationStatus: vi.fn(),
  dictationSetup: vi.fn(),
  dictationUpdate: vi.fn(),
  dictationRemove: vi.fn(),
  dictationRemoveLegacyWhisper: vi.fn(),
  dictationSaveSettings: vi.fn(),
  dictationHexModels: vi.fn().mockResolvedValue({ path: null, version: null, models: [], error: null }),
  dictationHexManage: vi.fn(),
  onDictationSetupProgress: vi.fn().mockResolvedValue(() => {}),
}));

import {
  dictationHexModels,
  dictationRemove,
  dictationSaveSettings,
  dictationSetup,
  dictationStatus,
} from '../../../lib/api/dictation';
import { DictationSettingsPanel } from '../DictationSettingsPanel';

describe('DictationSettingsPanel', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('installs only after the explicit button press', async () => {
    vi.mocked(dictationStatus).mockResolvedValue(baseStatus);
    vi.mocked(dictationSetup).mockResolvedValue(baseStatus);
    render(<DictationSettingsPanel />);
    const install = await screen.findByRole('button', { name: /Install Parakeet/i });
    expect(dictationSetup).not.toHaveBeenCalled();
    await userEvent.click(install);
    expect(dictationSetup).toHaveBeenCalledTimes(1);
  });

  it('asks for confirmation before removing an installed model', async () => {
    const ready: DictationStatus = {
      ...baseStatus,
      ready: true,
      runtime_present: true,
      model_present: true,
      builtin_ready: true,
      reason: null,
      engine_path: 'C:/Users/me/.haru/dictation/sherpa/bin/sherpa-onnx-c-api.dll',
    };
    vi.mocked(dictationStatus).mockResolvedValue(ready);
    vi.mocked(dictationRemove).mockResolvedValue({ ...ready, ready: false });
    render(<DictationSettingsPanel />);
    await userEvent.click(await screen.findByRole('button', { name: 'Remove' }));
    expect(dictationRemove).not.toHaveBeenCalled();
    const group = screen.getByRole('group', { name: 'Confirm remove' });
    expect(group.textContent).toContain('Remove 501 MB?');
    await userEvent.click(screen.getByRole('button', { name: 'Keep' }));
    expect(screen.queryByRole('group', { name: 'Confirm remove' })).toBeNull();

    await userEvent.click(screen.getByRole('button', { name: 'Remove' }));
    const confirm = screen.getByRole('group', { name: 'Confirm remove' });
    await userEvent.click(confirm.querySelector('button') as HTMLButtonElement);
    await waitFor(() => expect(dictationRemove).toHaveBeenCalledTimes(1));
  });

  it('persists the partial and ghost toggles through the settings command', async () => {
    vi.mocked(dictationStatus).mockResolvedValue({ ...baseStatus, ready: true, runtime_present: true, model_present: true, reason: null });
    vi.mocked(dictationSaveSettings).mockResolvedValue({
      partial_enabled: false,
      ghost_text_enabled: true,
      mic_device: null,
      shortcut: 'Ctrl+Shift+Space',
      engine: 'auto',
      hex_path: null,
      hex_model: 'parakeet_unified_en',
    });
    render(<DictationSettingsPanel />);
    const toggle = await screen.findByRole('switch', { name: 'Live partial transcription' });
    await userEvent.click(toggle);
    expect(dictationSaveSettings).toHaveBeenCalledWith({ partial_enabled: false });
  });

  it('offers an explicit cleanup when old whisper files exist', async () => {
    vi.mocked(dictationStatus).mockResolvedValue({ ...baseStatus, legacy_whisper_bytes: 147_000_000 });
    render(<DictationSettingsPanel />);
    expect(await screen.findByText(/Old whisper\.cpp voice files/i)).toBeTruthy();
  });

  it('persists the engine choice', async () => {
    vi.mocked(dictationStatus).mockResolvedValue(baseStatus);
    vi.mocked(dictationSaveSettings).mockResolvedValue({
      partial_enabled: true,
      ghost_text_enabled: true,
      mic_device: null,
      shortcut: 'Ctrl+Shift+Space',
      engine: 'builtin',
      hex_path: null,
      hex_model: 'parakeet_unified_en',
    });
    render(<DictationSettingsPanel />);
    await userEvent.click(await screen.findByRole('radio', { name: /Built-in Parakeet/i }));
    expect(dictationSaveSettings).toHaveBeenCalledWith({ engine: 'builtin' });
  });

  it('lists the speech models Hex already has installed', async () => {
    vi.mocked(dictationStatus).mockResolvedValue({
      ...baseStatus,
      engine: 'hex',
      engine_choice: 'hex',
      active_engine: 'hex',
      hex_available: true,
      hex_path: 'C:/Users/me/AppData/Roaming/hex/bin/hex.com',
      hex_version: '3.8.1',
      ready: true,
      reason: null,
    });
    vi.mocked(dictationHexModels).mockResolvedValue({
      path: 'C:/Users/me/AppData/Roaming/hex/bin/hex.com',
      version: '3.8.1',
      models: [
        {
          id: 'parakeet_unified_en',
          name: 'Parakeet Unified English',
          installed: true,
          selected: true,
          size: '731 MB',
          languages: ['en'],
        },
        {
          id: 'parakeet_v3',
          name: 'Parakeet v3',
          installed: false,
          selected: false,
          size: '739 MB',
          languages: ['en', 'de'],
        },
      ],
      error: null,
    });
    render(<DictationSettingsPanel />);
    expect(await screen.findByRole('option', { name: /Parakeet Unified English/i })).toBeTruthy();
    expect(screen.queryByRole('option', { name: /Parakeet v3/i })).toBeNull();
  });

  it('explains when Hex is selected but not found', async () => {
    vi.mocked(dictationStatus).mockResolvedValue({
      ...baseStatus,
      engine_choice: 'hex',
      active_engine: 'hex',
      hex_available: false,
      reason: 'hex_missing',
    });
    render(<DictationSettingsPanel />);
    expect(await screen.findByText(/Hex not found\. Install Hex/i)).toBeTruthy();
    expect(screen.getByRole('button', { name: /Manage in Hex/i }).hasAttribute('disabled')).toBe(true);
  });

  it('runs a bounded microphone test and releases the stream', async () => {
    vi.mocked(dictationStatus).mockResolvedValue(baseStatus);
    const track = { stop: vi.fn() };
    Object.defineProperty(navigator, 'mediaDevices', {
      configurable: true,
      value: {
        enumerateDevices: vi.fn().mockResolvedValue([]),
        getUserMedia: vi.fn().mockResolvedValue({ getTracks: () => [track] }),
      },
    });
    const analyser = {
      fftSize: 1024,
      connect: vi.fn(),
      disconnect: vi.fn(),
      getByteTimeDomainData: vi.fn(),
    };
    const context = {
      createMediaStreamSource: vi.fn(() => ({ connect: vi.fn(), disconnect: vi.fn() })),
      createAnalyser: vi.fn(() => analyser),
      resume: vi.fn().mockResolvedValue(undefined),
      close: vi.fn().mockResolvedValue(undefined),
    };
    Object.defineProperty(window, 'AudioContext', {
      configurable: true,
      value: function FakeAudioContext() {
        return context;
      },
    });

    render(<DictationSettingsPanel />);
    await userEvent.click(await screen.findByRole('button', { name: 'Test mic' }));
    await waitFor(() => expect(navigator.mediaDevices.getUserMedia).toHaveBeenCalledTimes(1));
    await userEvent.click(await screen.findByRole('button', { name: 'Stop test' }));
    expect(track.stop).toHaveBeenCalled();
    expect(context.close).toHaveBeenCalled();
  });
});
