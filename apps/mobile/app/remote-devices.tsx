import * as Haptics from 'expo-haptics';
import { useFocusEffect, useRouter } from 'expo-router';
import React, { useCallback, useMemo, useState } from 'react';
import {
  ActivityIndicator,
  Alert,
  RefreshControl,
  ScrollView,
  StyleSheet,
  Text,
  TouchableOpacity,
  View,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import {
  ArrowsClockwise,
  CaretRight,
  CheckCircle,
  Desktop,
  PlugsConnected,
  QrCode,
  SignOut,
  User,
  WarningCircle,
  WifiHigh,
  WifiSlash,
} from 'phosphor-react-native';
import { HaruWordmark } from '../src/components/HaruWordmark';
import { relTime } from '../src/lib/format';
import type { AlephDevice } from '../src/lib/alephApi';
import {
  isDeviceConnectable,
  useAlephStore,
} from '../src/store/useAlephStore';
import { useAppStore } from '../src/store/useAppStore';
import { useThemePreference, type HaruTheme } from '../src/theme/tokens';

type DeviceTone = 'online' | 'reconnecting' | 'offline' | 'revoked';

function deviceTone(device: AlephDevice): DeviceTone {
  const state = (device.state || '').toLowerCase();
  if (device.revoked_at || state === 'revoked') return 'revoked';
  if (device.online) return 'online';
  if (state === 'reconnecting') return 'reconnecting';
  return 'offline';
}

function toneColors(theme: HaruTheme, tone: DeviceTone) {
  switch (tone) {
    case 'online':
      return { fg: theme.success, bg: theme.successSoft, label: 'Online' };
    case 'reconnecting':
      return { fg: theme.warning, bg: theme.warningSoft, label: 'Reconnecting' };
    case 'revoked':
      return { fg: theme.error, bg: theme.errorSoft, label: 'Revoked' };
    default:
      return { fg: theme.textMuted, bg: theme.bgPanel, label: 'Offline' };
  }
}

function lastSeenLabel(device: AlephDevice): string {
  if (!device.last_seen_at) return 'Last seen: never';
  const rel = relTime(device.last_seen_at);
  if (rel === 'never') return 'Last seen: never';
  if (rel === 'just now') return 'Last seen just now';
  return `Last seen ${rel} ago`;
}

function platformLabel(device: AlephDevice): string {
  const parts = [device.os, device.arch].filter(Boolean);
  if (parts.length > 0) return parts.join(' · ');
  return 'Unknown platform';
}

function servicesLabel(device: AlephDevice): string {
  const services = Array.isArray(device.registered_services) ? device.registered_services : [];
  if (services.length === 0) return 'None registered';
  return services
    .filter((svc): svc is NonNullable<typeof svc> => Boolean(svc && typeof svc === 'object'))
    .map((svc) => {
      const bits = [String(svc.name || 'service')];
      if (svc.protocol) bits.push(`(${svc.protocol})`);
      if (svc.state && svc.state !== 'online' && svc.state !== 'registered') {
        bits.push(`· ${svc.state}`);
      }
      return bits.join(' ');
    })
    .join(', ');
}

function connectButtonLabel(device: AlephDevice, connecting: boolean): string {
  if (connecting) return 'Connecting…';
  const tone = deviceTone(device);
  if (tone === 'online') return 'Connect';
  if (tone === 'reconnecting') return 'Reconnecting…';
  if (tone === 'revoked') return 'Revoked';
  return 'Offline';
}

export default function RemoteDevicesScreen() {
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const themeMode = useAppStore((s) => s.themeMode);
  const theme = useThemePreference(themeMode);

  const user = useAlephStore((s) => s.user);
  const devices = useAlephStore((s) => s.devices);
  const devicesLoaded = useAlephStore((s) => s.devicesLoaded);
  const devicesLoading = useAlephStore((s) => s.devicesLoading);
  const devicesError = useAlephStore((s) => s.devicesError);
  const relayOk = useAlephStore((s) => s.relayOk);
  const relayError = useAlephStore((s) => s.relayError);
  const connectingDeviceId = useAlephStore((s) => s.connectingDeviceId);
  const connectError = useAlephStore((s) => s.connectError);
  const clearConnectError = useAlephStore((s) => s.clearConnectError);
  const refreshDevices = useAlephStore((s) => s.refreshDevices);
  const connectDevice = useAlephStore((s) => s.connectDevice);
  const signOut = useAlephStore((s) => s.signOut);

  const [refreshing, setRefreshing] = useState(false);
  const [signingOut, setSigningOut] = useState(false);

  useFocusEffect(
    useCallback(() => {
      let active = true;
      void refreshDevices();
      const timer = setInterval(() => {
        if (active) void refreshDevices({ silent: true });
      }, 5000);
      return () => {
        active = false;
        clearInterval(timer);
      };
    }, [refreshDevices]),
  );

  const handleRefresh = useCallback(async () => {
    setRefreshing(true);
    try {
      await refreshDevices();
    } finally {
      setRefreshing(false);
    }
  }, [refreshDevices]);

  const handleConnect = useCallback(
    async (device: AlephDevice) => {
      if (!isDeviceConnectable(device) || connectingDeviceId) return;
      clearConnectError();
      void Haptics.selectionAsync().catch(() => {});
      const result = await connectDevice(device);
      if (result.ok) {
        void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success).catch(() => {});
        router.push('/console');
      } else {
        void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Error).catch(() => {});
      }
    },
    [clearConnectError, connectDevice, connectingDeviceId, router],
  );

  const handleSignOut = useCallback(() => {
    if (signingOut) return;
    Alert.alert('Sign out?', 'You will need to sign in again to access your devices.', [
      { text: 'Cancel', style: 'cancel' },
      {
        text: 'Sign out',
        style: 'destructive',
        onPress: () => {
          setSigningOut(true);
          void signOut().finally(() => {
            setSigningOut(false);
            router.replace('/auth');
          });
        },
      },
    ]);
  }, [router, signOut, signingOut]);

  const onlineCount = useMemo(
    () => devices.filter((d) => isDeviceConnectable(d)).length,
    [devices],
  );

  return (
    <View style={[styles.container, { backgroundColor: theme.bgDeep }]}>
      <View style={[styles.header, { paddingTop: Math.max(10, insets.top + 6) }]}>
        <HaruWordmark theme={theme} size={25} subtitle="Remote" />
        <View style={styles.headerActions}>
          <TouchableOpacity
            onPress={() => void handleRefresh()}
            style={[
              styles.iconBtn,
              { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle },
            ]}
            accessibilityLabel="Refresh linked devices"
          >
            {devicesLoading && !refreshing ? (
              <ActivityIndicator size="small" color={theme.accent} />
            ) : (
              <ArrowsClockwise size={18} color={theme.textMain} />
            )}
          </TouchableOpacity>
          <TouchableOpacity
            onPress={handleSignOut}
            disabled={signingOut}
            style={[
              styles.signOutBtn,
              { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle },
            ]}
            accessibilityLabel="Sign out"
          >
            {signingOut ? (
              <ActivityIndicator size="small" color={theme.textMuted} />
            ) : (
              <SignOut size={16} color={theme.textMuted} />
            )}
            <Text style={[styles.signOutText, { color: theme.textMain }]}>Sign out</Text>
          </TouchableOpacity>
        </View>
      </View>

      <ScrollView
        contentContainerStyle={[
          styles.scroll,
          { paddingBottom: Math.max(28, insets.bottom + 24) },
        ]}
        showsVerticalScrollIndicator={false}
        refreshControl={
          <RefreshControl
            refreshing={refreshing}
            onRefresh={() => void handleRefresh()}
            tintColor={theme.accent}
            colors={[theme.accent]}
          />
        }
      >
        <View
          style={[
            styles.accountRow,
            { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
          ]}
        >
          <View style={[styles.accountIcon, { backgroundColor: theme.accentSoft }]}>
            <User size={17} color={theme.accent} weight="fill" />
          </View>
          <View style={{ flex: 1 }}>
            <Text style={[styles.accountLabel, { color: theme.textDim }]}>Signed in as</Text>
            <Text style={[styles.accountEmail, { color: theme.textMain }]} numberOfLines={1}>
              {user?.email || 'Aleph account'}
            </Text>
          </View>
          {relayOk === false ? (
            <View style={[styles.relayBadge, { backgroundColor: theme.warningSoft }]}>
              <WarningCircle size={12} color={theme.warning} weight="fill" />
              <Text style={[styles.relayBadgeText, { color: theme.warning }]}>Relay issue</Text>
            </View>
          ) : (
            <View style={[styles.relayBadge, { backgroundColor: theme.successSoft }]}>
              <CheckCircle size={12} color={theme.success} weight="fill" />
              <Text style={[styles.relayBadgeText, { color: theme.success }]}>Connected</Text>
            </View>
          )}
        </View>

        {relayOk === false ? (
          <View
            style={[
              styles.banner,
              { backgroundColor: theme.warningSoft, borderColor: theme.warning },
            ]}
          >
            <WarningCircle size={17} color={theme.warning} weight="fill" />
            <Text style={[styles.bannerText, { color: theme.warning }]}>
              {relayError || 'The Aethlon Connect relay is temporarily unavailable.'}
            </Text>
          </View>
        ) : null}

        <TouchableOpacity
          onPress={() => router.push('/link')}
          style={[
            styles.linkCard,
            { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
          ]}
          accessibilityRole="button"
          accessibilityLabel="Link a device"
        >
          <View style={[styles.linkIconWrap, { backgroundColor: theme.accentSoft }]}>
            <QrCode size={24} color={theme.accent} weight="bold" />
          </View>
          <View style={{ flex: 1 }}>
            <Text style={[styles.linkTitle, { color: theme.textMain }]}>Link a device</Text>
            <Text style={[styles.linkSub, { color: theme.textDim }]}>
              Scan the linking QR in Aleph Desktop → Settings → Remote, or enter the code.
            </Text>
          </View>
          <CaretRight size={17} color={theme.textMuted} />
        </TouchableOpacity>

        {connectError ? (
          <View
            style={[
              styles.banner,
              { backgroundColor: theme.errorSoft, borderColor: theme.error },
            ]}
          >
            <WarningCircle size={17} color={theme.error} weight="fill" />
            <Text style={[styles.bannerText, { color: theme.error }]}>{connectError}</Text>
          </View>
        ) : null}

        <View style={styles.sectionHead}>
          <Text style={[styles.sectionTitle, { color: theme.textDim }]}>
            Linked devices ({devices.length})
          </Text>
          {devices.length > 0 ? (
            <Text style={[styles.sectionMeta, { color: theme.textDim }]}>
              {onlineCount} online
            </Text>
          ) : null}
        </View>

        {devicesError && devices.length === 0 && !devicesLoaded ? (
          <View
            style={[
              styles.stateCard,
              { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
            ]}
          >
            <WarningCircle size={26} color={theme.error} />
            <Text style={[styles.stateTitle, { color: theme.textMain }]}>
              Could not load devices
            </Text>
            <Text style={[styles.stateSub, { color: theme.textDim }]}>{devicesError}</Text>
            <TouchableOpacity
              onPress={() => void handleRefresh()}
              style={[styles.retryBtn, { backgroundColor: theme.accentFill }]}
            >
              <Text style={styles.retryText}>Try again</Text>
            </TouchableOpacity>
          </View>
        ) : !devicesLoaded && devicesLoading ? (
          <View style={styles.loadingWrap}>
            <ActivityIndicator size="large" color={theme.accent} />
            <Text style={[styles.loadingText, { color: theme.textDim }]}>
              Loading linked devices…
            </Text>
          </View>
        ) : devices.length === 0 ? (
          <View
            style={[
              styles.stateCard,
              { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
            ]}
          >
            <Desktop size={28} color={theme.textMuted} />
            <Text style={[styles.stateTitle, { color: theme.textMain }]}>
              No linked devices yet
            </Text>
            <Text style={[styles.stateSub, { color: theme.textDim }]}>
              On Aleph Desktop open Settings → Remote → Link to Aleph account, create a code,
              then scan it here.
            </Text>
            <TouchableOpacity
              onPress={() => router.push('/link')}
              style={[styles.retryBtn, { backgroundColor: theme.accentFill }]}
            >
              <Text style={styles.retryText}>Link a device</Text>
            </TouchableOpacity>
          </View>
        ) : (
          devices.map((device) => {
            const tone = deviceTone(device);
            const colors = toneColors(theme, tone);
            const connectable = isDeviceConnectable(device);
            const connecting = connectingDeviceId === device.id;
            const services = device.registered_services || [];
            return (
              <View
                key={device.id}
                style={[
                  styles.deviceCard,
                  { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
                ]}
              >
                <View style={styles.deviceHead}>
                  <View
                    style={[
                      styles.deviceIcon,
                      {
                        backgroundColor:
                          tone === 'online' ? theme.accentSoft : theme.bgPanel,
                      },
                    ]}
                  >
                    <Desktop
                      size={21}
                      color={tone === 'online' ? theme.accent : theme.textMuted}
                      weight="fill"
                    />
                  </View>
                  <View style={{ flex: 1 }}>
                    <Text style={[styles.deviceName, { color: theme.textMain }]} numberOfLines={1}>
                      {device.name}
                    </Text>
                    <Text style={[styles.devicePlatform, { color: theme.textDim }]} numberOfLines={1}>
                      {platformLabel(device)}
                      {device.connector_version ? ` · connector ${device.connector_version}` : ''}
                    </Text>
                  </View>
                  <View style={[styles.statusBadge, { backgroundColor: colors.bg }]}>
                    {tone === 'online' ? (
                      <WifiHigh size={12} color={colors.fg} weight="bold" />
                    ) : tone === 'reconnecting' ? (
                      <ArrowsClockwise size={12} color={colors.fg} />
                    ) : (
                      <WifiSlash size={12} color={colors.fg} />
                    )}
                    <Text style={[styles.statusText, { color: colors.fg }]}>{colors.label}</Text>
                  </View>
                </View>

                <View style={styles.metaRows}>
                  <View style={styles.metaRow}>
                    <Text style={[styles.metaKey, { color: theme.textDim }]}>Last seen</Text>
                    <Text style={[styles.metaValue, { color: theme.textMuted }]}>
                      {lastSeenLabel(device).replace(/^Last seen:? /, '')}
                    </Text>
                  </View>
                  <View style={styles.metaRow}>
                    <PlugsConnected size={13} color={theme.textMuted} />
                    <Text style={[styles.metaKey, { color: theme.textDim }]}>Services</Text>
                    <Text
                      style={[styles.metaValue, { color: theme.textMuted }]}
                      numberOfLines={services.length > 2 ? 2 : 1}
                    >
                      {servicesLabel(device)}
                    </Text>
                  </View>
                </View>

                <TouchableOpacity
                  onPress={() => void handleConnect(device)}
                  disabled={!connectable || Boolean(connectingDeviceId)}
                  style={[
                    styles.connectBtn,
                    {
                      backgroundColor: connectable ? theme.accentFill : theme.bgPanel,
                      borderColor: connectable ? theme.accentFill : theme.borderSubtle,
                      opacity: connectable ? (connectingDeviceId && !connecting ? 0.55 : 1) : 0.85,
                    },
                  ]}
                  accessibilityRole="button"
                  accessibilityLabel={
                    connectable ? `Connect to ${device.name}` : `${device.name} is ${colors.label}`
                  }
                >
                  {connecting ? (
                    <ActivityIndicator size="small" color="#FFFFFF" />
                  ) : connectable ? (
                    <WifiHigh size={16} color="#FFFFFF" weight="bold" />
                  ) : (
                    <WifiSlash size={16} color={theme.textDim} />
                  )}
                  <Text
                    style={[
                      styles.connectBtnText,
                      { color: connectable ? '#FFFFFF' : theme.textDim },
                    ]}
                  >
                    {connectButtonLabel(device, connecting)}
                  </Text>
                </TouchableOpacity>
              </View>
            );
          })
        )}

        {devicesError && devices.length > 0 ? (
          <Text style={[styles.staleNote, { color: theme.warning }]}>
            Refresh failed: {devicesError}
          </Text>
        ) : null}
      </ScrollView>
    </View>
  );
}

const styles = StyleSheet.create({
  container: { flex: 1 },
  header: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    paddingHorizontal: 16,
    paddingBottom: 10,
    gap: 10,
  },
  headerActions: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
  },
  iconBtn: {
    width: 38,
    height: 38,
    borderRadius: 19,
    borderWidth: 1,
    alignItems: 'center',
    justifyContent: 'center',
  },
  signOutBtn: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 6,
    borderWidth: 1,
    borderRadius: 999,
    paddingHorizontal: 12,
    paddingVertical: 8,
  },
  signOutText: {
    fontSize: 12.5,
    fontWeight: '700',
  },
  scroll: {
    paddingHorizontal: 16,
    paddingTop: 4,
    gap: 12,
  },
  accountRow: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 10,
    borderWidth: 1,
    borderRadius: 18,
    paddingHorizontal: 12,
    paddingVertical: 10,
  },
  accountIcon: {
    width: 36,
    height: 36,
    borderRadius: 12,
    alignItems: 'center',
    justifyContent: 'center',
  },
  accountLabel: {
    fontSize: 10.5,
    fontWeight: '700',
    textTransform: 'uppercase',
    letterSpacing: 0.5,
  },
  accountEmail: {
    fontSize: 14,
    fontWeight: '600',
    marginTop: 1,
  },
  relayBadge: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 4,
    borderRadius: 999,
    paddingHorizontal: 8,
    paddingVertical: 4,
  },
  relayBadgeText: {
    fontSize: 10.5,
    fontWeight: '700',
  },
  banner: {
    flexDirection: 'row',
    alignItems: 'flex-start',
    gap: 8,
    borderWidth: 1,
    borderRadius: 14,
    paddingHorizontal: 12,
    paddingVertical: 10,
  },
  bannerText: {
    flex: 1,
    fontSize: 12.5,
    lineHeight: 17,
    fontWeight: '600',
  },
  linkCard: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 12,
    borderWidth: 1,
    borderRadius: 18,
    padding: 13,
  },
  linkIconWrap: {
    width: 46,
    height: 46,
    borderRadius: 14,
    alignItems: 'center',
    justifyContent: 'center',
  },
  linkTitle: {
    fontSize: 15,
    fontWeight: '700',
  },
  linkSub: {
    fontSize: 12,
    lineHeight: 16,
    marginTop: 2,
  },
  sectionHead: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    marginTop: 4,
    paddingHorizontal: 2,
  },
  sectionTitle: {
    fontSize: 11.5,
    fontWeight: '700',
    textTransform: 'uppercase',
    letterSpacing: 0.6,
  },
  sectionMeta: {
    fontSize: 11.5,
    fontWeight: '600',
  },
  loadingWrap: {
    alignItems: 'center',
    justifyContent: 'center',
    paddingVertical: 42,
    gap: 10,
  },
  loadingText: {
    fontSize: 13.5,
  },
  stateCard: {
    alignItems: 'center',
    borderWidth: 1,
    borderRadius: 18,
    paddingHorizontal: 18,
    paddingVertical: 24,
    gap: 8,
  },
  stateTitle: {
    fontSize: 15.5,
    fontWeight: '700',
    marginTop: 2,
  },
  stateSub: {
    fontSize: 13,
    lineHeight: 18,
    textAlign: 'center',
  },
  retryBtn: {
    borderRadius: 999,
    paddingHorizontal: 20,
    paddingVertical: 10,
    marginTop: 6,
  },
  retryText: {
    color: '#FFFFFF',
    fontSize: 13.5,
    fontWeight: '700',
  },
  deviceCard: {
    borderWidth: 1,
    borderRadius: 18,
    padding: 14,
    gap: 11,
  },
  deviceHead: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 10,
  },
  deviceIcon: {
    width: 42,
    height: 42,
    borderRadius: 13,
    alignItems: 'center',
    justifyContent: 'center',
  },
  deviceName: {
    fontSize: 15.5,
    fontWeight: '700',
  },
  devicePlatform: {
    fontSize: 12,
    marginTop: 2,
  },
  statusBadge: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 4,
    borderRadius: 999,
    paddingHorizontal: 9,
    paddingVertical: 5,
  },
  statusText: {
    fontSize: 10.5,
    fontWeight: '700',
  },
  metaRows: {
    gap: 6,
  },
  metaRow: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 6,
  },
  metaKey: {
    fontSize: 11.5,
    fontWeight: '700',
    minWidth: 62,
  },
  metaValue: {
    flex: 1,
    fontSize: 12,
  },
  connectBtn: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'center',
    gap: 7,
    borderWidth: 1,
    borderRadius: 999,
    paddingVertical: 11,
  },
  connectBtnText: {
    fontSize: 13.5,
    fontWeight: '700',
  },
  staleNote: {
    fontSize: 11.5,
    textAlign: 'center',
    paddingVertical: 4,
  },
});
