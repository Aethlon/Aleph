import * as Linking from 'expo-linking';
import { Stack, usePathname, useRouter, type ErrorBoundaryProps } from 'expo-router';
import { StatusBar } from 'expo-status-bar';
import React, { useEffect, useRef } from 'react';
import {
  Animated,
  PanResponder,
  Pressable,
  StyleSheet,
  Text,
  TouchableOpacity,
  View,
  useColorScheme,
  useWindowDimensions,
} from 'react-native';
import { GestureHandlerRootView } from 'react-native-gesture-handler';
import { SafeAreaProvider } from 'react-native-safe-area-context';
import { DrawerOverlay, drawerWidthFor } from '../src/components/DrawerOverlay';
import { ModelSheet } from '../src/components/ModelSheet';
import { parseAlephDeepLink } from '../src/lib/alephConfig';
import { AuthScreen } from '../src/screens/AuthScreen';
import { useAlephStore } from '../src/store/useAlephStore';
import { useAppStore } from '../src/store/useAppStore';
import { useThemePreference } from '../src/theme/tokens';

export const unstable_settings = {
  anchor: 'remote-devices',
};

export default function RootLayout() {
  const router = useRouter();
  const pathname = usePathname();
  const init = useAppStore((s) => s.init);
  const hydrated = useAppStore((s) => s.hydrated);
  const alephInit = useAlephStore((s) => s.init);
  const alephHydrated = useAlephStore((s) => s.hydrated);
  const session = useAlephStore((s) => s.session);
  const pendingLinkCode = useAlephStore((s) => s.pendingLinkCode);
  const setPendingLinkCode = useAlephStore((s) => s.setPendingLinkCode);
  const themeMode = useAppStore((s) => s.themeMode);
  const theme = useThemePreference(themeMode);
  const drawerOpen = useAppStore((s) => s.drawerOpen);
  const setDrawerOpen = useAppStore((s) => s.setDrawerOpen);
  const { width: windowWidth } = useWindowDimensions();
  const drawerWidth = drawerWidthFor(windowWidth);
  const contentOffset = useRef(new Animated.Value(0)).current;

  const ready = hydrated && alephHydrated;
  const authenticated = Boolean(session);

  // The sidebar lives UNDER the message screen: opening slides the whole
  // message content right, over the fixed sidebar layer, revealing it.
  useEffect(() => {
    Animated.timing(contentOffset, {
      toValue: drawerOpen ? drawerWidth : 0,
      duration: 240,
      useNativeDriver: true,
    }).start();
  }, [drawerOpen, drawerWidth, contentOffset]);

  // Edge swipe: drag from the left edge rightward to pull the message
  // screen over the sidebar; drag back left to close. Follows the finger.
  const drawerOpenRef = useRef(drawerOpen);
  drawerOpenRef.current = drawerOpen;
  const drawerWidthRef = useRef(drawerWidth);
  drawerWidthRef.current = drawerWidth;
  const edgePan = useRef(
    PanResponder.create({
      // Never claim a gesture while the drawer is open: the strip must not
      // intercept touches meant for the revealed sidebar (or the scrim).
      // It is also unmounted while open (see render below); this guards the
      // frame where state has flipped but the old handlers are still live.
      onMoveShouldSetPanResponder: (_e, g) =>
        !drawerOpenRef.current &&
        Math.abs(g.dx) > 12 &&
        Math.abs(g.dx) > Math.abs(g.dy) * 1.5,
      onPanResponderMove: (_e, g) => {
        const width = drawerWidthRef.current;
        const base = drawerOpenRef.current ? width : 0;
        const next = Math.min(width, Math.max(0, base + g.dx));
        contentOffset.setValue(next);
      },
      onPanResponderRelease: (_e, g) => {
        const width = drawerWidthRef.current;
        const base = drawerOpenRef.current ? width : 0;
        const current = Math.min(width, Math.max(0, base + g.dx));
        const open = current > width / 3;
        Animated.timing(contentOffset, {
          toValue: open ? width : 0,
          duration: 180,
          useNativeDriver: true,
        }).start();
        if (drawerOpenRef.current !== open) setDrawerOpen(open);
      },
      onPanResponderTerminate: (_e, g) => {
        const width = drawerWidthRef.current;
        const base = drawerOpenRef.current ? width : 0;
        const current = Math.min(width, Math.max(0, base + g.dx));
        const open = current > width / 3;
        Animated.timing(contentOffset, {
          toValue: open ? width : 0,
          duration: 180,
          useNativeDriver: true,
        }).start();
        if (drawerOpenRef.current !== open) setDrawerOpen(open);
      },
    })
  ).current;

  const incomingUrl = Linking.useURL();
  const lastHandledUrl = useRef<string | null>(null);

  useEffect(() => {
    void init();
    void alephInit();
  }, [init, alephInit]);

  // Deep links only translate `aleph://link?code=XXXX-XXXX`. Anything else is
  // rejected; no arbitrary URL or legacy pairing payload is accepted.
  useEffect(() => {
    if (!incomingUrl || incomingUrl === lastHandledUrl.current) return;
    const parsed = parseAlephDeepLink(incomingUrl);
    if (!parsed) return;
    lastHandledUrl.current = incomingUrl;
    setPendingLinkCode(parsed.code);
  }, [incomingUrl, setPendingLinkCode]);

  // Auth gate: signed-out users only see the auth screen. Once signed in, land
  // on the linked-devices screen (or the pending linking approval screen).
  useEffect(() => {
    if (!ready || !authenticated) {
      if (drawerOpen) setDrawerOpen(false);
      return;
    }
    if (pendingLinkCode) {
      const code = pendingLinkCode;
      setPendingLinkCode(null);
      router.replace({ pathname: '/link', params: { code } });
      return;
    }
    if (pathname === '/' || pathname === '/auth' || pathname === '/pair') {
      router.replace('/remote-devices');
    }
  }, [
    ready,
    authenticated,
    pendingLinkCode,
    pathname,
    router,
    setPendingLinkCode,
    drawerOpen,
    setDrawerOpen,
  ]);

  return (
    <GestureHandlerRootView style={styles.flex}>
      <SafeAreaProvider>
        <View style={[styles.flex, { backgroundColor: theme.bgDeep }]}>
          <StatusBar style={theme.mode === 'dark' ? 'light' : 'dark'} />
          {!ready ? (
            <View style={styles.flex} />
          ) : (
            <>
              {/* Keep the navigator mounted through auth transitions. Mounting
                  it only after sign-in raced the post-login replace with the
                  root redirect and could close the release app on device. */}
              {authenticated ? (
                <View
                  style={[styles.drawerLayer, { width: drawerWidth }]}
                  pointerEvents="box-none"
                >
                  <DrawerOverlay theme={theme} />
                </View>
              ) : null}
              <Animated.View
                style={[
                  styles.content,
                  {
                    zIndex: 3,
                    elevation: 3,
                    transform: [{ translateX: contentOffset }],
                  },
                ]}
              >
                <Stack
                  screenOptions={{
                    headerShown: false,
                    contentStyle: { backgroundColor: theme.bgDeep },
                    animation: 'slide_from_right',
                  }}
                >
                  <Stack.Screen name="remote-devices" options={{ animation: 'none' }} />
                  <Stack.Screen name="console" />
                  <Stack.Screen
                    name="link"
                    options={{ presentation: 'modal', animation: 'slide_from_bottom' }}
                  />
                  <Stack.Screen name="auth" options={{ animation: 'none' }} />
                  <Stack.Screen name="(tabs)" options={{ animation: 'none' }} />
                  <Stack.Screen name="pair" options={{ animation: 'none' }} />
                  <Stack.Screen
                    name="settings"
                    options={{ presentation: 'modal', animation: 'slide_from_bottom' }}
                  />
                  <Stack.Screen name="devices" />
                  <Stack.Screen name="artifacts" />
                  <Stack.Screen name="schedules" />
                  <Stack.Screen name="supervisor" />
                  <Stack.Screen name="plugins" />
                  <Stack.Screen name="memory" />
                  <Stack.Screen name="project" />
                </Stack>
                {authenticated && drawerOpen ? (
                  <Pressable
                    style={[StyleSheet.absoluteFill, styles.scrim]}
                    onPress={() => setDrawerOpen(false)}
                    accessibilityLabel="Close sidebar"
                  />
                ) : null}
                {/* Left-edge swipe surface: drag right to reveal the sidebar.
                    Legacy tab screens only, so it never fights swipe-back on
                    pushed screens or the new device/link/console screens. */}
                {authenticated &&
                !drawerOpen &&
                ['/', '/projects', '/agents', '/more'].includes(pathname ?? '/') ? (
                  <View style={styles.edgeSwipe} {...edgePan.panHandlers} />
                ) : null}
              </Animated.View>
              {authenticated ? (
                <ModelSheet theme={theme} />
              ) : (
                <View
                  style={[
                    StyleSheet.absoluteFill,
                    styles.authOverlay,
                    { backgroundColor: theme.bgDeep },
                  ]}
                >
                  <AuthScreen theme={theme} />
                </View>
              )}
            </>
          )}
        </View>
      </SafeAreaProvider>
    </GestureHandlerRootView>
  );
}

export function ErrorBoundary({ error, retry }: ErrorBoundaryProps) {
  const scheme = useColorScheme();
  const dark = scheme !== 'light';
  const bg = dark ? '#0E1114' : '#EEF1F3';
  const card = dark ? '#171C21' : '#FFFFFF';
  const text = dark ? '#F4F6F8' : '#111418';
  const muted = dark ? '#9AA4AE' : '#5F6A75';
  const border = dark ? '#2A323A' : '#DCE2E8';
  return (
    <View style={[styles.errorScreen, { backgroundColor: bg }]}>
      <View style={[styles.errorCard, { backgroundColor: card, borderColor: border }]}>
        <Text style={[styles.errorTitle, { color: text }]}>Something went wrong</Text>
        <Text style={[styles.errorBody, { color: muted }]}>
          Aleph hit an unexpected error while loading this screen. Your sign-in and devices are
          safe.
        </Text>
        <Text style={[styles.errorDetail, { color: muted }]} numberOfLines={4}>
          {error?.message || 'Unknown error'}
        </Text>
        <TouchableOpacity
          onPress={() => void retry()}
          style={[styles.errorButton, { backgroundColor: '#3155F5' }]}
          accessibilityRole="button"
          accessibilityLabel="Try again"
        >
          <Text style={styles.errorButtonText}>Try again</Text>
        </TouchableOpacity>
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  flex: {
    flex: 1,
  },
  errorScreen: {
    flex: 1,
    alignItems: 'center',
    justifyContent: 'center',
    padding: 24,
  },
  errorCard: {
    width: '100%',
    maxWidth: 420,
    borderRadius: 20,
    borderWidth: 1,
    padding: 22,
    gap: 10,
  },
  errorTitle: {
    fontSize: 20,
    fontWeight: '800',
  },
  errorBody: {
    fontSize: 13.5,
    lineHeight: 20,
  },
  errorDetail: {
    fontSize: 11.5,
    lineHeight: 17,
  },
  errorButton: {
    minHeight: 46,
    borderRadius: 14,
    alignItems: 'center',
    justifyContent: 'center',
    marginTop: 6,
  },
  errorButtonText: {
    color: '#FFFFFF',
    fontSize: 14,
    fontWeight: '700',
  },
  content: {
    flex: 1,
    backgroundColor: 'transparent',
  },
  authOverlay: {
    zIndex: 10,
    elevation: 10,
  },
  drawerLayer: {
    position: 'absolute',
    left: 0,
    top: 0,
    bottom: 0,
    zIndex: 2,
    elevation: 2,
  },
  scrim: {
    backgroundColor: 'rgba(0,0,0,0.58)',
  },
  edgeSwipe: {
    position: 'absolute',
    left: 0,
    top: 0,
    bottom: 0,
    width: 28,
    zIndex: 5,
    elevation: 5,
  },
});
