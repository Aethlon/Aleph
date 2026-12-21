import { cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { DictationStatus } from '../../../lib/api/dictation';
import type { UseDictationResult } from '../useDictation';

const baseStatus = vi.hoisted((): DictationStatus => ({
  engine: 'hex',
  engine_version: '1.0.0',
  model_name: 'Parakeet Unified EN 0.6B',
  quantization: 'int8',
  ready: true,
  runtime_present: true,
  model_present: true,
  setup_supported: true,
  capture_supported: true,
  privacy: 'local',
  install_dir: 'C:/Users/me/.haru/dictation',
  engine_path: 'C:/hex/bin/hex.com',
  model_path: 'C:/Users/me/.haru/dictation/parakeet',
  model_download_bytes: 501_350_460,
  reason: null,
  partial_enabled: true,
  ghost_text_enabled: true,
  mic_device: null,
  shortcut: 'Ctrl+Shift+Space',
  legacy_whisper_bytes: 0,
  engine_choice: 'auto',
  active_engine: 'hex',
  builtin_ready: true,
  hex_available: true,
  hex_path: 'C:/hex/bin/hex.com',
  hex_version: '3.8.1',
  hex_model: 'parakeet_unified_en',
}));

vi.mock('../../../lib/api/dictation', () => ({
  dictationStatus: vi.fn(),
  dictationSetup: vi.fn(),
  dictationUpdate: vi.fn(),
  dictationRemove: vi.fn(),
  dictationRemoveLegacyWhisper: vi.fn(),
  dictationSaveSettings: vi.fn(),
  dictationHexModels: vi.fn(),
  dictationHexManage: vi.fn(),
  onDictationSetupProgress: vi.fn().mockResolvedValue(() => {}),
}));

import {
  dictationHexModels,
  dictationStatus,
} from '../../../lib/api/dictation';
import { DictationButton } from '../DictationControls';

function makeDictation(overrides: Partial<UseDictationResult> = {}): UseDictationResult {
  const noop = () => {};
  return {
    phase: 'idle',
    engineState: 'ready',
    unavailable: null,
    error: null,
    status: baseStatus,
    statusLoading: false,
    setupProgress: null,
    setupBusy: false,
    level: 0,
    elapsedMs: 0,
    inserted: false,
    partial: '',
    warming: false,
    active: false,
    settingsOpen: true,
    shortcutLabel: 'Ctrl+Shift+Space',
    toggle: noop,
    start: noop,
    stop: noop,
    cancel: noop,
    clearError: noop,
    setup: noop,
    update: noop,
    remove: noop,
    removeLegacyWhisper: noop,
    manageHex: noop,
    saveSettings: vi.fn().mockResolvedValue(null),
    warm: noop,
    refreshStatus: noop,
    openSettings: noop,
    closeSettings: vi.fn(),
    ...overrides,
  };
}

function setWidth(width: number) {
  Object.defineProperty(window, 'innerWidth', {
    configurable: true,
    writable: true,
    value: width,
  });
  window.dispatchEvent(new Event('resize'));
}

describe('DictationButton settings host', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(dictationStatus).mockResolvedValue(baseStatus);
    vi.mocked(dictationHexModels).mockResolvedValue({
      path: 'C:/hex/bin/hex.com',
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
      ],
      error: null,
    });
  });

  afterEach(() => {
    cleanup();
    setWidth(1024);
  });

  it('hosts the panel in a bottom sheet at phone width with every control reachable', async () => {
    setWidth(390);
    render(<DictationButton dictation={makeDictation()} />);

    const sheet = await screen.findByTestId('haru-dictation-sheet');
    expect(sheet).toHaveClass('haru-dictation-popover--sheet');
    expect(sheet).toHaveAttribute('aria-modal', 'true');
    // Desktop anchored positioning is not used for the sheet host.
    expect(screen.queryByTestId('haru-dictation-sheet-backdrop')).not.toBeNull();

    // Hex status, engine choice, the Hex model list and the mic test all
    // render inside the sheet at 390px.
    expect(await screen.findByText(/Active engine · runs on this device/)).toBeInTheDocument();
    expect(screen.getByRole('radio', { name: /Hex/ })).toBeInTheDocument();
    expect(screen.getByRole('radio', { name: /Built-in Parakeet/ })).toBeInTheDocument();
    expect(await screen.findByRole('combobox', { name: 'Hex model' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Test mic' })).toBeInTheDocument();
    expect(sheet.querySelector('.haru-dictation-panel')).not.toBeNull();
    expect(
      screen.getByRole('button', { name: 'Close voice input settings' }),
    ).toBeInTheDocument();
  });

  it('closes the sheet from the backdrop, the close button and Escape', async () => {
    setWidth(390);
    const closeSettings = vi.fn();
    const user = userEvent.setup();
    render(<DictationButton dictation={makeDictation({ closeSettings })} />);
    await screen.findByTestId('haru-dictation-sheet');

    await user.click(screen.getByTestId('haru-dictation-sheet-backdrop'));
    expect(closeSettings).toHaveBeenCalled();

    closeSettings.mockClear();
    await user.click(screen.getByRole('button', { name: 'Close voice input settings' }));
    expect(closeSettings).toHaveBeenCalledTimes(1);

    closeSettings.mockClear();
    await user.keyboard('{Escape}');
    await waitFor(() => expect(closeSettings).toHaveBeenCalledTimes(1));
  });

  it('keeps the anchored popover at desktop width', async () => {
    setWidth(1280);
    render(<DictationButton dictation={makeDictation()} />);

    const popover = await screen.findByRole('dialog', { name: 'Voice input' });
    expect(popover).toHaveClass('haru-dictation-popover');
    expect(popover).not.toHaveClass('haru-dictation-popover--sheet');
    expect(screen.queryByTestId('haru-dictation-sheet')).toBeNull();
    expect(screen.queryByTestId('haru-dictation-sheet-backdrop')).toBeNull();
  });
});
