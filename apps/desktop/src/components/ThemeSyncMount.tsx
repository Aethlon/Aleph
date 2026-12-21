import { useEffect, useState } from 'react';
import { useStore } from '../store';
import { alephAuthUserId } from '../lib/api/alephTheme';
import { createThemeSyncController } from '../lib/theme/themeSync';

export interface ThemeSyncMountProps {
  /**
   * Authenticated Aleph user id. The outer auth gate can pass it directly; when
   * omitted the native `aleph_auth_status` command is read instead.
   */
  userId?: string | null;
}

/**
 * Invisible bridge that keeps the local theme and the authenticated Aleph
 * dashboard preference in sync. Mount this only inside the authenticated
 * workspace, never on the sign-in screen or in boot files.
 */
export default function ThemeSyncMount({ userId: userIdProp }: ThemeSyncMountProps = {}) {
  const [resolvedUserId, setResolvedUserId] = useState<string | null>(userIdProp ?? null);

  useEffect(() => {
    if (userIdProp !== undefined) {
      setResolvedUserId(userIdProp);
      return;
    }
    let cancelled = false;
    void alephAuthUserId()
      .then((id) => {
        if (!cancelled) setResolvedUserId(id);
      })
      .catch(() => {
        if (!cancelled) setResolvedUserId(null);
      });
    return () => {
      cancelled = true;
    };
  }, [userIdProp]);

  useEffect(() => {
    const userId = resolvedUserId?.trim();
    if (!userId) return;

    let suppressLocalChange = false;
    const controller = createThemeSyncController({
      userId,
      getLocalTheme: () => useStore.getState().theme,
      applyLocalTheme: (theme) => {
        // Adopting a dashboard preference is an internal change: it must not be
        // re-queued and PUT back to the dashboard.
        suppressLocalChange = true;
        try {
          useStore.getState().setTheme(theme);
        } finally {
          suppressLocalChange = false;
        }
      },
    });

    // `setTheme` is synchronous but a light<->dark switch writes mode and the
    // mode slot in separate `set` calls, so wait one microtask and queue only
    // the final effective theme instead of an intermediate one.
    let pendingLocalTheme: string | null = null;
    let localFlushScheduled = false;
    const flushPendingLocalTheme = () => {
      if (!localFlushScheduled) return;
      localFlushScheduled = false;
      const theme = pendingLocalTheme;
      pendingLocalTheme = null;
      if (theme !== null && !suppressLocalChange) controller.notifyLocalTheme(theme);
    };

    const unsubscribe = useStore.subscribe((state, previous) => {
      if (state.theme === previous.theme) return;
      if (suppressLocalChange) return;
      pendingLocalTheme = state.theme;
      if (!localFlushScheduled) {
        localFlushScheduled = true;
        queueMicrotask(flushPendingLocalTheme);
      }
    });

    const reconcile = () => {
      flushPendingLocalTheme();
      void controller.reconcile();
    };
    const onFocus = () => {
      reconcile();
    };
    const onVisibilityChange = () => {
      if (typeof document === 'undefined' || document.visibilityState === 'visible') {
        reconcile();
      }
    };
    const onOnline = () => {
      reconcile();
    };

    window.addEventListener('focus', onFocus);
    window.addEventListener('online', onOnline);
    document.addEventListener('visibilitychange', onVisibilityChange);

    // Login/remount: read the dashboard before writing anything local.
    void controller.reconcile();

    return () => {
      pendingLocalTheme = null;
      unsubscribe();
      window.removeEventListener('focus', onFocus);
      window.removeEventListener('online', onOnline);
      document.removeEventListener('visibilitychange', onVisibilityChange);
      controller.dispose();
    };
  }, [resolvedUserId]);

  return null;
}
