import * as Haptics from 'expo-haptics';
import React, { useEffect, useState } from 'react';
import {
  ActivityIndicator,
  Modal,
  Platform,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  TouchableOpacity,
  View,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { ArrowCounterClockwise, BookmarkSimple, CheckCircle, Play, WarningCircle, X } from 'phosphor-react-native';
import { HaruApi } from '../lib/api';
import { relTime } from '../lib/format';
import type { ThreadCheckpoint, ThreadDetail, ThreadDiff } from '../lib/types';
import { getActiveConn } from '../store/useAppStore';
import type { HaruTheme } from '../theme/tokens';

export function ThreadDiffSheet({
  visible,
  thread,
  theme,
  onClose,
}: {
  visible: boolean;
  thread: ThreadDetail | null;
  theme: HaruTheme;
  onClose: () => void;
}) {
  const insets = useSafeAreaInsets();
  const [tab, setTab] = useState<'diff' | 'checkpoints' | 'checks'>('diff');
  const [diff, setDiff] = useState<ThreadDiff | null>(null);
  const [selectedFile, setSelectedFile] = useState<string | null>(null);
  const [patch, setPatch] = useState<string>('');
  const [checkpoints, setCheckpoints] = useState<ThreadCheckpoint[]>([]);
  const [cpLabel, setCpLabel] = useState('');
  const [checksResult, setChecksResult] = useState<{
    ok: boolean;
    summary?: string;
    steps?: { name: string; ok: boolean; output?: string }[];
  } | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!visible || !thread) return;
    const conn = getActiveConn();
    if (!conn) return;
    setError(null);
    setLoading(true);
    void Promise.allSettled([
      HaruApi.threadDiff(conn, thread.thread_id),
      HaruApi.checkpoints(conn, thread.thread_id),
    ]).then(([diffRes, cpRes]) => {
      if (diffRes.status === 'fulfilled') {
        setDiff(diffRes.value);
        const first = diffRes.value.files[0]?.path ?? null;
        setSelectedFile(first);
      } else {
        setDiff(null);
      }
      if (cpRes.status === 'fulfilled') {
        setCheckpoints(cpRes.value.checkpoints || []);
      }
      setLoading(false);
    });
  }, [visible, thread?.thread_id]);

  useEffect(() => {
    if (!visible || !thread || !selectedFile) {
      setPatch('');
      return;
    }
    const conn = getActiveConn();
    if (!conn) return;
    void HaruApi.threadDiffFile(conn, thread.thread_id, selectedFile)
      .then((res) => setPatch(res.patch || ''))
      .catch((e) => setPatch(e instanceof Error ? e.message : 'Unable to load patch'));
  }, [visible, thread?.thread_id, selectedFile]);

  const handleCreateCheckpoint = async () => {
    const conn = getActiveConn();
    if (!conn || !thread) return;
    setLoading(true);
    try {
      await HaruApi.createCheckpoint(conn, thread.thread_id, cpLabel.trim() || undefined);
      setCpLabel('');
      const res = await HaruApi.checkpoints(conn, thread.thread_id);
      setCheckpoints(res.checkpoints || []);
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success).catch(() => {});
    } catch (e) {
      setError(e instanceof Error ? e.message : 'Checkpoint failed');
    } finally {
      setLoading(false);
    }
  };

  const handleRestoreCheckpoint = async (checkpointId: string) => {
    const conn = getActiveConn();
    if (!conn || !thread) return;
    setLoading(true);
    try {
      await HaruApi.restoreCheckpoint(conn, checkpointId);
      const res = await HaruApi.checkpoints(conn, thread.thread_id);
      setCheckpoints(res.checkpoints || []);
      void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success).catch(() => {});
    } catch (e) {
      setError(e instanceof Error ? e.message : 'Restore failed');
    } finally {
      setLoading(false);
    }
  };

  const handleRunChecks = async (profile: 'build' | 'test' | 'full') => {
    const conn = getActiveConn();
    if (!conn || !thread) return;
    setLoading(true);
    setError(null);
    try {
      const res = await HaruApi.runChecks(conn, thread.thread_id, thread.project_dir, profile);
      setChecksResult(res);
    } catch (e) {
      setError(e instanceof Error ? e.message : 'Checks failed');
    } finally {
      setLoading(false);
    }
  };

  return (
    <Modal visible={visible} transparent animationType="slide" onRequestClose={onClose}>
      <View style={styles.wrap}>
        <Pressable style={styles.backdrop} onPress={onClose} />
        <View
          style={[
            styles.sheet,
            {
              backgroundColor: theme.bgPanel,
              borderColor: theme.borderSubtle,
              paddingBottom: Math.max(20, insets.bottom + 12),
            },
          ]}
        >
          <View style={[styles.grabber, { backgroundColor: theme.borderStrong }]} />
          <View style={styles.header}>
            <TouchableOpacity onPress={onClose} style={[styles.closeBtn, { backgroundColor: theme.bgElevated }]}>
              <X size={18} color={theme.textMain} weight="bold" />
            </TouchableOpacity>
            <Text style={[styles.title, { color: theme.textMain }]}>Review & Code</Text>
            <View style={{ width: 38 }} />
          </View>

          <View style={[styles.tabs, { backgroundColor: theme.bgSurface }]}>
            {(['diff', 'checkpoints', 'checks'] as const).map((t) => {
              const active = tab === t;
              return (
                <TouchableOpacity
                  key={t}
                  onPress={() => setTab(t)}
                  style={[styles.tabPill, active && { backgroundColor: theme.bgElevated }]}
                >
                  <Text style={{ color: active ? theme.textMain : theme.textDim, fontSize: 13, fontWeight: '600' }}>
                    {t === 'diff'
                      ? `Changes (${diff?.files.length ?? thread?.files_changed.length ?? 0})`
                      : t === 'checkpoints'
                        ? `Checkpoints (${checkpoints.length})`
                        : 'Checks'}
                  </Text>
                </TouchableOpacity>
              );
            })}
          </View>

          {error ? (
            <View style={[styles.errBox, { backgroundColor: theme.errorSoft }]}>
              <Text style={{ color: theme.error, fontSize: 13 }}>{error}</Text>
            </View>
          ) : null}

          <ScrollView style={styles.body} contentContainerStyle={{ gap: 12, paddingBottom: 20 }}>
            {loading && <ActivityIndicator color={theme.accent} />}

            {tab === 'diff' && (
              <>
                {diff && diff.files.length > 0 ? (
                  <>
                    <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={{ gap: 8 }}>
                      {diff.files.map((f) => {
                        const active = f.path === selectedFile;
                        return (
                          <TouchableOpacity
                            key={f.path}
                            onPress={() => setSelectedFile(f.path)}
                            style={[
                              styles.fileChip,
                              {
                                backgroundColor: active ? theme.accentSoft : theme.bgSurface,
                                borderColor: active ? theme.accentBorder : theme.borderSubtle,
                              },
                            ]}
                          >
                            <Text style={{ color: active ? theme.accent : theme.textMuted, fontSize: 12.5 }}>
                              {f.path.split(/[\\/]/).pop()}
                            </Text>
                          </TouchableOpacity>
                        );
                      })}
                    </ScrollView>

                    {patch ? (
                      <ScrollView
                        horizontal
                        style={[styles.patchBox, { backgroundColor: theme.bgDeep, borderColor: theme.borderSubtle }]}
                      >
                        <View style={{ padding: 10 }}>
                          {patch.split('\n').slice(0, 220).map((line, idx) => {
                            const isAdd = line.startsWith('+') && !line.startsWith('+++');
                            const isDel = line.startsWith('-') && !line.startsWith('---');
                            const isHunk = line.startsWith('@@');
                            return (
                              <Text
                                key={idx}
                                selectable
                                style={{
                                  fontFamily: Platform.OS === 'ios' ? 'Menlo' : 'monospace',
                                  fontSize: 11.5,
                                  lineHeight: 17,
                                  color: isAdd
                                    ? theme.success
                                    : isDel
                                      ? theme.error
                                      : isHunk
                                        ? theme.accent
                                        : theme.textMuted,
                                }}
                              >
                                {line}
                              </Text>
                            );
                          })}
                        </View>
                      </ScrollView>
                    ) : null}
                  </>
                ) : (
                  <View style={[styles.card, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
                    {thread?.files_changed?.length ? (
                      thread.files_changed.map((f, idx) => (
                        <View
                          key={f.path}
                          style={[
                            styles.listRow,
                            idx > 0 && { borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: theme.borderSubtle },
                          ]}
                        >
                          <Text style={{ color: theme.warning, fontWeight: '700', width: 22 }}>
                            {f.action.slice(0, 1).toUpperCase()}
                          </Text>
                          <Text style={{ color: theme.textMain, fontSize: 13, flex: 1 }} numberOfLines={1}>
                            {f.path}
                          </Text>
                        </View>
                      ))
                    ) : (
                      <Text style={{ color: theme.textDim, padding: 14, fontSize: 13.5 }}>
                        No worktree diff or changed files recorded for this thread yet.
                      </Text>
                    )}
                  </View>
                )}
              </>
            )}

            {tab === 'checkpoints' && (
              <>
                <View style={styles.cpCreateRow}>
                  <TextInput
                    value={cpLabel}
                    onChangeText={setCpLabel}
                    placeholder="Checkpoint label (optional)"
                    placeholderTextColor={theme.textFaint}
                    style={[
                      styles.cpInput,
                      { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle, color: theme.textMain },
                    ]}
                  />
                  <TouchableOpacity
                    onPress={handleCreateCheckpoint}
                    style={[styles.cpBtn, { backgroundColor: theme.accentFill }]}
                  >
                    <BookmarkSimple size={16} color={theme.accentFg} weight="bold" />
                    <Text style={{ color: theme.accentFg, fontWeight: '600', fontSize: 13 }}>Save</Text>
                  </TouchableOpacity>
                </View>

                <View style={[styles.card, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
                  {checkpoints.length === 0 ? (
                    <Text style={{ color: theme.textDim, padding: 14, fontSize: 13.5 }}>
                      No checkpoints saved on this thread yet.
                    </Text>
                  ) : (
                    checkpoints.map((cp, idx) => (
                      <View
                        key={cp.id}
                        style={[
                          styles.listRow,
                          idx > 0 && { borderTopWidth: StyleSheet.hairlineWidth, borderTopColor: theme.borderSubtle },
                        ]}
                      >
                        <View style={{ flex: 1 }}>
                          <Text style={{ color: theme.textMain, fontSize: 14, fontWeight: '600' }}>
                            {cp.label || 'Checkpoint'}
                          </Text>
                          <Text style={{ color: theme.textDim, fontSize: 12 }}>
                            {relTime(cp.created_at_ms)}
                          </Text>
                        </View>
                        <TouchableOpacity
                          onPress={() => handleRestoreCheckpoint(cp.id)}
                          style={[styles.restoreBtn, { backgroundColor: theme.bgElevated }]}
                        >
                          <ArrowCounterClockwise size={14} color={theme.textMain} />
                          <Text style={{ color: theme.textMain, fontSize: 12.5, fontWeight: '600' }}>Restore</Text>
                        </TouchableOpacity>
                      </View>
                    ))
                  )}
                </View>
              </>
            )}

            {tab === 'checks' && (
              <>
                <View style={styles.checkActions}>
                  {(['build', 'test', 'full'] as const).map((profile) => (
                    <TouchableOpacity
                      key={profile}
                      onPress={() => handleRunChecks(profile)}
                      style={[styles.checkBtn, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
                    >
                      <Play size={14} color={theme.accent} weight="fill" />
                      <Text style={{ color: theme.textMain, fontWeight: '600', fontSize: 13, textTransform: 'capitalize' }}>
                        Run {profile}
                      </Text>
                    </TouchableOpacity>
                  ))}
                </View>
                {checksResult && (
                  <View style={[styles.card, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle, padding: 14, gap: 8 }]}>
                    <View style={{ flexDirection: 'row', alignItems: 'center', gap: 8 }}>
                      {checksResult.ok ? (
                        <CheckCircle size={18} color={theme.success} weight="fill" />
                      ) : (
                        <WarningCircle size={18} color={theme.error} weight="fill" />
                      )}
                      <Text style={{ color: theme.textMain, fontWeight: '700', fontSize: 14.5 }}>
                        {checksResult.ok ? 'Checks passed' : 'Checks failed'}
                      </Text>
                    </View>
                    {checksResult.summary ? (
                      <Text style={{ color: theme.textMuted, fontSize: 13 }}>{checksResult.summary}</Text>
                    ) : null}
                  </View>
                )}
              </>
            )}
          </ScrollView>
        </View>
      </View>
    </Modal>
  );
}

const styles = StyleSheet.create({
  wrap: { flex: 1, justifyContent: 'flex-end' },
  backdrop: { ...StyleSheet.absoluteFill, backgroundColor: 'rgba(0,0,0,0.55)' },
  sheet: {
    height: '82%',
    borderTopLeftRadius: 28,
    borderTopRightRadius: 28,
    borderWidth: 1,
    borderBottomWidth: 0,
    paddingHorizontal: 16,
    paddingTop: 10,
  },
  grabber: { alignSelf: 'center', width: 38, height: 4, borderRadius: 99, marginBottom: 10 },
  header: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', marginBottom: 12 },
  closeBtn: { width: 38, height: 38, borderRadius: 19, alignItems: 'center', justifyContent: 'center' },
  title: { fontSize: 17, fontWeight: '700' },
  tabs: { flexDirection: 'row', padding: 4, borderRadius: 14, gap: 4, marginBottom: 12 },
  tabPill: { flex: 1, alignItems: 'center', paddingVertical: 8, borderRadius: 10 },
  errBox: { padding: 10, borderRadius: 10, marginBottom: 10 },
  body: { flex: 1 },
  fileChip: { paddingHorizontal: 12, paddingVertical: 7, borderRadius: 99, borderWidth: 1 },
  patchBox: { borderRadius: 12, borderWidth: 1, maxHeight: 360 },
  card: { borderRadius: 16, borderWidth: 1, overflow: 'hidden' },
  listRow: { flexDirection: 'row', alignItems: 'center', padding: 13, gap: 10 },
  cpCreateRow: { flexDirection: 'row', gap: 8 },
  cpInput: { flex: 1, height: 44, borderRadius: 12, borderWidth: 1, paddingHorizontal: 12, fontSize: 14 },
  cpBtn: { flexDirection: 'row', alignItems: 'center', gap: 6, paddingHorizontal: 14, borderRadius: 12 },
  restoreBtn: { flexDirection: 'row', alignItems: 'center', gap: 5, paddingHorizontal: 10, paddingVertical: 7, borderRadius: 10 },
  checkActions: { flexDirection: 'row', gap: 8 },
  checkBtn: { flex: 1, flexDirection: 'row', alignItems: 'center', justifyContent: 'center', gap: 6, paddingVertical: 12, borderRadius: 12, borderWidth: 1 },
});
