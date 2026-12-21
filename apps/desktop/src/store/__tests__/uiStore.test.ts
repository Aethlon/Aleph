import { describe, it, expect, beforeEach, vi } from 'vitest';
import { create } from 'zustand';
import { persist } from 'zustand/middleware';

// ── Types matching the store ───────────────────────────────────────────

interface Notification {
  id: string;
  message: string;
  type: 'info' | 'error' | 'success';
  expiresAt?: number;
}

interface UpdateBannerInfo {
  version: string;
  notes: string;
  date: string | null;
  forceUpdate: boolean;
}

interface UiSlice {
  theme: string;
  notifications: Notification[];
  updateAvailable: UpdateBannerInfo | null;
  dismissedUpdateVersion: string | null;
  forceUpdateVersion: string | null;
  terminalAnimatedBg: string;
  terminalBgImage: string | null;
  terminalBgImageOpacity: number;
  terminalColorScheme: string;
  crtEffect: boolean;
  frameRate: number;
  animationsSpeed: string;
  terminalFontSize: number;
  appFontSize: number;
  appZoom: number;
  setTerminalAnimatedBg: (bg: string) => void;
  setTerminalBgImage: (img: string | null) => void;
  setTerminalBgImageOpacity: (opacity: number) => void;
  setTerminalColorScheme: (scheme: string) => void;
  setCrtEffect: (flag: boolean) => void;
  setFrameRate: (rate: number) => void;
  setAnimationsSpeed: (speed: string) => void;
  setTerminalFontSize: (size: number) => void;
  setAppFontSize: (size: number) => void;
  setAppZoom: (zoom: number) => void;
  setTheme: (theme: string) => void;
  setUpdateAvailable: (info: UpdateBannerInfo | null) => void;
  dismissUpdate: () => void;
  setForceUpdateVersion: (version: string | null) => void;
  addNotification: (message: string, type: 'info' | 'error' | 'success') => void;
  removeNotification: (id: string) => void;
}

// ── Store factory (pure, no Tauri deps) ────────────────────────────────

function createUiStore() {
  return create<UiSlice>()(
    persist(
      (set, get) => ({
        theme: 'dark',
        notifications: [],
        updateAvailable: null,
        dismissedUpdateVersion: null,
        forceUpdateVersion: null,
        terminalAnimatedBg: 'nebula',
        terminalBgImage: null,
        terminalBgImageOpacity: 0.15,
        terminalColorScheme: 'default',
        crtEffect: false,
        frameRate: 16,
        animationsSpeed: 'crazy',
        terminalFontSize: 16,
        appFontSize: 16,
        appZoom: 1.0,

        setTerminalAnimatedBg: (bg: string) => set({ terminalAnimatedBg: bg }),
        setTerminalBgImage: (img: string | null) => set({ terminalBgImage: img }),
        setTerminalBgImageOpacity: (opacity: number) => set({ terminalBgImageOpacity: opacity }),
        setTerminalColorScheme: (scheme: string) => set({ terminalColorScheme: scheme }),
        setCrtEffect: (flag: boolean) => set({ crtEffect: flag }),
        setFrameRate: (rate: number) => set({ frameRate: rate }),
        setAnimationsSpeed: (speed: string) => set({ animationsSpeed: speed }),
        setTerminalFontSize: (size: number) => set({ terminalFontSize: size }),
        setAppFontSize: (size: number) => {
          if (typeof document !== 'undefined') {
            document.documentElement.style.setProperty('--font-size-base', `${size}px`);
          }
          set({ appFontSize: size });
        },
        setAppZoom: (zoom: number) => set({ appZoom: zoom }),
        setUpdateAvailable: (info: UpdateBannerInfo | null) => set({ updateAvailable: info }),
        dismissUpdate: () => {
          const info = get().updateAvailable;
          if (info) {
            set({ updateAvailable: null, dismissedUpdateVersion: info.version });
          }
        },
        setForceUpdateVersion: (version: string | null) => set({ forceUpdateVersion: version }),

        setTheme: (theme: string) => {
          if (typeof document !== 'undefined') {
            document.documentElement.className = `theme-${theme}`;
          }
          set({ theme });
        },

        addNotification: (message: string, type: 'info' | 'error' | 'success') => {
          if (get().notifications.some((n) => n.message === message && n.type === type)) return;
          const id = `${Date.now()}-${Math.random().toString(16).slice(2)}`;
          const expiresAt = Date.now() + 4000;
          set((state) => ({
            notifications: [...state.notifications, { id, message, type, expiresAt }],
          }));
          setTimeout(() => get().removeNotification(id), 4000);
        },

        removeNotification: (id: string) => {
          set((state) => ({
            notifications: state.notifications.filter((n) => n.id !== id),
          }));
        },
      }),
      {
        name: 'haru-storage-test',
        partialize: (state) => ({ theme: state.theme }),
      }
    )
  );
}

// ── Tests ──────────────────────────────────────────────────────────────

describe('UiStore – theme', () => {
  let store: ReturnType<typeof createUiStore>;

  beforeEach(() => {
    document.documentElement.className = 'theme-dark';
    store = createUiStore();
  });

  it('starts with "dark" theme by default', () => {
    expect(store.getState().theme).toBe('dark');
  });

  it('setTheme updates the theme state', () => {
    store.getState().setTheme('light');
    expect(store.getState().theme).toBe('light');
  });

  it('setTheme applies class to documentElement', () => {
    store.getState().setTheme('nord');
    expect(document.documentElement.className).toContain('theme-nord');
  });

  it('setTheme replaces existing theme class', () => {
    store.getState().setTheme('dracula');
    store.getState().setTheme('nord');
    expect(document.documentElement.className).toContain('theme-nord');
    expect(document.documentElement.className).not.toContain('theme-dracula');
  });
});

describe('UiStore – notifications', () => {
  let store: ReturnType<typeof createUiStore>;

  beforeEach(() => {
    vi.useFakeTimers();
    store = createUiStore();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it('starts with empty notifications', () => {
    expect(store.getState().notifications).toHaveLength(0);
  });

  it('addNotification adds a notification', () => {
    store.getState().addNotification('test message', 'info');
    expect(store.getState().notifications).toHaveLength(1);
    expect(store.getState().notifications[0].message).toBe('test message');
    expect(store.getState().notifications[0].type).toBe('info');
  });

  it('collapses a duplicate while visible and allows it again after removal', () => {
    store.getState().addNotification('indexing failed', 'error');
    store.getState().addNotification('indexing failed', 'error');
    expect(store.getState().notifications).toHaveLength(1);

    const id = store.getState().notifications[0].id;
    store.getState().removeNotification(id);
    store.getState().addNotification('indexing failed', 'error');
    expect(store.getState().notifications).toHaveLength(1);
  });

  it('addNotification assigns an id and expiresAt', () => {
    store.getState().addNotification('test', 'success');
    const n = store.getState().notifications[0];
    expect(n.id).toBeTruthy();
    expect(n.expiresAt).toBeGreaterThan(Date.now());
  });

  it('auto-removes notification after 4 seconds', () => {
    store.getState().addNotification('auto-remove', 'error');
    expect(store.getState().notifications).toHaveLength(1);
    vi.advanceTimersByTime(4000);
    expect(store.getState().notifications).toHaveLength(0);
  });

  it('removeNotification removes by id', () => {
    store.getState().addNotification('first', 'info');
    store.getState().addNotification('second', 'info');
    const id = store.getState().notifications[0].id;
    store.getState().removeNotification(id);
    expect(store.getState().notifications).toHaveLength(1);
    expect(store.getState().notifications[0].message).toBe('second');
  });

  it('removeNotification is safe with non-existent id', () => {
    store.getState().addNotification('first', 'info');
    store.getState().removeNotification('non-existent-id');
    expect(store.getState().notifications).toHaveLength(1);
  });

  it('multiple notifications auto-remove correctly', () => {
    store.getState().addNotification('first', 'info');
    store.getState().addNotification('second', 'success');
    expect(store.getState().notifications).toHaveLength(2);
    vi.advanceTimersByTime(4000);
    expect(store.getState().notifications).toHaveLength(0);
  });
});

// ── New test sections ──────────────────────────────────────────────────

describe('UiStore – terminal background', () => {
  let store: ReturnType<typeof createUiStore>;

  beforeEach(() => {
    store = createUiStore();
  });

  it('terminalAnimatedBg defaults to nebula', () => {
    expect(store.getState().terminalAnimatedBg).toBe('nebula');
  });

  it('setTerminalAnimatedBg updates background choice', () => {
    store.getState().setTerminalAnimatedBg('matrix');
    expect(store.getState().terminalAnimatedBg).toBe('matrix');
    store.getState().setTerminalAnimatedBg('cyber-grid');
    expect(store.getState().terminalAnimatedBg).toBe('cyber-grid');
  });

  it('setTerminalAnimatedBg accepts all options', () => {
    const options = ['nebula', 'cyber-grid', 'silk', 'matrix', 'aurora', 'space-dust', 'none'];
    options.forEach((opt) => {
      store.getState().setTerminalAnimatedBg(opt);
      expect(store.getState().terminalAnimatedBg).toBe(opt);
    });
  });

  it('terminalBgImage defaults to null', () => {
    expect(store.getState().terminalBgImage).toBeNull();
  });

  it('setTerminalBgImage sets image path', () => {
    store.getState().setTerminalBgImage('/path/to/image.png');
    expect(store.getState().terminalBgImage).toBe('/path/to/image.png');
  });

  it('setTerminalBgImage sets to null', () => {
    store.getState().setTerminalBgImage('/img.png');
    store.getState().setTerminalBgImage(null);
    expect(store.getState().terminalBgImage).toBeNull();
  });

  it('terminalBgImageOpacity defaults to 0.15', () => {
    expect(store.getState().terminalBgImageOpacity).toBe(0.15);
  });

  it('setTerminalBgImageOpacity sets within [0,1]', () => {
    store.getState().setTerminalBgImageOpacity(0.5);
    expect(store.getState().terminalBgImageOpacity).toBe(0.5);
    store.getState().setTerminalBgImageOpacity(0);
    expect(store.getState().terminalBgImageOpacity).toBe(0);
    store.getState().setTerminalBgImageOpacity(1);
    expect(store.getState().terminalBgImageOpacity).toBe(1);
  });
});

describe('UiStore – terminal color scheme', () => {
  let store: ReturnType<typeof createUiStore>;

  beforeEach(() => {
    store = createUiStore();
  });

  it('terminalColorScheme defaults to default', () => {
    expect(store.getState().terminalColorScheme).toBe('default');
  });

  it('setTerminalColorScheme changes scheme', () => {
    store.getState().setTerminalColorScheme('monokai');
    expect(store.getState().terminalColorScheme).toBe('monokai');
    store.getState().setTerminalColorScheme('solarized');
    expect(store.getState().terminalColorScheme).toBe('solarized');
    store.getState().setTerminalColorScheme('purple-haze');
    expect(store.getState().terminalColorScheme).toBe('purple-haze');
    store.getState().setTerminalColorScheme('green-teal');
    expect(store.getState().terminalColorScheme).toBe('green-teal');
  });
});

describe('UiStore – CRT effect', () => {
  let store: ReturnType<typeof createUiStore>;

  beforeEach(() => {
    store = createUiStore();
  });

  it('crtEffect defaults to false', () => {
    expect(store.getState().crtEffect).toBe(false);
  });

  it('setCrtEffect toggles on/off', () => {
    store.getState().setCrtEffect(true);
    expect(store.getState().crtEffect).toBe(true);
    store.getState().setCrtEffect(false);
    expect(store.getState().crtEffect).toBe(false);
  });
});

describe('UiStore – frameRate', () => {
  let store: ReturnType<typeof createUiStore>;

  beforeEach(() => {
    store = createUiStore();
  });

  it('frameRate defaults to 16', () => {
    expect(store.getState().frameRate).toBe(16);
  });

  it('setFrameRate updates rate', () => {
    const rates = [30, 60, 120, 240];
    rates.forEach((rate) => {
      store.getState().setFrameRate(rate);
      expect(store.getState().frameRate).toBe(rate);
    });
  });
});

describe('UiStore – animationsSpeed', () => {
  let store: ReturnType<typeof createUiStore>;

  beforeEach(() => {
    store = createUiStore();
  });

  it('animationsSpeed defaults to crazy', () => {
    expect(store.getState().animationsSpeed).toBe('crazy');
  });

  it('setAnimationsSpeed adjusts speed', () => {
    store.getState().setAnimationsSpeed('smooth');
    expect(store.getState().animationsSpeed).toBe('smooth');
    store.getState().setAnimationsSpeed('none');
    expect(store.getState().animationsSpeed).toBe('none');
    store.getState().setAnimationsSpeed('crazy');
    expect(store.getState().animationsSpeed).toBe('crazy');
  });
});

describe('UiStore – font sizes', () => {
  let store: ReturnType<typeof createUiStore>;

  beforeEach(() => {
    store = createUiStore();
  });

  it('terminalFontSize defaults to 16', () => {
    expect(store.getState().terminalFontSize).toBe(16);
  });

  it('setTerminalFontSize updates size', () => {
    store.getState().setTerminalFontSize(20);
    expect(store.getState().terminalFontSize).toBe(20);
  });

  it('appFontSize defaults to 16', () => {
    expect(store.getState().appFontSize).toBe(16);
  });

  it('setAppFontSize updates size and CSS variable', () => {
    store.getState().setAppFontSize(18);
    expect(store.getState().appFontSize).toBe(18);
    expect(document.documentElement.style.getPropertyValue('--font-size-base')).toBe('18px');
  });
});

describe('UiStore – appZoom', () => {
  let store: ReturnType<typeof createUiStore>;

  beforeEach(() => {
    store = createUiStore();
  });

  it('appZoom defaults to 1.0', () => {
    expect(store.getState().appZoom).toBe(1.0);
  });

  it('setAppZoom within reasonable range', () => {
    store.getState().setAppZoom(1.5);
    expect(store.getState().appZoom).toBe(1.5);
    store.getState().setAppZoom(0.5);
    expect(store.getState().appZoom).toBe(0.5);
    store.getState().setAppZoom(2.0);
    expect(store.getState().appZoom).toBe(2.0);
  });
});

describe('UiStore – update banner', () => {
  let store: ReturnType<typeof createUiStore>;

  beforeEach(() => {
    store = createUiStore();
  });

  it('updateAvailable defaults to null', () => {
    expect(store.getState().updateAvailable).toBeNull();
  });

  it('setUpdateAvailable sets update info', () => {
    const info: UpdateBannerInfo = {
      version: '2.0.0',
      notes: 'Major update',
      date: '2024-06-01',
      forceUpdate: false,
    };
    store.getState().setUpdateAvailable(info);
    expect(store.getState().updateAvailable).toEqual(info);
  });

  it('dismissUpdate clears updateAvailable and sets dismissed version', () => {
    const info: UpdateBannerInfo = {
      version: '2.0.0',
      notes: 'Update available',
      date: null,
      forceUpdate: false,
    };
    store.getState().setUpdateAvailable(info);
    store.getState().dismissUpdate();
    expect(store.getState().updateAvailable).toBeNull();
    expect(store.getState().dismissedUpdateVersion).toBe('2.0.0');
  });

  it('dismissUpdate is safe when no update available', () => {
    expect(() => store.getState().dismissUpdate()).not.toThrow();
    expect(store.getState().dismissedUpdateVersion).toBeNull();
  });

  it('forceUpdateVersion defaults to null', () => {
    expect(store.getState().forceUpdateVersion).toBeNull();
  });

  it('setForceUpdateVersion sets version', () => {
    store.getState().setForceUpdateVersion('3.0.0');
    expect(store.getState().forceUpdateVersion).toBe('3.0.0');
    store.getState().setForceUpdateVersion(null);
    expect(store.getState().forceUpdateVersion).toBeNull();
  });
});
