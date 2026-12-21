import { useRouter } from 'expo-router';
import React, { useEffect, useState } from 'react';
import {
  ActivityIndicator,
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  TouchableOpacity,
  View,
} from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { ArrowLeft, Brain, MagnifyingGlass } from 'phosphor-react-native';
import { HaruApi } from '../src/lib/api';
import { relTime, shortName } from '../src/lib/format';
import type { SharedMemoryEntry } from '../src/lib/types';
import { getActiveConn, useAppStore } from '../src/store/useAppStore';
import { useThemePreference } from '../src/theme/tokens';

export default function MemoryScreen() {
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const themeMode = useAppStore((s) => s.themeMode);
  const theme = useThemePreference(themeMode);

  const [query, setQuery] = useState('');
  const [items, setItems] = useState<SharedMemoryEntry[]>([]);
  const [loading, setLoading] = useState(false);

  const searchMemory = async (q = query) => {
    const conn = getActiveConn();
    if (!conn) return;
    setLoading(true);
    try {
      const list = await HaruApi.sharedMemory(conn, q.trim(), 30);
      setItems(Array.isArray(list) ? list : []);
    } catch {
      // keep state
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void searchMemory('');
  }, []);

  return (
    <View style={[styles.container, { backgroundColor: theme.bgDeep, paddingTop: Math.max(10, insets.top + 4) }]}>
      <View style={styles.header}>
        <TouchableOpacity
          onPress={() => router.back()}
          style={[styles.backBtn, { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle }]}
        >
          <ArrowLeft size={18} color={theme.textMain} />
        </TouchableOpacity>
        <Text style={[styles.title, { color: theme.textMain }]}>Vanta Memory</Text>
        <View style={{ width: 40 }} />
      </View>

      <View style={[styles.searchBox, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
        <MagnifyingGlass size={16} color={theme.textDim} />
        <TextInput
          value={query}
          onChangeText={setQuery}
          onSubmitEditing={() => void searchMemory()}
          returnKeyType="search"
          placeholder="Search desktop knowledge & notes…"
          placeholderTextColor={theme.textDim}
          style={[styles.searchInput, { color: theme.textMain }]}
        />
        <TouchableOpacity onPress={() => void searchMemory()}>
          <Text style={{ color: theme.accent, fontSize: 13, fontWeight: '700' }}>Search</Text>
        </TouchableOpacity>
      </View>

      {loading ? (
        <View style={styles.center}>
          <ActivityIndicator size="large" color={theme.accent} />
        </View>
      ) : (
        <ScrollView contentContainerStyle={[styles.scroll, { paddingBottom: insets.bottom + 24 }]}>
          {items.length === 0 ? (
            <View style={[styles.emptyCard, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
              <Brain size={28} color={theme.tiles.memory} />
              <Text style={{ color: theme.textMuted, fontSize: 14, textAlign: 'center' }}>
                No matching Vanta shared memory entries found on this host.
              </Text>
            </View>
          ) : (
            items.map((item) => (
              <View
                key={item.id}
                style={[styles.card, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
              >
                <View style={styles.cardHead}>
                  <View style={[styles.scopeBadge, { backgroundColor: theme.accentSoft }]}>
                    <Text style={{ color: theme.accent, fontSize: 11, fontWeight: '700' }}>
                      {item.scope || 'shared'}
                    </Text>
                  </View>
                  <Text style={{ color: theme.textDim, fontSize: 11.5 }}>
                    {shortName(item.source_project_path) || 'Global'} · {relTime(item.updated_at)}
                  </Text>
                </View>
                <Text style={[styles.cardTitle, { color: theme.textMain }]}>{item.title}</Text>
                <Text style={[styles.cardBody, { color: theme.textMuted }]}>{item.body}</Text>
                {item.tags && item.tags.length > 0 ? (
                  <View style={styles.tagRow}>
                    {item.tags.map((t) => (
                      <View key={t} style={[styles.tag, { backgroundColor: theme.bgPanel }]}>
                        <Text style={{ color: theme.textDim, fontSize: 11 }}>#{t}</Text>
                      </View>
                    ))}
                  </View>
                ) : null}
              </View>
            ))
          )}
        </ScrollView>
      )}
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
  searchBox: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
    marginHorizontal: 16,
    marginBottom: 12,
    borderWidth: 1,
    borderRadius: 14,
    paddingHorizontal: 12,
    paddingVertical: 10,
  },
  searchInput: {
    flex: 1,
    fontSize: 14.5,
    padding: 0,
  },
  center: {
    flex: 1,
    alignItems: 'center',
    justifyContent: 'center',
  },
  scroll: { paddingHorizontal: 16, gap: 10 },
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
    gap: 6,
  },
  cardHead: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
  },
  scopeBadge: {
    borderRadius: 999,
    paddingHorizontal: 9,
    paddingVertical: 3,
  },
  cardTitle: {
    fontSize: 15.5,
    fontWeight: '700',
  },
  cardBody: {
    fontSize: 13.5,
    lineHeight: 19,
  },
  tagRow: {
    flexDirection: 'row',
    flexWrap: 'wrap',
    gap: 6,
    marginTop: 2,
  },
  tag: {
    borderRadius: 999,
    paddingHorizontal: 8,
    paddingVertical: 3,
  },
});
