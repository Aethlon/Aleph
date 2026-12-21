import * as Haptics from 'expo-haptics';
import { useRouter } from 'expo-router';
import React from 'react';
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
import { ArrowLeft, CalendarBlank, Play } from 'phosphor-react-native';
import { relTime, shortName } from '../src/lib/format';
import { useAppStore } from '../src/store/useAppStore';
import { useThemePreference } from '../src/theme/tokens';

export default function SchedulesScreen() {
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const themeMode = useAppStore((s) => s.themeMode);
  const theme = useThemePreference(themeMode);

  const schedules = useAppStore((s) => s.schedules);
  const toggleSchedule = useAppStore((s) => s.toggleSchedule);
  const runSchedule = useAppStore((s) => s.runSchedule);
  const openThread = useAppStore((s) => s.openThread);

  return (
    <View style={[styles.container, { backgroundColor: theme.bgDeep, paddingTop: Math.max(10, insets.top + 4) }]}>
      <View style={styles.header}>
        <TouchableOpacity
          onPress={() => router.back()}
          style={[styles.backBtn, { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle }]}
        >
          <ArrowLeft size={18} color={theme.textMain} />
        </TouchableOpacity>
        <Text style={[styles.title, { color: theme.textMain }]}>Scheduled Tasks</Text>
        <View style={{ width: 40 }} />
      </View>

      <ScrollView contentContainerStyle={[styles.scroll, { paddingBottom: insets.bottom + 24 }]}>
        {schedules.length === 0 ? (
          <View style={[styles.emptyCard, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
            <CalendarBlank size={28} color={theme.tiles.scheduled} />
            <Text style={{ color: theme.textMuted, fontSize: 14, textAlign: 'center' }}>
              No recurring or scheduled automations configured on this Aleph Desktop yet.
            </Text>
          </View>
        ) : (
          schedules.map((s) => (
            <View
              key={s.id}
              style={[styles.card, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
            >
              <View style={styles.cardTop}>
                <View style={{ flex: 1, gap: 2 }}>
                  <Text style={[styles.name, { color: theme.textMain }]}>{s.name}</Text>
                  <Text style={[styles.meta, { color: theme.textDim }]}>
                    {shortName(s.dir)} ·{' '}
                    {s.trigger === 'interval'
                      ? `Every ${s.interval_minutes}m`
                      : s.trigger === 'daily'
                        ? `Daily @ ${s.daily_time || '09:00'}`
                        : s.trigger}
                  </Text>
                </View>
                <Switch
                  value={s.enabled}
                  onValueChange={(next) => void toggleSchedule(s.id, next)}
                  trackColor={{ false: theme.bgElevated, true: theme.accentFill }}
                />
              </View>

              <Text style={[styles.prompt, { color: theme.textMuted }]} numberOfLines={2}>
                {s.prompt}
              </Text>

              <View style={styles.cardFoot}>
                <Text style={{ color: theme.textDim, fontSize: 12 }}>
                  Last run: {relTime(s.last_run_at_ms)} · {s.run_count} total
                </Text>
                <View style={{ flexDirection: 'row', gap: 8 }}>
                  {s.last_session_id ? (
                    <TouchableOpacity
                      onPress={() => {
                        void openThread(s.last_session_id!);
                        router.push('/(tabs)');
                      }}
                      style={[styles.btnSec, { backgroundColor: theme.bgPanel }]}
                    >
                      <Text style={{ color: theme.textMain, fontSize: 12, fontWeight: '600' }}>
                        Last Run
                      </Text>
                    </TouchableOpacity>
                  ) : null}
                  <TouchableOpacity
                    onPress={async () => {
                      void Haptics.selectionAsync().catch(() => {});
                      await runSchedule(s.id);
                      Alert.alert('Triggered', `Queued "${s.name}" on Aleph Desktop.`);
                    }}
                    style={[styles.btnPri, { backgroundColor: theme.accentSoft, borderColor: theme.accentBorder }]}
                  >
                    <Play size={13} color={theme.accent} weight="fill" />
                    <Text style={{ color: theme.accent, fontSize: 12, fontWeight: '700' }}>Run</Text>
                  </TouchableOpacity>
                </View>
              </View>
            </View>
          ))
        )}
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
  backBtn: {
    width: 40,
    height: 40,
    borderRadius: 20,
    borderWidth: 1,
    alignItems: 'center',
    justifyContent: 'center',
  },
  title: {
    fontSize: 18,
    fontWeight: '700',
  },
  scroll: {
    paddingHorizontal: 16,
    gap: 10,
  },
  emptyCard: {
    borderWidth: 1,
    borderRadius: 20,
    padding: 28,
    alignItems: 'center',
    gap: 10,
  },
  card: {
    borderWidth: 1,
    borderRadius: 18,
    padding: 14,
    gap: 9,
  },
  cardTop: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 10,
  },
  name: {
    fontSize: 16,
    fontWeight: '700',
  },
  meta: {
    fontSize: 12,
  },
  prompt: {
    fontSize: 13.5,
    lineHeight: 19,
  },
  cardFoot: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    paddingTop: 4,
  },
  btnSec: {
    borderRadius: 999,
    paddingHorizontal: 11,
    paddingVertical: 6,
  },
  btnPri: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 5,
    borderWidth: 1,
    borderRadius: 999,
    paddingHorizontal: 12,
    paddingVertical: 6,
  },
});
