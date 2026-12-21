import * as Haptics from 'expo-haptics';
import { useRouter } from 'expo-router';
import React, { useEffect, useState } from 'react';
import {
  ActivityIndicator,
  Alert,
  Image,
  Modal,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TouchableOpacity,
  View,
} from 'react-native';
import {
  ArrowCounterClockwise,
  CaretRight,
  GitBranch,
  GitDiff,
  HardDrives,
  Pause,
  Play,
  PlugsConnected,
  Plus,
  QrCode,
  WarningCircle,
  X,
} from 'phosphor-react-native';
import { ComposerBar } from '../../src/components/ComposerBar';
import { ThreadDiffSheet } from '../../src/components/ThreadDiffSheet';
import { TopChrome } from '../../src/components/TopChrome';
import { HaruApi } from '../../src/lib/api';
import { CREW_MEMBERS, crewMemberFor, type CrewMember } from '../../src/lib/crew';
import { isActiveRunStatus, relTime, shortName } from '../../src/lib/format';
import type { SupervisionBoard, ThreadWorktree } from '../../src/lib/types';
import { getActiveConn, useAppStore } from '../../src/store/useAppStore';
import { useThemePreference } from '../../src/theme/tokens';

export default function AgentsScreen() {
  const router = useRouter();
  const themeMode = useAppStore((s) => s.themeMode);
  const theme = useThemePreference(themeMode);

  const threads = useAppStore((s) => s.threads);
  const devices = useAppStore((s) => s.devices);
  const ports = useAppStore((s) => s.ports);
  const forwards = useAppStore((s) => s.forwards);
  const projects = useAppStore((s) => s.projects);
  const connState = useAppStore((s) => s.connState);
  const activeThread = useAppStore((s) => s.activeThread);
  const selectedProjectDir = useAppStore((s) => s.selectedProjectDir);

  const openThread = useAppStore((s) => s.openThread);
  const refreshAll = useAppStore((s) => s.refreshAll);
  const setWorktreeEnabled = useAppStore((s) => s.setWorktreeEnabled);

  const [featuredCrew, setFeaturedCrew] = useState<CrewMember>(CREW_MEMBERS[0]!);
  const [worktrees, setWorktrees] = useState<ThreadWorktree[]>([]);
  const [board, setBoard] = useState<SupervisionBoard | null>(null);
  const [loading, setLoading] = useState(false);
  const [launchModalOpen, setLaunchModalOpen] = useState(false);
  const [diffOpen, setDiffOpen] = useState(false);

  const loadAgentsData = async () => {
    const conn = getActiveConn();
    if (!conn) return;
    setLoading(true);
    try {
      const [wtRes, supRes] = await Promise.all([
        HaruApi.worktrees(conn, selectedProjectDir || undefined).catch(() => ({ worktrees: [] })),
        HaruApi.supervision(conn, selectedProjectDir || undefined).catch(() => null),
      ]);
      setWorktrees(wtRes.worktrees || []);
      if (supRes) setBoard(supRes);
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    if (connState === 'online') {
      void loadAgentsData();
    }
  }, [connState, selectedProjectDir]);

  const handleGate = async (gateId: string, approved: boolean) => {
    const conn = getActiveConn();
    if (!conn) return;
    try {
      await HaruApi.resolveSupervisionGate(conn, gateId, approved);
      void Haptics.notificationAsync(
        approved ? Haptics.NotificationFeedbackType.Success : Haptics.NotificationFeedbackType.Warning
      ).catch(() => {});
      await loadAgentsData();
    } catch (e) {
      Alert.alert('Gate action failed', e instanceof Error ? e.message : String(e));
    }
  };

  const handleTaskToggle = async (taskId: string, status: string) => {
    const conn = getActiveConn();
    if (!conn) return;
    try {
      const paused = status.toLowerCase().includes('pause');
      if (paused) {
        await HaruApi.resumeWorker(conn, taskId);
      } else {
        await HaruApi.pauseWorker(conn, taskId);
      }
      await loadAgentsData();
    } catch (e) {
      Alert.alert('Agent control failed', e instanceof Error ? e.message : String(e));
    }
  };

  const activeRuns = threads.filter((t) => isActiveRunStatus(t.status));
  const pendingGates = (board?.gates || []).filter((g) => g.status === 'pending');
  const recentThreads = threads.slice(0, 8);

  return (
    <View style={[styles.container, { backgroundColor: theme.bgDeep }]}>
      <TopChrome
        theme={theme}
        right={
          <View style={{ flexDirection: 'row', gap: 8 }}>
            <TouchableOpacity
              onPress={() => {
                if (connState === 'unpaired') {
                  router.push({ pathname: '/pair', params: { scan: '1' } });
                } else {
                  setWorktreeEnabled(true);
                  setLaunchModalOpen(true);
                }
              }}
              style={[
                styles.topIconBtn,
                { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle },
              ]}
              accessibilityLabel="New agent run"
            >
              <Plus size={18} color={theme.textMain} weight="bold" />
            </TouchableOpacity>
            <TouchableOpacity
              onPress={() => {
                void Haptics.selectionAsync().catch(() => {});
                void refreshAll();
                void loadAgentsData();
              }}
              style={[
                styles.topIconBtn,
                { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle },
              ]}
              accessibilityLabel="Refresh agents"
            >
              {loading ? (
                <ActivityIndicator size="small" color={theme.accent} />
              ) : (
                <ArrowCounterClockwise size={17} color={theme.textMain} />
              )}
            </TouchableOpacity>
          </View>
        }
      />

      <ScrollView
        contentContainerStyle={styles.scrollContent}
        showsVerticalScrollIndicator={false}
      >
        <Text style={[styles.pageTitle, { color: theme.textMain }]}>Agents</Text>

        {/* Crew Showcase Hero Card */}
        <View
          style={[
            styles.heroCard,
            { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
          ]}
        >
          <View style={styles.featuredAvatarWrap}>
            <Image
              source={featuredCrew.idle}
              style={styles.featuredAvatar}
              resizeMode="contain"
            />
          </View>

          <View style={styles.crewNamePill}>
            <Text style={[styles.crewMemberTitle, { color: theme.textMain }]}>
              {featuredCrew.name}
            </Text>
            <Text style={[styles.crewTagline, { color: theme.accent }]}>
              {featuredCrew.tagline}
            </Text>
          </View>

          <Text style={[styles.heroDesc, { color: theme.textDim }]}>
            {connState === 'online'
              ? `${activeRuns.length} running · ${board?.tasks.length || 0} supervised · ${worktrees.length} worktree(s)`
              : 'Pair with Aleph Desktop to dispatch crew agents across your workspaces and SSH devices.'}
          </Text>

          {/* Animated Crew Roster Strip */}
          <ScrollView
            horizontal
            showsHorizontalScrollIndicator={false}
            contentContainerStyle={styles.crewStrip}
          >
            {CREW_MEMBERS.map((member) => {
              const selected = member.id === featuredCrew.id;
              return (
                <TouchableOpacity
                  key={member.id}
                  onPress={() => {
                    void Haptics.selectionAsync().catch(() => {});
                    setFeaturedCrew(member);
                  }}
                  style={[
                    styles.crewChip,
                    {
                      backgroundColor: selected ? theme.accentSoft : theme.bgPanel,
                      borderColor: selected ? theme.accentBorder : theme.borderSubtle,
                    },
                  ]}
                >
                  <Image source={member.idle} style={styles.crewChipAvatar} resizeMode="contain" />
                  <Text
                    style={[
                      styles.crewChipName,
                      { color: selected ? theme.accent : theme.textMuted },
                    ]}
                  >
                    {member.name}
                  </Text>
                </TouchableOpacity>
              );
            })}
          </ScrollView>

          <TouchableOpacity
            onPress={() => {
              if (connState === 'unpaired') {
                router.push({ pathname: '/pair', params: { scan: '1' } });
              } else {
                setWorktreeEnabled(true);
                setLaunchModalOpen(true);
              }
            }}
            style={[
              styles.heroBtn,
              { backgroundColor: theme.mode === 'dark' ? '#F3F4F6' : theme.accentFill },
            ]}
          >
            {connState === 'unpaired' ? (
              <QrCode size={17} color={theme.mode === 'dark' ? '#111827' : '#FFFFFF'} weight="bold" />
            ) : null}
            <Text
              style={[
                styles.heroBtnText,
                { color: theme.mode === 'dark' ? '#111827' : '#FFFFFF' },
              ]}
            >
              {connState === 'unpaired' ? 'Scan Desktop QR' : `Dispatch ${featuredCrew.name}`}
            </Text>
          </TouchableOpacity>
        </View>

        {/* Desktop Resources Summary */}
        <View style={styles.metricRow}>
          <TouchableOpacity
            onPress={() => router.push('/devices')}
            style={[styles.metricCard, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
          >
            <HardDrives size={18} color={theme.tiles.devices} weight="bold" />
            <Text style={[styles.metricNum, { color: theme.textMain }]}>{devices.length}</Text>
            <Text style={[styles.metricLabel, { color: theme.textDim }]}>SSH Devices</Text>
          </TouchableOpacity>

          <TouchableOpacity
            onPress={() => router.push('/devices')}
            style={[styles.metricCard, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
          >
            <PlugsConnected size={18} color={theme.info} weight="bold" />
            <Text style={[styles.metricNum, { color: theme.textMain }]}>
              {ports.length + forwards.length}
            </Text>
            <Text style={[styles.metricLabel, { color: theme.textDim }]}>Ports & Tunnels</Text>
          </TouchableOpacity>

          <View
            style={[styles.metricCard, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
          >
            <GitBranch size={18} color={theme.accent} weight="bold" />
            <Text style={[styles.metricNum, { color: theme.textMain }]}>{worktrees.length}</Text>
            <Text style={[styles.metricLabel, { color: theme.textDim }]}>Worktrees</Text>
          </View>
        </View>

        {/* Pending Supervision Gates */}
        {pendingGates.length > 0 ? (
          <View style={styles.section}>
            <Text style={[styles.sectionTitle, { color: theme.warning }]}>
              Waiting Approval ({pendingGates.length})
            </Text>
            {pendingGates.map((g) => (
              <View
                key={g.id}
                style={[styles.gateCard, { backgroundColor: theme.bgSurface, borderColor: theme.warning }]}
              >
                <View style={styles.gateHead}>
                  <WarningCircle size={17} color={theme.warning} weight="fill" />
                  <Text style={[styles.rowTitle, { color: theme.textMain, flex: 1 }]}>{g.title}</Text>
                </View>
                <Text style={[styles.rowSub, { color: theme.textMuted }]}>{g.reason}</Text>
                <View style={styles.gateBtns}>
                  <TouchableOpacity
                    onPress={() => void handleGate(g.id, false)}
                    style={[styles.gateBtnSec, { backgroundColor: theme.bgPanel }]}
                  >
                    <Text style={{ color: theme.textMain, fontWeight: '700', fontSize: 13 }}>Deny</Text>
                  </TouchableOpacity>
                  <TouchableOpacity
                    onPress={() => void handleGate(g.id, true)}
                    style={[styles.gateBtnPri, { backgroundColor: theme.accentFill }]}
                  >
                    <Text style={{ color: '#FFFFFF', fontWeight: '700', fontSize: 13 }}>Approve</Text>
                  </TouchableOpacity>
                </View>
              </View>
            ))}
          </View>
        ) : null}

        {/* Active Runs */}
        {activeRuns.length > 0 ? (
          <View style={styles.section}>
            <Text style={[styles.sectionTitle, { color: theme.accent }]}>
              Active Agents ({activeRuns.length})
            </Text>
            {activeRuns.map((t) => {
              const crew = crewMemberFor(t.thread_id);
              return (
                <TouchableOpacity
                  key={t.thread_id}
                  onPress={() => {
                    void openThread(t.thread_id);
                    router.push('/(tabs)');
                  }}
                  style={[styles.rowCard, { backgroundColor: theme.bgSurface, borderColor: theme.accentBorder }]}
                >
                  <Image source={crew.idle} style={styles.rowAvatar} resizeMode="contain" />
                  <View style={{ flex: 1 }}>
                    <Text style={[styles.rowTitle, { color: theme.textMain }]} numberOfLines={1}>
                      {t.latest_prompt || `${crew.name} agent`}
                    </Text>
                    <Text style={[styles.rowSub, { color: theme.textDim }]}>
                      {crew.name} · {shortName(t.project_dir)} · {t.status}
                    </Text>
                  </View>
                  <ActivityIndicator size="small" color={theme.accent} />
                </TouchableOpacity>
              );
            })}
          </View>
        ) : null}

        {/* Supervised Crew Tasks */}
        {(board?.tasks.length || 0) > 0 ? (
          <View style={styles.section}>
            <Text style={[styles.sectionTitle, { color: theme.textDim }]}>
              Supervised Crew ({board!.tasks.length})
            </Text>
            {board!.tasks.slice(0, 6).map((task) => {
              const crew = crewMemberFor(task.title || task.id);
              const paused = task.status.toLowerCase().includes('pause');
              const dispatch = board!.dispatches.find((d) => d.task_id === task.id);
              return (
                <View
                  key={task.id}
                  style={[styles.rowCard, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
                >
                  <Image source={crew.idle} style={styles.rowAvatar} resizeMode="contain" />
                  <TouchableOpacity
                    style={{ flex: 1 }}
                    onPress={() => {
                      if (dispatch?.thread_id) {
                        void openThread(dispatch.thread_id);
                        router.push('/(tabs)');
                      }
                    }}
                  >
                    <Text style={[styles.rowTitle, { color: theme.textMain }]} numberOfLines={1}>
                      {task.title}
                    </Text>
                    <Text style={[styles.rowSub, { color: theme.textDim }]}>
                      {crew.name} · {shortName(task.project_dir)} · {task.status}
                    </Text>
                  </TouchableOpacity>
                  <TouchableOpacity
                    onPress={() => void handleTaskToggle(task.id, task.status)}
                    style={[styles.pausePill, { backgroundColor: theme.bgPanel }]}
                  >
                    {paused ? (
                      <Play size={13} color={theme.success} weight="fill" />
                    ) : (
                      <Pause size={13} color={theme.warning} weight="fill" />
                    )}
                  </TouchableOpacity>
                </View>
              );
            })}
          </View>
        ) : null}

        {/* Thread Worktrees */}
        {worktrees.length > 0 ? (
          <View style={styles.section}>
            <Text style={[styles.sectionTitle, { color: theme.textDim }]}>
              Agent Worktrees ({worktrees.length})
            </Text>
            {worktrees.map((wt) => (
              <TouchableOpacity
                key={wt.thread_id}
                onPress={async () => {
                  await openThread(wt.thread_id);
                  setDiffOpen(true);
                }}
                style={[styles.rowCard, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
              >
                <GitBranch size={18} color={theme.accent} />
                <View style={{ flex: 1 }}>
                  <Text style={[styles.rowTitle, { color: theme.textMain }]} numberOfLines={1}>
                    {wt.branch}
                  </Text>
                  <Text style={[styles.rowSub, { color: theme.textDim }]} numberOfLines={1}>
                    {shortName(wt.project_dir)} · base {wt.base_ref}
                  </Text>
                </View>
                <GitDiff size={17} color={theme.textMuted} />
              </TouchableOpacity>
            ))}
          </View>
        ) : null}

        {/* Recent Agent Sessions */}
        <View style={styles.section}>
          <Text style={[styles.sectionTitle, { color: theme.textDim }]}>
            Recent Sessions
          </Text>
          {recentThreads.length === 0 ? (
            <Text style={[styles.emptyNote, { color: theme.textDim }]}>
              {connState === 'online'
                ? 'No agent sessions yet. Tap Dispatch above to start one.'
                : 'Pair a Aleph Desktop host to sync live threads, agents, and devices.'}
            </Text>
          ) : (
            recentThreads.map((t) => {
              const crew = crewMemberFor(t.thread_id);
              return (
                <TouchableOpacity
                  key={t.thread_id}
                  onPress={() => {
                    void openThread(t.thread_id);
                    router.push('/(tabs)');
                  }}
                  style={[styles.rowCard, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
                >
                  <Image source={crew.idle} style={styles.rowAvatar} resizeMode="contain" />
                  <View style={{ flex: 1 }}>
                    <Text style={[styles.rowTitle, { color: theme.textMain }]} numberOfLines={1}>
                      {t.latest_prompt || `${crew.name} session`}
                    </Text>
                    <Text style={[styles.rowSub, { color: theme.textDim }]}>
                      {shortName(t.project_dir)} · {relTime(t.updated_at_ms)} · {t.session_count} run(s)
                    </Text>
                  </View>
                  <CaretRight size={16} color={theme.textDim} />
                </TouchableOpacity>
              );
            })
          )}
        </View>
      </ScrollView>

      {/* Dispatch Agent Modal */}
      <Modal
        visible={launchModalOpen}
        transparent
        animationType="slide"
        onRequestClose={() => setLaunchModalOpen(false)}
      >
        <View style={styles.modalBackdrop}>
          <Pressable style={StyleSheet.absoluteFill} onPress={() => setLaunchModalOpen(false)} />
          <View
            style={[
              styles.launchSheet,
              { backgroundColor: theme.bgDeep, borderColor: theme.borderSubtle },
            ]}
          >
            <View style={styles.launchHead}>
              <View style={{ flexDirection: 'row', alignItems: 'center', gap: 10 }}>
                <Image source={featuredCrew.idle} style={styles.rowAvatar} resizeMode="contain" />
                <Text style={[styles.launchTitle, { color: theme.textMain }]}>
                  Dispatch {featuredCrew.name}
                </Text>
              </View>
              <TouchableOpacity onPress={() => setLaunchModalOpen(false)}>
                <X size={20} color={theme.textMain} />
              </TouchableOpacity>
            </View>
            <Text style={[styles.launchSub, { color: theme.textDim }]}>
              Workspace: {shortName(selectedProjectDir || projects[0]?.path) || 'Desktop default'} · Worktree enabled
            </Text>
            <ComposerBar
              theme={theme}
              draftKey="__agent_new__"
              placeholder={`Ask ${featuredCrew.name} to investigate, build, or deploy…`}
              projectDirOverride={selectedProjectDir || projects[0]?.path}
              onSubmitted={() => {
                setLaunchModalOpen(false);
                router.push('/(tabs)');
              }}
            />
          </View>
        </View>
      </Modal>

      <ThreadDiffSheet
        visible={diffOpen}
        thread={activeThread}
        theme={theme}
        onClose={() => setDiffOpen(false)}
      />
    </View>
  );
}

const styles = StyleSheet.create({
  container: { flex: 1 },
  topIconBtn: {
    width: 40,
    height: 40,
    borderRadius: 20,
    borderWidth: 1,
    alignItems: 'center',
    justifyContent: 'center',
  },
  scrollContent: {
    paddingHorizontal: 18,
    paddingTop: 6,
    paddingBottom: 32,
    gap: 16,
  },
  pageTitle: {
    fontSize: 30,
    fontWeight: '700',
    letterSpacing: -0.6,
  },
  heroCard: {
    borderWidth: 1,
    borderRadius: 22,
    padding: 18,
    alignItems: 'center',
    gap: 10,
  },
  featuredAvatarWrap: {
    width: 88,
    height: 88,
    alignItems: 'center',
    justifyContent: 'center',
  },
  featuredAvatar: {
    width: 86,
    height: 86,
  },
  crewNamePill: {
    alignItems: 'center',
    gap: 2,
  },
  crewMemberTitle: {
    fontSize: 20,
    fontWeight: '700',
    letterSpacing: -0.3,
  },
  crewTagline: {
    fontSize: 13,
    fontWeight: '600',
  },
  heroDesc: {
    fontSize: 13.5,
    lineHeight: 19,
    textAlign: 'center',
    maxWidth: 300,
  },
  crewStrip: {
    gap: 8,
    paddingVertical: 4,
    paddingHorizontal: 2,
  },
  crewChip: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 6,
    borderWidth: 1,
    borderRadius: 999,
    paddingHorizontal: 10,
    paddingVertical: 5,
  },
  crewChipAvatar: {
    width: 24,
    height: 24,
  },
  crewChipName: {
    fontSize: 12,
    fontWeight: '600',
  },
  heroBtn: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 7,
    marginTop: 4,
    borderRadius: 999,
    paddingHorizontal: 22,
    paddingVertical: 12,
  },
  heroBtnText: {
    fontSize: 15,
    fontWeight: '700',
  },
  metricRow: {
    flexDirection: 'row',
    gap: 10,
  },
  metricCard: {
    flex: 1,
    borderWidth: 1,
    borderRadius: 16,
    padding: 12,
    gap: 4,
  },
  metricNum: {
    fontSize: 20,
    fontWeight: '700',
    marginTop: 2,
  },
  metricLabel: {
    fontSize: 11.5,
    fontWeight: '600',
  },
  section: {
    gap: 8,
  },
  sectionTitle: {
    fontSize: 12.5,
    fontWeight: '700',
    textTransform: 'uppercase',
    letterSpacing: 0.5,
    marginLeft: 2,
  },
  gateCard: {
    borderWidth: 1,
    borderRadius: 16,
    padding: 13,
    gap: 8,
  },
  gateHead: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 7,
  },
  gateBtns: {
    flexDirection: 'row',
    gap: 8,
    marginTop: 2,
  },
  gateBtnSec: {
    flex: 1,
    borderRadius: 999,
    paddingVertical: 9,
    alignItems: 'center',
  },
  gateBtnPri: {
    flex: 1.3,
    borderRadius: 999,
    paddingVertical: 9,
    alignItems: 'center',
  },
  rowCard: {
    flexDirection: 'row',
    alignItems: 'center',
    borderWidth: 1,
    borderRadius: 16,
    paddingHorizontal: 13,
    paddingVertical: 11,
    gap: 11,
  },
  rowAvatar: {
    width: 34,
    height: 34,
  },
  rowTitle: {
    fontSize: 14.5,
    fontWeight: '600',
  },
  rowSub: {
    fontSize: 12,
    marginTop: 2,
  },
  pausePill: {
    width: 32,
    height: 32,
    borderRadius: 16,
    alignItems: 'center',
    justifyContent: 'center',
  },
  emptyNote: {
    fontSize: 13.5,
    paddingVertical: 6,
  },
  modalBackdrop: {
    flex: 1,
    backgroundColor: 'rgba(0,0,0,0.6)',
    justifyContent: 'flex-end',
  },
  launchSheet: {
    borderTopLeftRadius: 24,
    borderTopRightRadius: 24,
    borderTopWidth: 1,
    paddingTop: 16,
    paddingBottom: 24,
    gap: 6,
  },
  launchHead: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    paddingHorizontal: 18,
  },
  launchTitle: {
    fontSize: 18,
    fontWeight: '700',
  },
  launchSub: {
    fontSize: 12.5,
    paddingHorizontal: 18,
    marginBottom: 4,
  },
});
