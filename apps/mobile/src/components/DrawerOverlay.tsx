import * as Haptics from 'expo-haptics';
import { useRouter } from 'expo-router';
import React, { useEffect, useMemo, useState } from 'react';
import {
  Alert,
  BackHandler,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  TouchableOpacity,
  View,
  useWindowDimensions,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import {
  BookmarkSimple,
  CaretDown,
  Desktop,
  Folder,
  Gear,
  HardDrives,
  MagnifyingGlass,
  NotePencil,
  QrCode,
  Robot,
  SquaresFour,
  Trash,
  X,
} from 'phosphor-react-native';
import { isActiveRunStatus, relTime, shortName } from '../lib/format';
import { useAppStore } from '../store/useAppStore';
import type { HaruTheme } from '../theme/tokens';
import { LatticeLoader } from './LatticeLoader';

/** Sidebar width for a window width; the root layout offsets content by the same value. */
export function drawerWidthFor(windowWidth: number): number {
  return Math.min(344, Math.round(windowWidth * 0.84));
}

/**
 * The sidebar panel. It lives in its own layer in the root layout: the
 * message content slides right underneath it when the drawer opens, so
 * this panel must stay mounted (no Modal) and simply render full-height.
 */
export function DrawerOverlay({ theme }: { theme: HaruTheme }) {
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const { width: windowWidth } = useWindowDimensions();
  const drawerWidth = drawerWidthFor(windowWidth);

  const drawerOpen = useAppStore((s) => s.drawerOpen);
  const setDrawerOpen = useAppStore((s) => s.setDrawerOpen);
  const hosts = useAppStore((s) => s.hosts);
  const activeHostId = useAppStore((s) => s.activeHostId);
  const connState = useAppStore((s) => s.connState);
  const projects = useAppStore((s) => s.projects);
  const threads = useAppStore((s) => s.threads);
  const activeThreadId = useAppStore((s) => s.activeThreadId);
  const pinnedThreads = useAppStore((s) => s.pinnedThreads);
  const pinnedProjects = useAppStore((s) => s.pinnedProjects);

  const switchHost = useAppStore((s) => s.switchHost);
  const openThread = useAppStore((s) => s.openThread);
  const clearActiveThread = useAppStore((s) => s.clearActiveThread);
  const togglePinThread = useAppStore((s) => s.togglePinThread);
  const deleteThread = useAppStore((s) => s.deleteThread);
  const setSelectedProjectDir = useAppStore((s) => s.setSelectedProjectDir);

  const [hostMenuOpen, setHostMenuOpen] = useState(false);
  const [searchOpen, setSearchOpen] = useState(false);
  const [query, setQuery] = useState('');

  const activeHost = hosts.find((h) => h.id === activeHostId);
  const qLower = query.trim().toLowerCase();

  const pinnedProjectItems = useMemo(
    () =>
      pinnedProjects
        .map((dir) => projects.find((p) => p.path === dir) || { id: dir, name: shortName(dir), path: dir })
        .filter((p) => !qLower || p.name.toLowerCase().includes(qLower)),
    [pinnedProjects, projects, qLower]
  );

  const pinnedThreadItems = useMemo(
    () =>
      threads.filter(
        (t) =>
          pinnedThreads.includes(t.thread_id) &&
          (!qLower ||
            t.latest_prompt.toLowerCase().includes(qLower) ||
            shortName(t.project_dir).toLowerCase().includes(qLower))
      ),
    [threads, pinnedThreads, qLower]
  );

  const recentThreads = useMemo(
    () =>
      threads.filter(
        (t) =>
          !pinnedThreads.includes(t.thread_id) &&
          (!qLower ||
            t.latest_prompt.toLowerCase().includes(qLower) ||
            shortName(t.project_dir).toLowerCase().includes(qLower))
      ),
    [threads, pinnedThreads, qLower]
  );

  const navigateAndClose = (path: string) => {
    setDrawerOpen(false);
    router.push(path as never);
  };

  const confirmThreadAction = (threadId: string, prompt: string, dir: string) => {
    const isPinned = pinnedThreads.includes(threadId);
    Alert.alert(prompt.slice(0, 60) || 'Thread', undefined, [
      {
        text: isPinned ? 'Unpin' : 'Pin to top',
        onPress: () => togglePinThread(threadId),
      },
      {
        text: 'Delete thread',
        style: 'destructive',
        onPress: () => void deleteThread(threadId, dir),
      },
      { text: 'Cancel', style: 'cancel' },
    ]);
  };

  const statusColor =
    connState === 'online'
      ? theme.success
      : connState === 'reconnecting'
        ? theme.warning
        : theme.error;

  useEffect(() => {
    if (!drawerOpen) return;
    const sub = BackHandler.addEventListener('hardwareBackPress', () => {
      setDrawerOpen(false);
      return true;
    });
    return () => sub.remove();
  }, [drawerOpen, setDrawerOpen]);

  return (
        <View
          style={[
            styles.drawer,
            {
              width: drawerWidth,
              backgroundColor: theme.bgDeep,
              borderRightColor: theme.borderSubtle,
              paddingTop: Math.max(14, insets.top + 8),
              // Below the footer: keeps the New/utility pills clear of the
              // gesture bar / home indicator and thumb-reachable.
              paddingBottom: Math.max(16, insets.bottom + 12),
            },
          ]}
        >
          {/* Active desktop host switcher */}
          <View style={styles.hostWrap}>
            <TouchableOpacity
              onPress={() => setHostMenuOpen((v) => !v)}
              style={[
                styles.hostCard,
                { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
              ]}
            >
              <View style={[styles.hostDot, { backgroundColor: statusColor }]} />
              <View style={{ flex: 1 }}>
                <Text style={[styles.hostName, { color: theme.textMain }]} numberOfLines={1}>
                  {activeHost ? activeHost.label : 'Pair Aleph Desktop'}
                </Text>
                <Text style={[styles.hostMeta, { color: theme.textDim }]} numberOfLines={1}>
                  {activeHost
                    ? `${activeHost.scope.toUpperCase()} · ${connState}`
                    : 'Tap Pair to connect'}
                </Text>
              </View>
              {hosts.length > 1 ? <CaretDown size={15} color={theme.textDim} /> : null}
            </TouchableOpacity>

            <TouchableOpacity
              onPress={() => navigateAndClose('/pair')}
              style={[styles.qrBtn, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
              accessibilityLabel="Pair desktop host"
            >
              <QrCode size={18} color={theme.textMain} />
            </TouchableOpacity>
          </View>

          {hostMenuOpen && hosts.length > 0 ? (
            <View style={[styles.hostDropdown, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
              {hosts.map((h) => (
                <TouchableOpacity
                  key={h.id}
                  onPress={() => {
                    setHostMenuOpen(false);
                    void switchHost(h.id);
                  }}
                  style={styles.hostDropRow}
                >
                  <Desktop size={15} color={h.id === activeHostId ? theme.accent : theme.textMuted} />
                  <Text
                    style={[
                      styles.hostDropLabel,
                      { color: h.id === activeHostId ? theme.accent : theme.textMain },
                    ]}
                    numberOfLines={1}
                  >
                    {h.label}
                  </Text>
                </TouchableOpacity>
              ))}
            </View>
          ) : null}

          {searchOpen ? (
            <View
              style={[
                styles.searchRow,
                { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
              ]}
            >
              <MagnifyingGlass size={16} color={theme.textDim} />
              <TextInput
                value={query}
                onChangeText={setQuery}
                placeholder="Search threads & projects…"
                placeholderTextColor={theme.textDim}
                autoFocus
                style={[styles.searchInput, { color: theme.textMain }]}
              />
              {query ? (
                <TouchableOpacity
                  onPress={() => setQuery('')}
                  hitSlop={10}
                  style={styles.searchClearBtn}
                  accessibilityLabel="Clear search"
                >
                  <X size={15} color={theme.textDim} />
                </TouchableOpacity>
              ) : null}
            </View>
          ) : null}

          <ScrollView showsVerticalScrollIndicator={false} style={styles.scroll}>
            {/* Top Navigation Links (ChatGPT/Claude screenshot style) */}
            <View style={styles.navBlock}>
              <TouchableOpacity
                onPress={() => navigateAndClose('/(tabs)/projects')}
                style={styles.navItem}
              >
                <Folder size={20} color={theme.textMain} />
                <Text style={[styles.navLabel, { color: theme.textMain }]}>Projects</Text>
              </TouchableOpacity>

              <TouchableOpacity
                onPress={() => navigateAndClose('/(tabs)/agents')}
                style={styles.navItem}
              >
                <Robot size={20} color={theme.textMain} />
                <Text style={[styles.navLabel, { color: theme.textMain }]}>Agents</Text>
              </TouchableOpacity>

              <TouchableOpacity
                onPress={() => navigateAndClose('/devices')}
                style={styles.navItem}
              >
                <HardDrives size={20} color={theme.textMain} />
                <Text style={[styles.navLabel, { color: theme.textMain }]}>Devices & SSH</Text>
              </TouchableOpacity>

              <TouchableOpacity
                onPress={() => navigateAndClose('/(tabs)/more')}
                style={styles.navItem}
              >
                <SquaresFour size={20} color={theme.textMain} />
                <Text style={[styles.navLabel, { color: theme.textMain }]}>More</Text>
              </TouchableOpacity>
            </View>

            {/* Pinned */}
            {(pinnedProjectItems.length > 0 || pinnedThreadItems.length > 0) ? (
              <View style={styles.section}>
                <Text style={[styles.sectionHeader, { color: theme.textDim }]}>Pinned</Text>
                {pinnedProjectItems.map((p) => (
                  <TouchableOpacity
                    key={`pin-proj-${p.path}`}
                    onPress={() => {
                      setSelectedProjectDir(p.path);
                      setDrawerOpen(false);
                      router.push({ pathname: '/project', params: { dir: p.path } });
                    }}
                    style={styles.threadRow}
                  >
                    <Folder size={17} color={theme.tiles.projects} />
                    <Text style={[styles.threadTitle, { color: theme.textMain }]} numberOfLines={1}>
                      {p.name}
                    </Text>
                  </TouchableOpacity>
                ))}
                {pinnedThreadItems.map((t) => {
                  const active = t.thread_id === activeThreadId;
                  return (
                    <TouchableOpacity
                      key={`pin-thr-${t.thread_id}`}
                      onPress={() => {
                        setDrawerOpen(false);
                        void openThread(t.thread_id);
                        router.push('/(tabs)');
                      }}
                      onLongPress={() =>
                        confirmThreadAction(t.thread_id, t.latest_prompt, t.project_dir)
                      }
                      style={[
                        styles.threadRow,
                        active && { backgroundColor: theme.overlayActive },
                      ]}
                    >
                      <BookmarkSimple size={16} color={theme.accent} weight="fill" />
                      <Text style={[styles.threadTitle, { color: theme.textMain }]} numberOfLines={1}>
                        {t.latest_prompt || 'Untitled thread'}
                      </Text>
                    </TouchableOpacity>
                  );
                })}
              </View>
            ) : null}

            {/* Recents / Chats */}
            <View style={styles.section}>
              <Text style={[styles.sectionHeader, { color: theme.textDim }]}>Chats</Text>
              {recentThreads.length === 0 ? (
                <Text style={[styles.emptyHint, { color: theme.textDim }]}>
                  {activeHost ? 'No matching chats on this host yet.' : 'Pair a Aleph host to see chats.'}
                </Text>
              ) : (
                recentThreads.map((t) => {
                  const active = t.thread_id === activeThreadId;
                  const running = isActiveRunStatus(t.status);
                  return (
                    <TouchableOpacity
                      key={t.thread_id}
                      onPress={() => {
                        void Haptics.selectionAsync().catch(() => {});
                        setDrawerOpen(false);
                        void openThread(t.thread_id);
                        router.push('/(tabs)');
                      }}
                      onLongPress={() =>
                        confirmThreadAction(t.thread_id, t.latest_prompt, t.project_dir)
                      }
                      style={[
                        styles.chatItem,
                        active && { backgroundColor: theme.overlayActive },
                      ]}
                    >
                      <View style={{ flex: 1 }}>
                        <Text
                          style={[
                            styles.chatPrompt,
                            { color: active ? theme.accent : theme.textMain },
                          ]}
                          numberOfLines={1}
                        >
                          {t.latest_prompt || 'Untitled session'}
                        </Text>
                        <Text style={[styles.chatMeta, { color: theme.textDim }]} numberOfLines={1}>
                          {shortName(t.project_dir) || 'Workspace'} · {relTime(t.updated_at_ms)}
                        </Text>
                      </View>
                      {running ? (
                        <LatticeLoader color={theme.accent} size={24} />
                      ) : (
                        <TouchableOpacity
                          onPress={() =>
                            confirmThreadAction(t.thread_id, t.latest_prompt, t.project_dir)
                          }
                          hitSlop={8}
                          style={styles.trashBtn}
                          accessibilityLabel="Thread actions"
                        >
                          <Trash size={14} color={theme.textFaint} />
                        </TouchableOpacity>
                      )}
                    </TouchableOpacity>
                  );
                })
              )}
            </View>
          </ScrollView>

          {/* Bottom Bar: Cobalt "+ New" Pill + Search/Settings Pill (Screenshot 10) */}
          <View style={styles.footer}>
            <TouchableOpacity
              onPress={() => {
                void Haptics.impactAsync(Haptics.ImpactFeedbackStyle.Light).catch(() => {});
                clearActiveThread();
                setDrawerOpen(false);
                router.push('/(tabs)');
              }}
              style={[styles.newPill, { backgroundColor: theme.accentFill }]}
            >
              <NotePencil size={18} color="#FFFFFF" weight="bold" />
              <Text style={styles.newPillText}>New</Text>
            </TouchableOpacity>

            <View
              style={[
                styles.utilityPill,
                { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
              ]}
            >
              <TouchableOpacity
                onPress={() => setSearchOpen((v) => !v)}
                style={styles.utilIconBtn}
                accessibilityLabel="Search chats"
              >
                <MagnifyingGlass
                  size={19}
                  color={searchOpen ? theme.accent : theme.textMain}
                  weight="bold"
                />
              </TouchableOpacity>
              <View style={[styles.utilDivider, { backgroundColor: theme.borderSubtle }]} />
              <TouchableOpacity
                onPress={() => navigateAndClose('/settings')}
                style={styles.utilIconBtn}
                accessibilityLabel="Open settings"
              >
                <Gear size={19} color={theme.textMain} />
              </TouchableOpacity>
            </View>
          </View>
        </View>
  );
}

const styles = StyleSheet.create({
  drawer: {
    height: '100%',
    borderRightWidth: StyleSheet.hairlineWidth,
    paddingHorizontal: 14,
  },
  hostWrap: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
    marginBottom: 10,
  },
  hostCard: {
    flex: 1,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 9,
    borderWidth: 1,
    borderRadius: 14,
    paddingHorizontal: 11,
    paddingVertical: 9,
  },
  hostDot: {
    width: 9,
    height: 9,
    borderRadius: 5,
  },
  hostName: {
    fontSize: 13.5,
    fontWeight: '700',
  },
  hostMeta: {
    fontSize: 11,
    marginTop: 1,
  },
  qrBtn: {
    width: 44,
    height: 44,
    borderRadius: 13,
    borderWidth: 1,
    alignItems: 'center',
    justifyContent: 'center',
  },
  hostDropdown: {
    borderWidth: 1,
    borderRadius: 12,
    padding: 4,
    marginBottom: 10,
  },
  hostDropRow: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
    minHeight: 44,
    paddingHorizontal: 10,
    paddingVertical: 11,
    borderRadius: 8,
  },
  hostDropLabel: {
    flex: 1,
    fontSize: 13,
    fontWeight: '600',
  },
  searchRow: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
    minHeight: 44,
    borderWidth: 1,
    borderRadius: 12,
    paddingHorizontal: 10,
    paddingVertical: 11,
    marginBottom: 8,
  },
  searchInput: {
    flex: 1,
    fontSize: 14,
    padding: 0,
  },
  searchClearBtn: {
    width: 36,
    height: 36,
    alignItems: 'center',
    justifyContent: 'center',
  },
  scroll: {
    flex: 1,
  },
  navBlock: {
    gap: 2,
    marginBottom: 8,
  },
  navItem: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 13,
    minHeight: 44,
    paddingHorizontal: 8,
    paddingVertical: 12,
    borderRadius: 12,
  },
  navLabel: {
    fontSize: 16,
    fontWeight: '600',
  },
  section: {
    marginTop: 6,
    marginBottom: 4,
    gap: 2,
  },
  sectionHeader: {
    fontSize: 12.5,
    fontWeight: '600',
    paddingHorizontal: 8,
    marginBottom: 2,
  },
  threadRow: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 10,
    minHeight: 44,
    paddingHorizontal: 9,
    paddingVertical: 12,
    borderRadius: 11,
  },
  threadTitle: {
    flex: 1,
    fontSize: 14.5,
    fontWeight: '500',
  },
  emptyHint: {
    fontSize: 13,
    paddingHorizontal: 9,
    paddingVertical: 8,
  },
  chatItem: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
    minHeight: 48,
    paddingHorizontal: 9,
    paddingVertical: 9,
    borderRadius: 11,
  },
  trashBtn: {
    width: 36,
    height: 36,
    alignItems: 'center',
    justifyContent: 'center',
  },
  chatPrompt: {
    fontSize: 14.5,
    fontWeight: '500',
  },
  chatMeta: {
    fontSize: 11.5,
    marginTop: 2,
  },
  footer: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    paddingTop: 10,
    gap: 10,
  },
  newPill: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 7,
    minHeight: 44,
    borderRadius: 999,
    paddingHorizontal: 18,
    paddingVertical: 13,
  },
  newPillText: {
    color: '#FFFFFF',
    fontSize: 15,
    fontWeight: '700',
  },
  utilityPill: {
    flexDirection: 'row',
    alignItems: 'center',
    borderWidth: 1,
    borderRadius: 999,
    height: 44,
    paddingHorizontal: 6,
  },
  utilIconBtn: {
    width: 44,
    height: 44,
    alignItems: 'center',
    justifyContent: 'center',
  },
  utilDivider: {
    width: StyleSheet.hairlineWidth,
    height: 20,
  },
});
