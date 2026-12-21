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
import {
  ArrowLeft,
  CaretDown,
  CaretRight,
  MagnifyingGlass,
  Plug,
  Wrench,
} from 'phosphor-react-native';
import { HaruApi } from '../src/lib/api';
import type { SkillInfo } from '../src/lib/types';
import { getActiveConn, useAppStore } from '../src/store/useAppStore';
import { useThemePreference } from '../src/theme/tokens';

export default function PluginsScreen() {
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const themeMode = useAppStore((s) => s.themeMode);
  const theme = useThemePreference(themeMode);

  const mcp = useAppStore((s) => s.mcp);
  const projects = useAppStore((s) => s.projects);
  const selectedProjectDir = useAppStore((s) => s.selectedProjectDir);
  const setDraft = useAppStore((s) => s.setDraft);
  const clearActiveThread = useAppStore((s) => s.clearActiveThread);

  const [skills, setSkills] = useState<SkillInfo[]>([]);
  const [loading, setLoading] = useState(false);
  const [expandedServer, setExpandedServer] = useState<string | null>(null);
  const [query, setQuery] = useState('');

  const dir = selectedProjectDir || projects[0]?.path || '';

  useEffect(() => {
    const conn = getActiveConn();
    if (!conn || !dir) return;
    setLoading(true);
    void HaruApi.skills(conn, dir)
      .then((res) => setSkills(res.skills || []))
      .finally(() => setLoading(false));
  }, [dir]);

  const q = query.trim().toLowerCase();
  const filteredSkills = skills.filter(
    (s) =>
      !q ||
      s.name.toLowerCase().includes(q) ||
      (s.description || '').toLowerCase().includes(q)
  );

  return (
    <View style={[styles.container, { backgroundColor: theme.bgDeep, paddingTop: Math.max(10, insets.top + 4) }]}>
      <View style={styles.header}>
        <TouchableOpacity
          onPress={() => router.back()}
          style={[styles.backBtn, { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle }]}
        >
          <ArrowLeft size={18} color={theme.textMain} />
        </TouchableOpacity>
        <Text style={[styles.title, { color: theme.textMain }]}>Skills & MCP</Text>
        <View style={{ width: 40 }} />
      </View>

      <View style={[styles.searchBox, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
        <MagnifyingGlass size={16} color={theme.textDim} />
        <TextInput
          value={query}
          onChangeText={setQuery}
          placeholder="Search MCP tools & skills…"
          placeholderTextColor={theme.textDim}
          style={[styles.searchInput, { color: theme.textMain }]}
        />
      </View>

      <ScrollView contentContainerStyle={[styles.scroll, { paddingBottom: insets.bottom + 24 }]}>
        {/* Connected MCP Servers */}
        <Text style={[styles.secTitle, { color: theme.textDim }]}>
          MCP Servers ({mcp.servers.length}) · {mcp.tools.length} Tools
        </Text>
        {mcp.servers.length === 0 ? (
          <View style={[styles.emptyCard, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
            <Text style={{ color: theme.textDim, fontSize: 13.5 }}>
              No MCP servers registered on Aleph Desktop.
            </Text>
          </View>
        ) : (
          mcp.servers.map((srv) => {
            const up = Boolean(srv.connected || srv.alive);
            const srvTools = mcp.tools.filter((t) => t.server === srv.name);
            const open = expandedServer === srv.name;
            return (
              <View
                key={srv.name}
                style={[styles.card, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
              >
                <TouchableOpacity
                  onPress={() => setExpandedServer(open ? null : srv.name)}
                  style={styles.srvHead}
                >
                  <Plug size={18} color={up ? theme.tiles.plugins : theme.textDim} />
                  <View style={{ flex: 1 }}>
                    <Text style={[styles.srvName, { color: theme.textMain }]}>{srv.name}</Text>
                    <Text style={{ color: theme.textDim, fontSize: 12 }}>
                      {srv.transport || 'stdio'} · {srvTools.length || srv.tool_count || 0} tools
                      {srv.error ? ` · ${srv.error}` : ''}
                    </Text>
                  </View>
                  <View
                    style={[
                      styles.dot,
                      { backgroundColor: up ? theme.success : theme.error },
                    ]}
                  />
                  {open ? (
                    <CaretDown size={15} color={theme.textDim} />
                  ) : (
                    <CaretRight size={15} color={theme.textDim} />
                  )}
                </TouchableOpacity>

                {open && srvTools.length > 0 ? (
                  <View style={[styles.toolList, { borderTopColor: theme.borderSubtle }]}>
                    {srvTools.map((t) => (
                      <View key={`${t.server}-${t.name}`} style={styles.toolRow}>
                        <Wrench size={13} color={theme.accent} />
                        <View style={{ flex: 1 }}>
                          <Text style={{ color: theme.textMain, fontSize: 13, fontWeight: '600' }}>
                            {t.name}
                          </Text>
                          {t.description ? (
                            <Text style={{ color: theme.textDim, fontSize: 11.5 }} numberOfLines={2}>
                              {t.description}
                            </Text>
                          ) : null}
                        </View>
                      </View>
                    ))}
                  </View>
                ) : null}
              </View>
            );
          })
        )}

        {/* Skills */}
        <Text style={[styles.secTitle, { color: theme.textDim, marginTop: 8 }]}>
          Available Skills ({filteredSkills.length})
        </Text>
        {loading ? (
          <ActivityIndicator size="small" color={theme.accent} style={{ marginTop: 12 }} />
        ) : (
          filteredSkills.map((sk) => (
            <TouchableOpacity
              key={sk.name}
              onPress={() => {
                clearActiveThread();
                setDraft('__new__', `Use the /${sk.name} skill to `);
                router.push('/(tabs)');
              }}
              style={[styles.card, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
            >
              <View style={styles.srvHead}>
                <Text style={[styles.srvName, { color: theme.textMain, flex: 1 }]}>{sk.name}</Text>
                {sk.source ? (
                  <Text style={{ color: theme.accent, fontSize: 11.5, fontWeight: '700' }}>
                    {sk.source}
                  </Text>
                ) : null}
              </View>
              {sk.description ? (
                <Text style={{ color: theme.textDim, fontSize: 13, lineHeight: 18 }} numberOfLines={3}>
                  {sk.description}
                </Text>
              ) : null}
            </TouchableOpacity>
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
  scroll: { paddingHorizontal: 16, gap: 9 },
  secTitle: {
    fontSize: 12,
    fontWeight: '700',
    textTransform: 'uppercase',
    letterSpacing: 0.6,
    marginLeft: 2,
  },
  emptyCard: {
    borderWidth: 1,
    borderRadius: 16,
    padding: 16,
  },
  card: {
    borderWidth: 1,
    borderRadius: 16,
    padding: 14,
    gap: 6,
  },
  srvHead: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 10,
  },
  srvName: {
    fontSize: 15,
    fontWeight: '700',
  },
  dot: {
    width: 8,
    height: 8,
    borderRadius: 4,
  },
  toolList: {
    borderTopWidth: StyleSheet.hairlineWidth,
    marginTop: 6,
    paddingTop: 10,
    gap: 8,
  },
  toolRow: {
    flexDirection: 'row',
    alignItems: 'flex-start',
    gap: 8,
  },
});
