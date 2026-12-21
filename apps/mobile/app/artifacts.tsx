import { useRouter } from 'expo-router';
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
import { WebView } from 'react-native-webview';
import { ArrowLeft, Code, Palette, Shapes, X } from 'phosphor-react-native';
import { HaruApi } from '../src/lib/api';
import { shortDate, shortName } from '../src/lib/format';
import type { ArtifactDetail, ComponentInfo, PrototypeInfo } from '../src/lib/types';
import { getActiveConn, useAppStore } from '../src/store/useAppStore';
import { useThemePreference } from '../src/theme/tokens';

export default function ArtifactsScreen() {
  const router = useRouter();
  const insets = useSafeAreaInsets();
  const themeMode = useAppStore((s) => s.themeMode);
  const theme = useThemePreference(themeMode);

  const projects = useAppStore((s) => s.projects);
  const selectedProjectDir = useAppStore((s) => s.selectedProjectDir);
  const dir = selectedProjectDir || projects[0]?.path || '';

  const [loading, setLoading] = useState(false);
  const [prototypes, setPrototypes] = useState<PrototypeInfo[]>([]);
  const [components, setComponents] = useState<ComponentInfo[]>([]);
  const [detail, setDetail] = useState<ArtifactDetail | null>(null);
  const [viewMode, setViewMode] = useState<'preview' | 'code'>('preview');

  useEffect(() => {
    const conn = getActiveConn();
    if (!conn || !dir) return;
    setLoading(true);
    void HaruApi.artifacts(conn, dir)
      .then((res) => {
        setPrototypes(res.prototypes || []);
        setComponents(res.components || []);
      })
      .finally(() => setLoading(false));
  }, [dir]);

  const openItem = async (kind: 'prototype' | 'component', id: string) => {
    const conn = getActiveConn();
    if (!conn || !dir) return;
    const d = await HaruApi.artifactDetail(conn, kind, id, dir);
    setViewMode(d.html ? 'preview' : 'code');
    setDetail(d);
  };

  return (
    <View style={[styles.container, { backgroundColor: theme.bgDeep, paddingTop: Math.max(10, insets.top + 4) }]}>
      <View style={styles.header}>
        <TouchableOpacity
          onPress={() => router.back()}
          style={[styles.backBtn, { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle }]}
        >
          <ArrowLeft size={18} color={theme.textMain} />
        </TouchableOpacity>
        <Text style={[styles.title, { color: theme.textMain }]}>Artifacts</Text>
        <View style={{ width: 40 }} />
      </View>

      <Text style={[styles.subtitle, { color: theme.textDim }]}>
        {dir ? `Workspace: ${shortName(dir)}` : 'No workspace selected'}
      </Text>

      {loading ? (
        <View style={styles.center}>
          <ActivityIndicator size="large" color={theme.accent} />
        </View>
      ) : (
        <ScrollView contentContainerStyle={[styles.scroll, { paddingBottom: insets.bottom + 24 }]}>
          {prototypes.length === 0 && components.length === 0 ? (
            <View style={[styles.emptyCard, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}>
              <Shapes size={28} color={theme.tiles.artifacts} />
              <Text style={{ color: theme.textMuted, fontSize: 14, textAlign: 'center' }}>
                No prototypes or UI components generated in this workspace yet.
              </Text>
            </View>
          ) : null}

          {prototypes.map((p) => (
            <TouchableOpacity
              key={`proto-${p.id}`}
              onPress={() => void openItem('prototype', p.id)}
              style={[styles.card, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
            >
              <View style={[styles.previewThumb, { backgroundColor: theme.bgPanel }]}>
                <Palette size={28} color={theme.tiles.artifacts} />
              </View>
              <View style={{ gap: 2 }}>
                <Text style={[styles.cardTitle, { color: theme.textMain }]}>
                  {p.title || p.name || p.id}
                </Text>
                <Text style={[styles.cardMeta, { color: theme.textDim }]}>
                  Prototype · {shortDate(p.updated_at) || 'Recent'}
                </Text>
              </View>
            </TouchableOpacity>
          ))}

          {components.map((c) => (
            <TouchableOpacity
              key={`comp-${c.id}`}
              onPress={() => void openItem('component', c.id)}
              style={[styles.card, { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle }]}
            >
              <View style={[styles.previewThumb, { backgroundColor: theme.bgPanel }]}>
                <Code size={28} color={theme.info} />
              </View>
              <View style={{ gap: 2 }}>
                <Text style={[styles.cardTitle, { color: theme.textMain }]}>
                  {c.title || c.name || c.id}
                </Text>
                <Text style={[styles.cardMeta, { color: theme.textDim }]}>
                  {c.framework || 'Component'} · {shortDate(c.updated_at) || 'Recent'}
                </Text>
              </View>
            </TouchableOpacity>
          ))}
        </ScrollView>
      )}

      <Modal
        visible={Boolean(detail)}
        animationType="slide"
        onRequestClose={() => setDetail(null)}
      >
        <View style={[styles.container, { backgroundColor: theme.bgDeep, paddingTop: Math.max(12, insets.top + 4) }]}>
          <View style={styles.header}>
            <TouchableOpacity
              onPress={() => setDetail(null)}
              style={[styles.backBtn, { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle }]}
            >
              <X size={18} color={theme.textMain} />
            </TouchableOpacity>
            <Text style={[styles.title, { color: theme.textMain }]} numberOfLines={1}>
              {detail?.info.title || detail?.info.name || 'Artifact'}
            </Text>
            {detail?.html ? (
              <TouchableOpacity
                onPress={() => setViewMode((m) => (m === 'preview' ? 'code' : 'preview'))}
                style={[styles.modePill, { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle }]}
              >
                <Text style={{ color: theme.textMain, fontSize: 12, fontWeight: '700' }}>
                  {viewMode === 'preview' ? 'Code' : 'Render'}
                </Text>
              </TouchableOpacity>
            ) : (
              <View style={{ width: 40 }} />
            )}
          </View>

          {viewMode === 'preview' && detail?.html ? (
            <WebView source={{ html: detail.html }} style={{ flex: 1 }} />
          ) : (
            <ScrollView contentContainerStyle={{ padding: 16 }}>
              <Text style={{ color: theme.textMain, fontFamily: 'monospace', fontSize: 12.5, lineHeight: 18 }}>
                {detail?.html ||
                  detail?.code ||
                  detail?.files?.map((f) => `// ${f.path}\n${f.content}`).join('\n\n') ||
                  'No source content available.'}
              </Text>
            </ScrollView>
          )}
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
    justifyContent: 'space-between',
    paddingHorizontal: 16,
    paddingBottom: 10,
    gap: 10,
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
    flex: 1,
    fontSize: 18,
    fontWeight: '700',
    textAlign: 'center',
  },
  subtitle: {
    fontSize: 12.5,
    paddingHorizontal: 18,
    marginBottom: 10,
  },
  center: {
    flex: 1,
    alignItems: 'center',
    justifyContent: 'center',
  },
  scroll: {
    paddingHorizontal: 16,
    gap: 12,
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
    borderRadius: 20,
    padding: 14,
    gap: 12,
  },
  previewThumb: {
    height: 120,
    borderRadius: 14,
    alignItems: 'center',
    justifyContent: 'center',
  },
  cardTitle: {
    fontSize: 16,
    fontWeight: '700',
  },
  cardMeta: {
    fontSize: 12.5,
  },
  modePill: {
    borderWidth: 1,
    borderRadius: 999,
    paddingHorizontal: 12,
    paddingVertical: 7,
  },
});
