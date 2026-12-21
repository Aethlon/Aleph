import * as Haptics from 'expo-haptics';
import { useRouter } from 'expo-router';
import React, { useEffect, useState } from 'react';
import {
  ActivityIndicator,
  Alert,
  ScrollView,
  StyleSheet,
  Text,
  TouchableOpacity,
  View,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import {
  ArrowCounterClockwise,
  ArrowLeft,
  Pause,
  Play,
  UsersThree,
  WarningCircle,
} from 'phosphor-react-native';
import { HaruApi } from '../src/lib/api';
import { relTime, shortName } from '../src/lib/format';
import type { SupervisionBoard } from '../src/lib/types';
import { getActiveConn, useAppStore } from '../src/store/useAppStore';
import { useThemePreference } from '../src/theme/tokens';

export default function SupervisorScreen() {
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const themeMode = useAppStore((s) => s.themeMode);
  const theme = useThemePreference(themeMode);

  const selectedProjectDir = useAppStore((s) => s.selectedProjectDir);
  const openThread = useAppStore((s) => s.openThread);

  const [board, setBoard] = useState<SupervisionBoard | null>(null);
  const [loading, setLoading] = useState(false);

  const loadBoard = async () => {
    const conn = getActiveConn();
    if (!conn) return;
    setLoading(true);
    try {
      const b = await HaruApi.supervision(conn, selectedProjectDir || undefined);
      setBoard(b);
    } catch {
      // keep state
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void loadBoard();
  }, [selectedProjectDir]);

  const handleGate = async (gateId: string, approved: boolean) => {
    const conn = getActiveConn();
    if (!conn) return;
    try {
      await HaruApi.resolveSupervisionGate(conn, gateId, approved);
      void Haptics.notificationAsync(
        approved ? Haptics.NotificationFeedbackType.Success : Haptics.NotificationFeedbackType.Warning
      ).catch(() => {});
      await loadBoard();
    } catch (e) {
      Alert.alert('Gate action failed', e instanceof Error ? e.message : String(e));
    }
  };

  const handleTaskToggle = async (taskId: string, status: string) => {
    const conn = getActiveConn();
    if (!conn) return;
    try {
      const isPaused = status.toLowerCase().includes('pause');
      if (isPaused) {
        await HaruApi.resumeWorker(conn, taskId);
      } else {
        await HaruApi.pauseWorker(conn, taskId);
      }
      await loadBoard();
    } catch (e) {
      Alert.alert('Worker control failed', e instanceof Error ? e.message : String(e));
    }
  };

  const pendingGates = (board?.gates || []).filter((g) => g.status === 'pending');

  return (
    <View style={[styles.container, { backgroundColor: theme.bgDeep, paddingTop: Math.max(10, insets.top + 4) }]}>
      <View style={styles.header}>
        <TouchableOpacity
          onPress={() => router.back()}
          style={[styles.backBtn, { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle }]}
        >
          <ArrowLeft size={18} color={theme.textMain} />
        </TouchableOpacity>
        <Text style={[styles.title, { color: theme.textMain }]}>Supervisor</Text>
        <TouchableOpacity
          onPress={() => void loadBoard()}
          style={[styles.backBtn, { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle }]}
        >
          {loading ? (
            <ActivityIndicator size="small" color={theme.accent} />
          ) : (
            <ArrowCounterClockwise size={17} color={theme.textMain} />
          )}
        </TouchableOpacity>
      </View>

      <ScrollView contentContainerStyle={[styles.scroll, { paddingBottom: insets.bottom + 24 }]}>
        {/* Pending Gates */}
        {pendingGates.length > 0 ? (
          <View style={{ gap: 8 }}>
            <Text style={[styles.secTitle, { color: theme.warning }]}>
              Pending Gates ({pendingGates.length})
            </Text>
            {pendingGates.map((g) => (
              <View
                key={g.id}
                style={[styles.card, { backgroundColor: theme.bgSurface, borderColor: theme.warning }]}
              >
                <View style={styles.rowHead}>
                  <WarningCircle size={18} color={theme.warning} weight="fill" />
                  <Text style={[styles.cardTitle, { color: theme.textMain }]}>{g.title}</Text>
                </View>
                <Text style={[styles.body, { color: theme.textMuted }]}>{g.reason}</Text>
                <View style={styles.btnRow}>
                  <TouchableOpacity
                    onPress={() => void handleGate(g.id, false)}
                    style={[styles.btnSec, { backgroundColor: theme.bgPanel }]}
                  >
                    <Text style={{ color: theme.textMain, fontWeight: '700' }}>Deny</Text>
                  </TouchableOpacity>
                  <TouchableOpacity
                    onPress={() => void handleGate(g.id, true)}
                    style={[styles.btnPri, { backgroundColor: theme.accentFill }]}
                  >
                    <Text style={{ color: '#FFFFFF', fontWeight: '700' }}>Approve Gate</Text>
                  </TouchableOpacity>
                </View>
              </View>
            ))}
          </View>
        ) : null}

        {/* Tasks & Dispatches */}
        <Text style={[styles.secTitle, { color: theme.textDim }]}>
          Supervised Tasks ({board?.tasks.length || 0})
        </Text>
        {!board || board.tasks.length === 0 ? (
          <View style={[styles.emptyCard, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
            <UsersThree size={28} color={theme.tiles.supervisor} />
            <Text style={{ color: theme.textMuted, fontSize: 14, textAlign: 'center' }}>
              No active worker dispatches or supervised tasks right now.
            </Text>
          </View>
        ) : (
          board.tasks.map((task) => {
            const paused = task.status.toLowerCase().includes('pause');
            const dispatch = board.dispatches.find((d) => d.task_id === task.id);
            return (
              <View
                key={task.id}
                style={[styles.card, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
              >
                <View style={styles.rowHead}>
                  <View style={{ flex: 1 }}>
                    <Text style={[styles.cardTitle, { color: theme.textMain }]}>{task.title}</Text>
                    <Text style={[styles.meta, { color: theme.textDim }]}>
                      {shortName(task.project_dir)} · {task.status} · {relTime(task.created_at_ms)}
                    </Text>
                  </View>
                  <TouchableOpacity
                    onPress={() => void handleTaskToggle(task.id, task.status)}
                    style={[styles.pauseBtn, { backgroundColor: theme.bgPanel, borderColor: theme.borderSubtle }]}
                  >
                    {paused ? (
                      <Play size={14} color={theme.success} weight="fill" />
                    ) : (
                      <Pause size={14} color={theme.warning} weight="fill" />
                    )}
                    <Text style={{ color: theme.textMain, fontSize: 12, fontWeight: '600' }}>
                      {paused ? 'Resume' : 'Pause'}
                    </Text>
                  </TouchableOpacity>
                </View>
                {task.description ? (
                  <Text style={[styles.body, { color: theme.textMuted }]} numberOfLines={3}>
                    {task.description}
                  </Text>
                ) : null}
                {dispatch?.thread_id ? (
                  <TouchableOpacity
                    onPress={() => {
                      void openThread(dispatch.thread_id!);
                      router.push('/(tabs)');
                    }}
                  >
                    <Text style={{ color: theme.accent, fontSize: 12.5, fontWeight: '600' }}>
                      Open worker thread →
                    </Text>
                  </TouchableOpacity>
                ) : null}
              </View>
            );
          })
        )}

        {/* Recent Worker Messages */}
        {(board?.messages.length || 0) > 0 ? (
          <View style={{ gap: 8, marginTop: 6 }}>
            <Text style={[styles.secTitle, { color: theme.textDim }]}>Recent Worker Notes</Text>
            {board!.messages.slice(0, 12).map((m) => (
              <View
                key={m.id}
                style={[styles.msgCard, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
              >
                <Text style={{ color: theme.textMain, fontSize: 13.5 }}>{m.body}</Text>
                <Text style={{ color: theme.textDim, fontSize: 11.5 }}>{relTime(m.created_at_ms)}</Text>
              </View>
            ))}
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
  backBtn: {
    width: 40,
    height: 40,
    borderRadius: 20,
    borderWidth: 1,
    alignItems: 'center',
    justifyContent: 'center',
  },
  title: { fontSize: 18, fontWeight: '700' },
  scroll: { paddingHorizontal: 16, gap: 10 },
  secTitle: {
    fontSize: 12,
    fontWeight: '700',
    textTransform: 'uppercase',
    letterSpacing: 0.6,
    marginLeft: 2,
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
    gap: 8,
  },
  rowHead: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
  },
  cardTitle: {
    flex: 1,
    fontSize: 15.5,
    fontWeight: '700',
  },
  meta: {
    fontSize: 12,
    marginTop: 2,
  },
  body: {
    fontSize: 13.5,
    lineHeight: 19,
  },
  btnRow: {
    flexDirection: 'row',
    gap: 10,
    marginTop: 2,
  },
  btnSec: {
    flex: 1,
    borderRadius: 999,
    paddingVertical: 10,
    alignItems: 'center',
  },
  btnPri: {
    flex: 1.4,
    borderRadius: 999,
    paddingVertical: 10,
    alignItems: 'center',
  },
  pauseBtn: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 5,
    borderWidth: 1,
    borderRadius: 999,
    paddingHorizontal: 11,
    paddingVertical: 6,
  },
  msgCard: {
    borderWidth: 1,
    borderRadius: 14,
    padding: 12,
    gap: 4,
  },
});
