import * as Haptics from 'expo-haptics';
import { useRouter } from 'expo-router';
import React, { useMemo, useState } from 'react';
import {
  ScrollView,
  StyleSheet,
  Text,
  TextInput,
  TouchableOpacity,
  View,
} from 'react-native';
import {
  Brain,
  CalendarBlank,
  Folder,
  Gear,
  HardDrives,
  MagnifyingGlass,
  Plug,
  Shapes,
  UsersThree,
  X,
} from 'phosphor-react-native';
import { TopChrome } from '../../src/components/TopChrome';
import { useAppStore } from '../../src/store/useAppStore';
import { useThemePreference } from '../../src/theme/tokens';

export default function MoreHubScreen() {
  const router = useRouter();
  const themeMode = useAppStore((s) => s.themeMode);
  const theme = useThemePreference(themeMode);

  const projects = useAppStore((s) => s.projects);
  const devices = useAppStore((s) => s.devices);
  const ports = useAppStore((s) => s.ports);
  const schedules = useAppStore((s) => s.schedules);
  const mcp = useAppStore((s) => s.mcp);
  const hosts = useAppStore((s) => s.hosts);

  const [query, setQuery] = useState('');

  const enabledSchedules = schedules.filter((s) => s.enabled).length;
  const connectedMcp = mcp.servers.filter((s) => s.connected || s.alive).length;

  const tiles = useMemo(
    () => [
      {
        id: 'projects',
        title: 'Projects',
        meta: `${projects.length} workspaces`,
        route: '/(tabs)/projects',
        color: theme.tiles.projects,
        renderIcon: () => <Folder size={26} color={theme.tiles.projects} weight="fill" />,
      },
      {
        id: 'devices',
        title: 'Devices & SSH',
        meta: `${devices.length} SSH · ${ports.length} ports`,
        route: '/devices',
        color: theme.tiles.devices,
        renderIcon: () => <HardDrives size={26} color={theme.tiles.devices} weight="fill" />,
      },
      {
        id: 'scheduled',
        title: 'Scheduled',
        meta: `${enabledSchedules}/${schedules.length} active`,
        route: '/schedules',
        color: theme.tiles.scheduled,
        renderIcon: () => <CalendarBlank size={26} color={theme.tiles.scheduled} weight="fill" />,
      },
      {
        id: 'artifacts',
        title: 'Artifacts',
        meta: 'Prototypes & UI',
        route: '/artifacts',
        color: theme.tiles.artifacts,
        renderIcon: () => <Shapes size={26} color={theme.tiles.artifacts} weight="fill" />,
      },
      {
        id: 'supervisor',
        title: 'Supervisor',
        meta: 'Agents & gates',
        route: '/supervisor',
        color: theme.tiles.supervisor,
        renderIcon: () => <UsersThree size={26} color={theme.tiles.supervisor} weight="fill" />,
      },
      {
        id: 'plugins',
        title: 'Skills & MCP',
        meta: `${connectedMcp} MCP · ${mcp.tools.length} tools`,
        route: '/plugins',
        color: theme.tiles.plugins,
        renderIcon: () => <Plug size={26} color={theme.tiles.plugins} weight="fill" />,
      },
      {
        id: 'memory',
        title: 'Memory',
        meta: 'Vanta knowledge',
        route: '/memory',
        color: theme.tiles.memory,
        renderIcon: () => <Brain size={26} color={theme.tiles.memory} weight="fill" />,
      },
      {
        id: 'settings',
        title: 'Settings',
        meta: `${hosts.length} host${hosts.length === 1 ? '' : 's'}`,
        route: '/settings',
        color: theme.tiles.settings,
        renderIcon: () => <Gear size={26} color={theme.tiles.settings} weight="fill" />,
      },
    ],
    [
      projects.length,
      devices.length,
      ports.length,
      enabledSchedules,
      schedules.length,
      connectedMcp,
      mcp.tools.length,
      hosts.length,
      theme.tiles,
    ]
  );

  const visibleTiles = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return tiles;
    return tiles.filter(
      (t) => t.title.toLowerCase().includes(q) || t.meta.toLowerCase().includes(q)
    );
  }, [tiles, query]);

  return (
    <View style={[styles.container, { backgroundColor: theme.bgDeep }]}>
      <TopChrome
        theme={theme}
        right={
          <TouchableOpacity
            onPress={() => router.push('/settings')}
            style={[
              styles.gearBtn,
              { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle },
            ]}
            accessibilityLabel="Open settings"
          >
            <Gear size={19} color={theme.textMain} />
          </TouchableOpacity>
        }
      />

      <ScrollView
        contentContainerStyle={styles.scrollContent}
        showsVerticalScrollIndicator={false}
      >
        <View style={styles.grid}>
          {visibleTiles.map((tile) => (
            <TouchableOpacity
              key={tile.id}
              onPress={() => {
                void Haptics.selectionAsync().catch(() => {});
                router.push(tile.route as never);
              }}
              style={[
                styles.tile,
                { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
              ]}
            >
              <View>
                <Text style={[styles.tileTitle, { color: theme.textMain }]}>{tile.title}</Text>
                <Text style={[styles.tileMeta, { color: theme.textDim }]} numberOfLines={1}>
                  {tile.meta}
                </Text>
              </View>
              <View style={styles.tileIcon}>{tile.renderIcon()}</View>
            </TouchableOpacity>
          ))}
        </View>

        <Text style={[styles.caption, { color: theme.textDim }]}>
          Every connected workspace, SSH device, agent, and tool lives on your paired Aleph Desktop.
        </Text>
      </ScrollView>

      {/* Bottom Search Bar matching Screenshot 2 */}
      <View style={styles.searchWrap}>
        <View
          style={[
            styles.searchPill,
            { backgroundColor: theme.bgSurface, borderColor: theme.borderSubtle },
          ]}
        >
          <MagnifyingGlass size={18} color={theme.textMuted} />
          <TextInput
            value={query}
            onChangeText={setQuery}
            placeholder="Search"
            placeholderTextColor={theme.textDim}
            style={[styles.searchInput, { color: theme.textMain }]}
          />
          {query ? (
            <TouchableOpacity onPress={() => setQuery('')}>
              <X size={16} color={theme.textDim} />
            </TouchableOpacity>
          ) : null}
        </View>
      </View>
    </View>
  );
}

const styles = StyleSheet.create({
  container: {
    flex: 1,
  },
  gearBtn: {
    width: 40,
    height: 40,
    borderRadius: 20,
    borderWidth: 1,
    alignItems: 'center',
    justifyContent: 'center',
  },
  scrollContent: {
    paddingHorizontal: 16,
    paddingTop: 8,
    paddingBottom: 80,
    gap: 18,
  },
  grid: {
    flexDirection: 'row',
    flexWrap: 'wrap',
    gap: 12,
  },
  tile: {
    width: '48.2%',
    minHeight: 112,
    borderWidth: 1,
    borderRadius: 20,
    padding: 16,
    justifyContent: 'space-between',
  },
  tileTitle: {
    fontSize: 16,
    fontWeight: '600',
  },
  tileMeta: {
    fontSize: 12,
    marginTop: 3,
  },
  tileIcon: {
    alignSelf: 'flex-start',
    marginTop: 10,
  },
  caption: {
    fontSize: 13,
    textAlign: 'center',
    lineHeight: 18,
    paddingHorizontal: 18,
  },
  searchWrap: {
    position: 'absolute',
    left: 16,
    right: 16,
    bottom: 6,
  },
  searchPill: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 10,
    borderWidth: 1,
    borderRadius: 26,
    paddingHorizontal: 16,
    height: 48,
  },
  searchInput: {
    flex: 1,
    fontSize: 16,
    padding: 0,
  },
});
