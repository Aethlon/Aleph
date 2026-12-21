import { useRouter } from 'expo-router';
import React, { useState } from 'react';
import {
  Alert,
  ScrollView,
  StyleSheet,
  Switch,
  Text,
  TouchableOpacity,
  View,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import {
  ArrowCounterClockwise,
  CaretRight,
  Cpu,
  Desktop,
  GitBranch,
  HardDrives,
  Info,
  Palette,
  PlugsConnected,
  Plus,
  Pulse,
  X,
} from 'phosphor-react-native';
import { relTime } from '../src/lib/format';
import { useAppStore } from '../src/store/useAppStore';
import { useThemePreference, type ThemeMode } from '../src/theme/tokens';

export default function SettingsScreen() {
  const router = useRouter();
  const insets = useSafeAreaInsets();

  const themeMode = useAppStore((s) => s.themeMode);
  const setThemeMode = useAppStore((s) => s.setThemeMode);
  const theme = useThemePreference(themeMode);

  const hosts = useAppStore((s) => s.hosts);
  const activeHostId = useAppStore((s) => s.activeHostId);
  const connState = useAppStore((s) => s.connState);
  const connError = useAppStore((s) => s.connError);
  const selectedProvider = useAppStore((s) => s.selectedProvider);
  const selectedModel = useAppStore((s) => s.selectedModel);
  const thinkingLevel = useAppStore((s) => s.thinkingLevel);
  const worktreeEnabled = useAppStore((s) => s.worktreeEnabled);
  const setWorktreeEnabled = useAppStore((s) => s.setWorktreeEnabled);
  const runMode = useAppStore((s) => s.runMode);
  const setRunMode = useAppStore((s) => s.setRunMode);
  const devices = useAppStore((s) => s.devices);
  const ports = useAppStore((s) => s.ports);
  const activity = useAppStore((s) => s.activity);
  const reconnect = useAppStore((s) => s.reconnect);
  const setModelSheetOpen = useAppStore((s) => s.setModelSheetOpen);

  const [activityOpen, setActivityOpen] = useState(false);

  const activeHost = hosts.find((h) => h.id === activeHostId);
  const themeCycle: ThemeMode[] = ['dark', 'light', 'system'];

  return (
    <View
      style={[
        styles.container,
        { backgroundColor: theme.bgDeep, paddingTop: Math.max(12, insets.top + 6) },
      ]}
    >
      {/* Header matching Screenshots 3 & 8 */}
      <View style={styles.header}>
        <TouchableOpacity
          onPress={() => router.back()}
          style={[styles.circleBtn, { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle }]}
        >
          <X size={18} color={theme.textMain} />
        </TouchableOpacity>
        <Text style={[styles.headerTitle, { color: theme.textMain }]}>Settings</Text>
        <TouchableOpacity
          onPress={() =>
            Alert.alert(
              'Aleph Remote Mobile',
              `Connected host version: ${activeHost?.version || 'Unpaired'}\nTransport: Authenticated HTTPS/HTTP SSE`
            )
          }
          style={[styles.circleBtn, { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle }]}
        >
          <Info size={18} color={theme.textMain} />
        </TouchableOpacity>
      </View>

      <ScrollView
        contentContainerStyle={[styles.scroll, { paddingBottom: insets.bottom + 28 }]}
        showsVerticalScrollIndicator={false}
      >
        {/* Active Host Card */}
        <TouchableOpacity
          onPress={() => router.push('/pair')}
          style={[styles.card, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle, padding: 15 }]}
        >
          <View style={styles.hostHeader}>
            <View style={[styles.avatar, { backgroundColor: theme.accentSoft }]}>
              <Desktop size={20} color={theme.accent} weight="bold" />
            </View>
            <View style={{ flex: 1 }}>
              <Text style={[styles.hostTitle, { color: theme.textMain }]}>
                {activeHost ? activeHost.label : 'No Host Paired'}
              </Text>
              <Text style={[styles.hostSub, { color: theme.textDim }]}>
                {activeHost
                  ? `${activeHost.scope.toUpperCase()} · ${connState} · v${activeHost.version || '?'}`
                  : 'Tap to scan Desktop QR code or paste link'}
              </Text>
            </View>
            <CaretRight size={17} color={theme.textDim} />
          </View>
          {connError ? (
            <Text style={[styles.connErr, { color: theme.warning }]}>{connError}</Text>
          ) : null}
        </TouchableOpacity>

        {/* Paired Desktops & Reconnect Group */}
        <View style={[styles.card, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
          <TouchableOpacity onPress={() => router.push('/pair')} style={styles.row}>
            <Plus size={19} color={theme.textMuted} />
            <Text style={[styles.rowLabel, { color: theme.textMain }]}>
              Pair or switch desktop ({hosts.length})
            </Text>
            <CaretRight size={16} color={theme.textDim} />
          </TouchableOpacity>

          <View style={[styles.divider, { backgroundColor: theme.borderSubtle }]} />

          <TouchableOpacity onPress={() => void reconnect()} style={styles.row}>
            <ArrowCounterClockwise size={19} color={theme.textMuted} />
            <Text style={[styles.rowLabel, { color: theme.textMain }]}>Reconnect SSE stream</Text>
            <Text style={[styles.rowVal, { color: theme.textDim }]}>{connState}</Text>
          </TouchableOpacity>

          <View style={[styles.divider, { backgroundColor: theme.borderSubtle }]} />

          <TouchableOpacity onPress={() => router.push('/devices')} style={styles.row}>
            <HardDrives size={19} color={theme.textMuted} />
            <Text style={[styles.rowLabel, { color: theme.textMain }]}>
              Connected SSH devices & ports
            </Text>
            <Text style={[styles.rowVal, { color: theme.textDim }]}>
              {devices.length} SSH · {ports.length}
            </Text>
            <CaretRight size={16} color={theme.textDim} />
          </TouchableOpacity>
        </View>

        {/* Model & Execution Group */}
        <View style={[styles.card, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
          <TouchableOpacity onPress={() => setModelSheetOpen(true)} style={styles.row}>
            <Cpu size={19} color={theme.textMuted} />
            <Text style={[styles.rowLabel, { color: theme.textMain }]}>Model & Effort</Text>
            <Text style={[styles.rowVal, { color: theme.textDim }]} numberOfLines={1}>
              {selectedModel || selectedProvider || 'Default'} ({thinkingLevel || 'off'})
            </Text>
            <CaretRight size={16} color={theme.textDim} />
          </TouchableOpacity>

          <View style={[styles.divider, { backgroundColor: theme.borderSubtle }]} />

          <View style={styles.row}>
            <GitBranch size={19} color={theme.textMuted} />
            <Text style={[styles.rowLabel, { color: theme.textMain }]}>Isolated git worktree</Text>
            <Switch
              value={worktreeEnabled}
              onValueChange={setWorktreeEnabled}
              trackColor={{ false: theme.bgElevated, true: theme.accentFill }}
            />
          </View>

          <View style={[styles.divider, { backgroundColor: theme.borderSubtle }]} />

          <TouchableOpacity
            onPress={() => setRunMode(runMode === 'work' ? 'plan' : 'work')}
            style={styles.row}
          >
            <PlugsConnected size={19} color={theme.textMuted} />
            <Text style={[styles.rowLabel, { color: theme.textMain }]}>Execution mode</Text>
            <Text style={[styles.rowVal, { color: theme.accent, textTransform: 'capitalize' }]}>
              {runMode}
            </Text>
            <CaretRight size={16} color={theme.textDim} />
          </TouchableOpacity>
        </View>

        {/* Appearance & Diagnostics */}
        <View style={[styles.card, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
          <TouchableOpacity
            onPress={() => {
              const idx = themeCycle.indexOf(themeMode);
              setThemeMode(themeCycle[(idx + 1) % themeCycle.length]!);
            }}
            style={styles.row}
          >
            <Palette size={19} color={theme.textMuted} />
            <Text style={[styles.rowLabel, { color: theme.textMain }]}>Appearance</Text>
            <Text style={[styles.rowVal, { color: theme.textDim, textTransform: 'capitalize' }]}>
              {themeMode}
            </Text>
            <CaretRight size={16} color={theme.textDim} />
          </TouchableOpacity>

          <View style={[styles.divider, { backgroundColor: theme.borderSubtle }]} />

          <TouchableOpacity onPress={() => setActivityOpen((v) => !v)} style={styles.row}>
            <Pulse size={19} color={theme.textMuted} />
            <Text style={[styles.rowLabel, { color: theme.textMain }]}>Live Activity Log</Text>
            <Text style={[styles.rowVal, { color: theme.textDim }]}>{activity.length}</Text>
            <CaretRight size={16} color={theme.textDim} />
          </TouchableOpacity>
        </View>

        {activityOpen ? (
          <View style={[styles.card, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle, padding: 12, gap: 8 }]}>
            {activity.length === 0 ? (
              <Text style={{ color: theme.textDim, fontSize: 13 }}>No recent telemetry events.</Text>
            ) : (
              activity.slice(0, 20).map((item) => (
                <View key={item.id} style={styles.actRow}>
                  <View
                    style={[
                      styles.actDot,
                      {
                        backgroundColor:
                          item.tone === 'err'
                            ? theme.error
                            : item.tone === 'warn'
                              ? theme.warning
                              : item.tone === 'ok'
                                ? theme.success
                                : theme.info,
                      },
                    ]}
                  />
                  <View style={{ flex: 1 }}>
                    <Text style={{ color: theme.textMain, fontSize: 13, fontWeight: '600' }}>
                      {item.title}
                    </Text>
                    {item.detail ? (
                      <Text style={{ color: theme.textDim, fontSize: 11.5 }}>{item.detail}</Text>
                    ) : null}
                  </View>
                  <Text style={{ color: theme.textFaint, fontSize: 11 }}>{relTime(item.atMs)}</Text>
                </View>
              ))
            )}
          </View>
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
    paddingBottom: 12,
  },
  circleBtn: {
    width: 40,
    height: 40,
    borderRadius: 20,
    borderWidth: 1,
    alignItems: 'center',
    justifyContent: 'center',
  },
  headerTitle: {
    fontSize: 18,
    fontWeight: '700',
  },
  scroll: {
    paddingHorizontal: 16,
    gap: 14,
  },
  card: {
    borderWidth: 1,
    borderRadius: 20,
    overflow: 'hidden',
  },
  hostHeader: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 12,
  },
  avatar: {
    width: 42,
    height: 42,
    borderRadius: 21,
    alignItems: 'center',
    justifyContent: 'center',
  },
  hostTitle: {
    fontSize: 16,
    fontWeight: '700',
  },
  hostSub: {
    fontSize: 12.5,
    marginTop: 2,
  },
  connErr: {
    fontSize: 12,
    marginTop: 8,
  },
  row: {
    flexDirection: 'row',
    alignItems: 'center',
    paddingHorizontal: 15,
    paddingVertical: 14,
    gap: 12,
  },
  rowLabel: {
    flex: 1,
    fontSize: 15,
    fontWeight: '500',
  },
  rowVal: {
    fontSize: 13.5,
    maxWidth: 140,
  },
  divider: {
    height: StyleSheet.hairlineWidth,
    marginLeft: 46,
  },
  actRow: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 9,
  },
  actDot: {
    width: 7,
    height: 7,
    borderRadius: 4,
  },
});
