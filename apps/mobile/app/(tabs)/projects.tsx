import * as Haptics from 'expo-haptics';
import { useRouter } from 'expo-router';
import React, { useMemo, useState } from 'react';
import {
  Alert,
  Modal,
  Pressable,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  TouchableOpacity,
  View,
} from 'react-native';
import {
  BookmarkSimple,
  Folder,
  FunnelSimple,
  MagnifyingGlass,
  Plus,
  X,
} from 'phosphor-react-native';
import { TopChrome } from '../../src/components/TopChrome';
import { shortDate, shortDir } from '../../src/lib/format';
import { useAppStore } from '../../src/store/useAppStore';
import { useThemePreference } from '../../src/theme/tokens';

export default function ProjectsScreen() {
  const router = useRouter();
  const themeMode = useAppStore((s) => s.themeMode);
  const theme = useThemePreference(themeMode);

  const projects = useAppStore((s) => s.projects);
  const threads = useAppStore((s) => s.threads);
  const pinnedProjects = useAppStore((s) => s.pinnedProjects);
  const connState = useAppStore((s) => s.connState);
  const togglePinProject = useAppStore((s) => s.togglePinProject);
  const addProject = useAppStore((s) => s.addProject);
  const refreshAll = useAppStore((s) => s.refreshAll);

  const [searchOpen, setSearchOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [sortBy, setSortBy] = useState<'recent' | 'alpha'>('recent');
  const [addModalOpen, setAddModalOpen] = useState(false);
  const [newPath, setNewPath] = useState('');
  const [adding, setAdding] = useState(false);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    const list = projects.filter(
      (p) =>
        !q ||
        p.name.toLowerCase().includes(q) ||
        p.path.toLowerCase().includes(q)
    );
    return [...list].sort((a, b) =>
      sortBy === 'alpha'
        ? a.name.localeCompare(b.name)
        : (b.last_opened_at || b.added_at) - (a.last_opened_at || a.added_at)
    );
  }, [projects, query, sortBy]);

  const pinnedList = useMemo(
    () => filtered.filter((p) => pinnedProjects.includes(p.path)),
    [filtered, pinnedProjects]
  );

  const handleCreateProject = async () => {
    const clean = newPath.trim();
    if (!clean || adding) return;
    setAdding(true);
    try {
      await addProject(clean, true);
      setNewPath('');
      setAddModalOpen(false);
      await refreshAll();
    } catch (e) {
      Alert.alert('Unable to add workspace', e instanceof Error ? e.message : String(e));
    } finally {
      setAdding(false);
    }
  };

  const countThreads = (dir: string) =>
    threads.filter((t) => t.project_dir === dir).length;

  return (
    <View style={[styles.container, { backgroundColor: theme.bgDeep }]}>
      <TopChrome
        theme={theme}
        right={
          <View
            style={[
              styles.dualPill,
              { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle },
            ]}
          >
            <TouchableOpacity
              onPress={() => setSearchOpen((v) => !v)}
              style={styles.dualBtn}
              accessibilityLabel="Search projects"
            >
              <MagnifyingGlass
                size={18}
                color={searchOpen ? theme.accent : theme.textMain}
              />
            </TouchableOpacity>
            <TouchableOpacity
              onPress={() => {
                void Haptics.selectionAsync().catch(() => {});
                setSortBy((s) => (s === 'recent' ? 'alpha' : 'recent'));
              }}
              style={styles.dualBtn}
              accessibilityLabel="Toggle sort order"
            >
              <FunnelSimple
                size={18}
                color={sortBy === 'alpha' ? theme.accent : theme.textMain}
              />
            </TouchableOpacity>
          </View>
        }
      />

      <ScrollView
        contentContainerStyle={styles.scrollContent}
        showsVerticalScrollIndicator={false}
      >
        <Text style={[styles.pageTitle, { color: theme.textMain }]}>Projects</Text>

        {searchOpen ? (
          <View
            style={[
              styles.searchBox,
              { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
            ]}
          >
            <MagnifyingGlass size={16} color={theme.textDim} />
            <TextInput
              value={query}
              onChangeText={setQuery}
              placeholder="Filter workspaces…"
              placeholderTextColor={theme.textDim}
              autoFocus
              style={[styles.searchInput, { color: theme.textMain }]}
            />
            {query ? (
              <TouchableOpacity onPress={() => setQuery('')}>
                <X size={15} color={theme.textDim} />
              </TouchableOpacity>
            ) : null}
          </View>
        ) : null}

        {/* Pinned */}
        <Text style={[styles.sectionLabel, { color: theme.textDim }]}>Pinned</Text>
        {pinnedList.length === 0 ? (
          <View
            style={[
              styles.emptyPinCard,
              { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
            ]}
          >
            <Text style={[styles.emptyPinText, { color: theme.textDim }]}>
              Pin projects you use often. They'll show here.
            </Text>
          </View>
        ) : (
          <View style={styles.listCard}>
            {pinnedList.map((p) => (
              <TouchableOpacity
                key={`pin-${p.id}`}
                onPress={() =>
                  router.push({ pathname: '/project', params: { dir: p.path } })
                }
                style={[
                  styles.projectRow,
                  { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle, borderRadius: 16 },
                ]}
              >
                <Folder size={20} color={theme.tiles.projects} weight="fill" />
                <View style={{ flex: 1 }}>
                  <Text style={[styles.projectName, { color: theme.textMain }]}>
                    {p.name}
                  </Text>
                  <Text style={[styles.projectPath, { color: theme.textDim }]} numberOfLines={1}>
                    {shortDir(p.path)}
                  </Text>
                </View>
                <Text style={[styles.dateText, { color: theme.textDim }]}>
                  {shortDate(p.last_opened_at || p.added_at)}
                </Text>
                <TouchableOpacity
                  onPress={() => togglePinProject(p.path)}
                  hitSlop={8}
                  style={{ paddingLeft: 6 }}
                >
                  <BookmarkSimple size={17} color={theme.accent} weight="fill" />
                </TouchableOpacity>
              </TouchableOpacity>
            ))}
          </View>
        )}

        {/* All Projects */}
        <Text style={[styles.sectionLabel, { color: theme.textDim, marginTop: 18 }]}>All</Text>
        {filtered.length === 0 ? (
          <View
            style={[
              styles.emptyPinCard,
              { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
            ]}
          >
            <Text style={[styles.emptyPinText, { color: theme.textDim }]}>
              {connState === 'unpaired'
                ? 'Pair a Aleph Desktop host to browse its workspaces.'
                : 'No matching workspaces found on this desktop.'}
            </Text>
          </View>
        ) : (
          <View style={{ gap: 6 }}>
            {filtered.map((p) => {
              const pinned = pinnedProjects.includes(p.path);
              const tCount = countThreads(p.path);
              return (
                <TouchableOpacity
                  key={p.id}
                  onPress={() => {
                    void Haptics.selectionAsync().catch(() => {});
                    router.push({ pathname: '/project', params: { dir: p.path } });
                  }}
                  style={styles.allRow}
                >
                  <Folder size={21} color={theme.textMuted} />
                  <View style={{ flex: 1 }}>
                    <Text style={[styles.projectName, { color: theme.textMain }]} numberOfLines={1}>
                      {p.name}
                    </Text>
                    <Text style={[styles.projectPath, { color: theme.textDim }]} numberOfLines={1}>
                      {tCount > 0 ? `${tCount} threads · ` : ''}
                      {shortDir(p.path)}
                    </Text>
                  </View>
                  <Text style={[styles.dateText, { color: theme.textDim }]}>
                    {shortDate(p.last_opened_at || p.added_at)}
                  </Text>
                  <TouchableOpacity
                    onPress={() => {
                      void Haptics.selectionAsync().catch(() => {});
                      togglePinProject(p.path);
                    }}
                    hitSlop={10}
                    style={{ padding: 4 }}
                  >
                    <BookmarkSimple
                      size={17}
                      color={pinned ? theme.accent : theme.textFaint}
                      weight={pinned ? 'fill' : 'regular'}
                    />
                  </TouchableOpacity>
                </TouchableOpacity>
              );
            })}
          </View>
        )}
      </ScrollView>

      {/* Bottom High-Contrast Pill CTA (Screenshot 5 style) */}
      <View style={styles.ctaWrap}>
        <TouchableOpacity
          onPress={() => setAddModalOpen(true)}
          style={[
            styles.ctaPill,
            { backgroundColor: theme.mode === 'dark' ? '#F3F4F6' : theme.accentFill },
          ]}
        >
          <Plus
            size={18}
            color={theme.mode === 'dark' ? '#111827' : '#FFFFFF'}
            weight="bold"
          />
          <Text
            style={[
              styles.ctaText,
              { color: theme.mode === 'dark' ? '#111827' : '#FFFFFF' },
            ]}
          >
            New project
          </Text>
        </TouchableOpacity>
      </View>

      {/* Add workspace modal */}
      <Modal
        visible={addModalOpen}
        transparent
        animationType="fade"
        onRequestClose={() => setAddModalOpen(false)}
      >
        <View style={styles.modalBack}>
          <Pressable style={StyleSheet.absoluteFill} onPress={() => setAddModalOpen(false)} />
          <View
            style={[
              styles.modalCard,
              { backgroundColor: theme.bgSurface, borderColor: theme.borderStrong },
            ]}
          >
            <Text style={[styles.modalTitle, { color: theme.textMain }]}>
              Add Desktop Workspace
            </Text>
            <Text style={[styles.modalSub, { color: theme.textDim }]}>
              Enter an absolute directory path on the paired Aleph Desktop machine.
            </Text>
            <TextInput
              value={newPath}
              onChangeText={setNewPath}
              placeholder="C:\Users\name\repos\my-app"
              placeholderTextColor={theme.textDim}
              autoCapitalize="none"
              autoCorrect={false}
              style={[
                styles.modalInput,
                {
                  color: theme.textMain,
                  backgroundColor: theme.bgPanel,
                  borderColor: theme.borderSubtle,
                },
              ]}
            />
            <View style={styles.modalActions}>
              <TouchableOpacity
                onPress={() => setAddModalOpen(false)}
                style={[styles.modalBtnSec, { backgroundColor: theme.bgElevated }]}
              >
                <Text style={{ color: theme.textMain, fontWeight: '600' }}>Cancel</Text>
              </TouchableOpacity>
              <TouchableOpacity
                onPress={() => void handleCreateProject()}
                disabled={!newPath.trim() || adding}
                style={[
                  styles.modalBtnPri,
                  { backgroundColor: theme.accentFill, opacity: newPath.trim() ? 1 : 0.5 },
                ]}
              >
                <Text style={{ color: '#FFFFFF', fontWeight: '700' }}>
                  {adding ? 'Adding…' : 'Register'}
                </Text>
              </TouchableOpacity>
            </View>
          </View>
        </View>
      </Modal>
    </View>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
  },
  dualPill: {
    flexDirection: 'row',
    alignItems: 'center',
    borderWidth: 1,
    borderRadius: 999,
    height: 40,
    paddingHorizontal: 6,
  },
  dualBtn: {
    width: 34,
    height: 34,
    alignItems: 'center',
    justifyContent: 'center',
  },
  scrollContent: {
    paddingHorizontal: 18,
    paddingTop: 6,
    paddingBottom: 92,
  },
  pageTitle: {
    fontSize: 30,
    fontWeight: '700',
    letterSpacing: -0.6,
    marginBottom: 18,
  },
  searchBox: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
    borderWidth: 1,
    borderRadius: 14,
    paddingHorizontal: 12,
    paddingVertical: 10,
    marginBottom: 16,
  },
  searchInput: {
    flex: 1,
    fontSize: 15,
    padding: 0,
  },
  sectionLabel: {
    fontSize: 13,
    fontWeight: '600',
    marginBottom: 9,
  },
  emptyPinCard: {
    borderWidth: 1,
    borderRadius: 18,
    paddingVertical: 28,
    paddingHorizontal: 22,
    alignItems: 'center',
  },
  emptyPinText: {
    fontSize: 14,
    textAlign: 'center',
    lineHeight: 20,
  },
  listCard: {
    gap: 8,
  },
  projectRow: {
    flexDirection: 'row',
    alignItems: 'center',
    borderWidth: 1,
    paddingHorizontal: 14,
    paddingVertical: 13,
    gap: 12,
  },
  allRow: {
    flexDirection: 'row',
    alignItems: 'center',
    paddingVertical: 12,
    paddingHorizontal: 4,
    gap: 13,
  },
  projectName: {
    fontSize: 16,
    fontWeight: '600',
  },
  projectPath: {
    fontSize: 12,
    marginTop: 2,
  },
  dateText: {
    fontSize: 12.5,
  },
  ctaWrap: {
    position: 'absolute',
    left: 18,
    right: 18,
    bottom: 8,
  },
  ctaPill: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'center',
    gap: 8,
    borderRadius: 999,
    paddingVertical: 14,
  },
  ctaText: {
    fontSize: 16,
    fontWeight: '700',
  },
  modalBack: {
    flex: 1,
    backgroundColor: 'rgba(0,0,0,0.62)',
    justifyContent: 'center',
    padding: 20,
  },
  modalCard: {
    borderWidth: 1,
    borderRadius: 22,
    padding: 18,
    gap: 12,
  },
  modalTitle: {
    fontSize: 18,
    fontWeight: '700',
  },
  modalSub: {
    fontSize: 13.5,
    lineHeight: 19,
  },
  modalInput: {
    borderWidth: 1,
    borderRadius: 12,
    paddingHorizontal: 12,
    paddingVertical: 11,
    fontSize: 14,
    fontFamily: 'monospace',
  },
  modalActions: {
    flexDirection: 'row',
    gap: 10,
    marginTop: 4,
  },
  modalBtnSec: {
    flex: 1,
    borderRadius: 999,
    paddingVertical: 12,
    alignItems: 'center',
  },
  modalBtnPri: {
    flex: 1.3,
    borderRadius: 999,
    paddingVertical: 12,
    alignItems: 'center',
  },
});
