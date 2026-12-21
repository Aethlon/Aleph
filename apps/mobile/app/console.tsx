import { Redirect, useRouter } from 'expo-router';
import React, { useCallback, useState } from 'react';
import {
  ActivityIndicator,
  StyleSheet,
  Text,
  TouchableOpacity,
  View,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { WebView } from 'react-native-webview';
import {
  ArrowClockwise,
  ArrowLeft,
  Desktop,
  WarningCircle,
} from 'phosphor-react-native';
import { useAlephStore } from '../src/store/useAlephStore';
import { useAppStore } from '../src/store/useAppStore';
import { useThemePreference } from '../src/theme/tokens';

export default function RemoteConsoleScreen() {
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const themeMode = useAppStore((s) => s.themeMode);
  const theme = useThemePreference(themeMode);

  const consoleTarget = useAlephStore((s) => s.consoleTarget);
  const clearConsole = useAlephStore((s) => s.clearConsole);

  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [reloadKey, setReloadKey] = useState(0);

  const goBack = useCallback(() => {
    clearConsole();
    if (router.canGoBack()) router.back();
    else router.replace('/remote-devices');
  }, [clearConsole, router]);

  const retry = useCallback(() => {
    setError(null);
    setLoading(true);
    setReloadKey((k) => k + 1);
  }, []);

  if (!consoleTarget) {
    return <Redirect href="/remote-devices" />;
  }

  return (
    <View style={[styles.container, { backgroundColor: theme.bgDeep }]}>
      <View
        style={[
          styles.header,
          {
            paddingTop: Math.max(10, insets.top + 6),
            backgroundColor: theme.bgDeep,
            borderBottomColor: theme.borderSubtle,
          },
        ]}
      >
        <TouchableOpacity
          onPress={goBack}
          style={[
            styles.circleBtn,
            { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle },
          ]}
          accessibilityLabel="Back to devices"
        >
          <ArrowLeft size={18} color={theme.textMain} />
        </TouchableOpacity>
        <View style={styles.titleWrap}>
          <View style={styles.titleRow}>
            <Desktop size={14} color={theme.accent} weight="fill" />
            <Text style={[styles.title, { color: theme.textMain }]} numberOfLines={1}>
              {consoleTarget.deviceName}
            </Text>
          </View>
          <Text style={[styles.subtitle, { color: theme.textDim }]} numberOfLines={1}>
            Remote console
          </Text>
        </View>
        <TouchableOpacity
          onPress={retry}
          style={[
            styles.circleBtn,
            { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle },
          ]}
          accessibilityLabel="Reload remote console"
        >
          <ArrowClockwise size={18} color={theme.textMain} />
        </TouchableOpacity>
      </View>

      <View style={styles.webWrap}>
        <WebView
          key={reloadKey}
          source={{ uri: consoleTarget.accessUrl }}
          style={[styles.web, { backgroundColor: theme.bgDeep }]}
          originWhitelist={['*']}
          javaScriptEnabled
          domStorageEnabled
          sharedCookiesEnabled
          thirdPartyCookiesEnabled
          allowsInlineMediaPlayback
          mediaPlaybackRequiresUserAction={false}
          javaScriptCanOpenWindowsAutomatically
          setSupportMultipleWindows={false}
          onLoadStart={() => {
            setLoading(true);
            setError(null);
          }}
          onLoadEnd={() => setLoading(false)}
          onError={(event) => {
            setLoading(false);
            setError(
              event.nativeEvent?.description ||
                'Could not load the remote console. The session may have expired.',
            );
          }}
          onHttpError={(event) => {
            const status = event.nativeEvent?.statusCode;
            if (typeof status === 'number' && status >= 400) {
              setLoading(false);
              setError(
                status === 401 || status === 403
                  ? 'The remote session was rejected or has expired. Go back and connect again.'
                  : `The remote console returned HTTP ${status}.`,
              );
            }
          }}
        />

        {loading && !error ? (
          <View
            style={[styles.overlay, { backgroundColor: theme.bgDeep }]}
            pointerEvents="auto"
          >
            <ActivityIndicator size="large" color={theme.accent} />
            <Text style={[styles.overlayTitle, { color: theme.textMain }]}>
              Opening remote session…
            </Text>
            <Text style={[styles.overlaySub, { color: theme.textDim }]}>
              Connecting to {consoleTarget.deviceName}
            </Text>
          </View>
        ) : null}

        {error ? (
          <View style={[styles.overlay, { backgroundColor: theme.bgDeep }]}>
            <WarningCircle size={34} color={theme.error} />
            <Text style={[styles.overlayTitle, { color: theme.textMain }]}>
              Remote console unavailable
            </Text>
            <Text style={[styles.overlaySub, { color: theme.textDim }]}>{error}</Text>
            <View style={styles.errorActions}>
              <TouchableOpacity
                onPress={retry}
                style={[styles.primaryBtn, { backgroundColor: theme.accentFill }]}
              >
                <Text style={styles.primaryBtnText}>Retry</Text>
              </TouchableOpacity>
              <TouchableOpacity
                onPress={goBack}
                style={[
                  styles.secondaryBtn,
                  { backgroundColor: theme.bgPanel, borderColor: theme.borderSubtle },
                ]}
              >
                <Text style={[styles.secondaryBtnText, { color: theme.textMain }]}>
                  Back to devices
                </Text>
              </TouchableOpacity>
            </View>
          </View>
        ) : null}
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  container: { flex: 1 },
  header: {
    flexDirection: 'row',
    alignItems: 'center',
    paddingHorizontal: 14,
    paddingBottom: 10,
    gap: 10,
    borderBottomWidth: StyleSheet.hairlineWidth,
  },
  circleBtn: {
    width: 40,
    height: 40,
    borderRadius: 20,
    borderWidth: 1,
    alignItems: 'center',
    justifyContent: 'center',
  },
  titleWrap: {
    flex: 1,
    alignItems: 'center',
  },
  titleRow: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 5,
    maxWidth: '100%',
  },
  title: {
    fontSize: 15.5,
    fontWeight: '700',
  },
  subtitle: {
    fontSize: 11.5,
    marginTop: 1,
  },
  webWrap: {
    flex: 1,
  },
  web: {
    flex: 1,
  },
  overlay: {
    position: 'absolute',
    left: 0,
    right: 0,
    top: 0,
    bottom: 0,
    alignItems: 'center',
    justifyContent: 'center',
    paddingHorizontal: 26,
    gap: 10,
  },
  overlayTitle: {
    fontSize: 17,
    fontWeight: '700',
    textAlign: 'center',
    marginTop: 4,
  },
  overlaySub: {
    fontSize: 13.5,
    lineHeight: 19,
    textAlign: 'center',
  },
  errorActions: {
    alignSelf: 'stretch',
    gap: 9,
    marginTop: 10,
  },
  primaryBtn: {
    alignItems: 'center',
    borderRadius: 999,
    paddingVertical: 13,
  },
  primaryBtnText: {
    color: '#FFFFFF',
    fontSize: 14.5,
    fontWeight: '700',
  },
  secondaryBtn: {
    alignItems: 'center',
    borderWidth: 1,
    borderRadius: 999,
    paddingVertical: 12,
  },
  secondaryBtnText: {
    fontSize: 14,
    fontWeight: '700',
  },
});
