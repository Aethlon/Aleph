import * as Haptics from 'expo-haptics';
import { useLocalSearchParams, useRouter } from 'expo-router';
import React, { useEffect, useState } from 'react';
import {
  ActivityIndicator,
  Modal,
  ScrollView,
  StyleSheet,
  Text,
  TouchableOpacity,
  View,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import {
  ArrowLeft,
  BookmarkSimple,
  CaretRight,
  ChatCircle,
  FileCode,
  Folder,
  GitBranch,
  NotePencil,
  X,
} from 'phosphor-react-native';
import { HaruApi } from '../src/lib/api';
import { formatBytes, relTime, shortDir, shortName } from '../src/lib/format';
import type { FileEntry, FileReadResult, ScmBranchItem } from '../src/lib/types';
import { getActiveConn, useAppStore } from '../src/store/useAppStore';
import { useThemePreference } from '../src/theme/tokens';

export default function ProjectDetailScreen() {
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const params = useLocalSearchParams<{ dir?: string }>();
  const themeMode = useAppStore((s) => s.themeMode);
  const theme = useThemePreference(themeMode);

  const threads = useAppStore((s) => s.threads);
  const pinnedProjects = useAppStore((s) => s.pinnedProjects);
  const togglePinProject = useAppStore((s) => s.togglePinProject);
  const setSelectedProjectDir = useAppStore((s) => s.setSelectedProjectDir);
  const clearActiveThread = useAppStore((s) => s.clearActiveThread);
  const openThread = useAppStore((s) => s.openThread);

  const dir = typeof params.dir === 'string' ? params.dir : '';
  const pinned = Boolean(dir && pinnedProjects.includes(dir));
  const projectThreads = threads.filter((t) => t.project_dir === dir);

  const [branches, setBranches] = useState<ScmBranchItem[]>([]);
  const [relPath, setRelPath] = useState('.');
  const [entries, setEntries] = useState<FileEntry[]>([]);
  const [loadingFiles, setLoadingFiles] = useState(false);
  const [openFile, setOpenFile] = useState<FileReadResult | null>(null);

  const loadFiles = async (sub = relPath) => {
    const conn = getActiveConn();
    if (!conn || !dir) return;
    setLoadingFiles(true);
    try {
      const res = await HaruApi.listFiles(conn, dir, sub);
      setEntries(res.entries || []);
      setRelPath(sub);
    } finally {
      setLoadingFiles(false);
    }
  };

  useEffect(() => {
    const conn = getActiveConn();
    if (!conn || !dir) return;
    setSelectedProjectDir(dir);
    void HaruApi.projectBranches(conn, dir)
      .then((res) => setBranches(res.branches || []))
      .catch(() => {});
    void loadFiles('.');
  }, [dir]);

  const readFile = async (path: string) => {
    const conn = getActiveConn();
    if (!conn || !dir) return;
    setLoadingFiles(true);
    try {
      const res = await HaruApi.readFile(conn, dir, path, 600);
      setOpenFile(res);
    } finally {
      setLoadingFiles(false);
    }
  };

  const parentRel = (p: string) => {
    if (!p || p === '.') return '.';
    const parts = p.split('/').filter(Boolean);
    parts.pop();
    return parts.length ? parts.join('/') : '.';
  };

  return (
    <View style={[styles.container, { backgroundColor: theme.bgDeep, paddingTop: Math.max(10, insets.top + 4) }]}>
      <View style={styles.header}>
        <TouchableOpacity
          onPress={() => router.back()}
          style={[styles.circleBtn, { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle }]}
        >
          <ArrowLeft size={18} color={theme.textMain} />
        </TouchableOpacity>

        <View style={{ flex: 1 }}>
          <Text style={[styles.title, { color: theme.textMain }]} numberOfLines={1}>
            {shortName(dir) || 'Project'}
          </Text>
          <Text style={{ color: theme.textDim, fontSize: 11.5 }} numberOfLines={1}>
            {shortDir(dir)}
          </Text>
        </View>

        <TouchableOpacity
          onPress={() => {
            if (dir) {
              void Haptics.selectionAsync().catch(() => {});
              togglePinProject(dir);
            }
          }}
          style={[styles.circleBtn, { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle }]}
        >
          <BookmarkSimple
            size={18}
            color={pinned ? theme.accent : theme.textMain}
            weight={pinned ? 'fill' : 'regular'}
          />
        </TouchableOpacity>

        <TouchableOpacity
          onPress={() => {
            if (dir) setSelectedProjectDir(dir);
            clearActiveThread();
            router.push('/(tabs)');
          }}
          style={[styles.circleBtn, { backgroundColor: theme.accentFill, borderColor: theme.accentFill }]}
        >
          <NotePencil size={18} color="#FFFFFF" weight="bold" />
        </TouchableOpacity>
      </View>

      <ScrollView contentContainerStyle={[styles.scroll, { paddingBottom: insets.bottom + 24 }]}>
        {/* Branches */}
        {branches.length > 0 ? (
          <ScrollView horizontal showsHorizontalScrollIndicator={false} contentContainerStyle={styles.branchRow}>
            {branches.slice(0, 8).map((b) => {
              const current = Boolean(b.is_current ?? b.isCurrent);
              return (
                <View
                  key={b.name}
                  style={[
                    styles.branchPill,
                    {
                      backgroundColor: current ? theme.accentSoft : theme.bgSurface,
                      borderColor: current ? theme.accentBorder : theme.borderSubtle,
                    },
                  ]}
                >
                  <GitBranch size={13} color={current ? theme.accent : theme.textDim} />
                  <Text style={{ color: current ? theme.accent : theme.textMuted, fontSize: 12, fontWeight: '600' }}>
                    {b.name}
                  </Text>
                </View>
              );
            })}
          </ScrollView>
        ) : null}

        {/* Threads in this project */}
        <Text style={[styles.secTitle, { color: theme.textDim }]}>
          Threads ({projectThreads.length})
        </Text>
        {projectThreads.length === 0 ? (
          <View style={[styles.emptyCard, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
            <Text style={{ color: theme.textDim, fontSize: 13 }}>
              No sessions started in this workspace yet.
            </Text>
          </View>
        ) : (
          projectThreads.slice(0, 8).map((t) => (
            <TouchableOpacity
              key={t.thread_id}
              onPress={() => {
                void openThread(t.thread_id);
                router.push('/(tabs)');
              }}
              style={[styles.rowCard, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
            >
              <ChatCircle size={17} color={theme.accent} />
              <View style={{ flex: 1 }}>
                <Text style={{ color: theme.textMain, fontSize: 14, fontWeight: '600' }} numberOfLines={1}>
                  {t.latest_prompt || 'Untitled'}
                </Text>
                <Text style={{ color: theme.textDim, fontSize: 11.5 }}>
                  {relTime(t.updated_at_ms)} · {t.status}
                </Text>
              </View>
              <CaretRight size={15} color={theme.textDim} />
            </TouchableOpacity>
          ))
        )}

        {/* Workspace Files */}
        <View style={styles.filesHead}>
          <Text style={[styles.secTitle, { color: theme.textDim }]}>
            Files · {relPath}
          </Text>
          {relPath !== '.' ? (
            <TouchableOpacity onPress={() => void loadFiles(parentRel(relPath))}>
              <Text style={{ color: theme.accent, fontSize: 12.5, fontWeight: '700' }}>Up ↑</Text>
            </TouchableOpacity>
          ) : null}
        </View>

        {loadingFiles ? (
          <ActivityIndicator size="small" color={theme.accent} style={{ marginVertical: 14 }} />
        ) : (
          entries.map((e) => (
            <TouchableOpacity
              key={e.path}
              onPress={() => (e.is_dir ? void loadFiles(e.path) : void readFile(e.path))}
              style={[styles.rowCard, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
            >
              {e.is_dir ? (
                <Folder size={18} color={theme.tiles.projects} weight="fill" />
              ) : (
                <FileCode size={18} color={theme.textMuted} />
              )}
              <Text style={{ flex: 1, color: theme.textMain, fontSize: 14 }} numberOfLines={1}>
                {e.name}
              </Text>
              {!e.is_dir && e.size ? (
                <Text style={{ color: theme.textDim, fontSize: 11.5 }}>{formatBytes(e.size)}</Text>
              ) : null}
              <CaretRight size={14} color={theme.textDim} />
            </TouchableOpacity>
          ))
        )}
      </ScrollView>

      {/* Code viewer modal */}
      <Modal
        visible={Boolean(openFile)}
        animationType="slide"
        onRequestClose={() => setOpenFile(null)}
      >
        <View style={[styles.container, { backgroundColor: theme.bgDeep, paddingTop: Math.max(12, insets.top + 4) }]}>
          <View style={styles.header}>
            <TouchableOpacity
              onPress={() => setOpenFile(null)}
              style={[styles.circleBtn, { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle }]}
            >
              <X size={18} color={theme.textMain} />
            </TouchableOpacity>
            <View style={{ flex: 1 }}>
              <Text style={[styles.title, { color: theme.textMain }]} numberOfLines={1}>
                {openFile?.path}
              </Text>
              <Text style={{ color: theme.textDim, fontSize: 11.5 }}>
                {openFile?.total_lines} lines · {formatBytes(openFile?.size_bytes)}
              </Text>
            </View>
          </View>
          <ScrollView style={{ flex: 1 }} contentContainerStyle={{ padding: 16 }}>
            <Text style={[styles.codeView, { color: theme.textMain }]}>
              {openFile?.content || ''}
            </Text>
          </ScrollView>
        </View>
      </Modal>
    </View>
  );
}

const styles = StyleSheet.create({
  container: { flex: 1 },
  header: {
    flexDirection: 'row',
    alignItems: 'center',
    paddingHorizontal: 16,
    paddingBottom: 10,
    gap: 10,
  },
  circleBtn: {
    width: 40,
    height: 40,
    borderRadius: 20,
    borderWidth: 1,
    alignItems: 'center',
    justifyContent: 'center',
  },
  title: {
    fontSize: 17,
    fontWeight: '700',
  },
  scroll: {
    paddingHorizontal: 16,
    gap: 8,
  },
  branchRow: {
    gap: 7,
    paddingVertical: 4,
  },
  branchPill: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 5,
    borderWidth: 1,
    borderRadius: 999,
    paddingHorizontal: 10,
    paddingVertical: 5,
  },
  secTitle: {
    fontSize: 12,
    fontWeight: '700',
    textTransform: 'uppercase',
    letterSpacing: 0.6,
    marginTop: 6,
    marginLeft: 2,
  },
  filesHead: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    marginTop: 8,
  },
  emptyCard: {
    borderWidth: 1,
    borderRadius: 14,
    padding: 14,
  },
  rowCard: {
    flexDirection: 'row',
    alignItems: 'center',
    borderWidth: 1,
    borderRadius: 14,
    paddingHorizontal: 13,
    paddingVertical: 11,
    gap: 10,
  },
  codeView: {
    fontFamily: 'monospace',
    fontSize: 12,
    lineHeight: 18,
  },
});
