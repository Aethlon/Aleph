import * as Haptics from 'expo-haptics';
import { Tabs } from 'expo-router';
import React from 'react';
import { Platform, StyleSheet, Text, TouchableOpacity, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { ChatCircle, Folder, Robot, SquaresFour } from 'phosphor-react-native';
import { useAppStore } from '../../src/store/useAppStore';
import { useThemePreference } from '../../src/theme/tokens';

type FloatingTabBarProps = Parameters<NonNullable<React.ComponentProps<typeof Tabs>['tabBar']>>[0];

function FloatingTabBar({ state, emitter, navigateToTab }: FloatingTabBarProps) {
  const insets = useSafeAreaInsets();
  const themeMode = useAppStore((s) => s.themeMode);
  const theme = useThemePreference(themeMode);

  const items: {
    name: string;
    label: string;
    renderIcon: (active: boolean, color: string) => React.ReactNode;
  }[] = [
    {
      name: 'index',
      label: 'Chat',
      renderIcon: (active, color) => (
        <ChatCircle size={22} color={color} weight={active ? 'fill' : 'regular'} />
      ),
    },
    {
      name: 'projects',
      label: 'Projects',
      renderIcon: (active, color) => (
        <Folder size={22} color={color} weight={active ? 'fill' : 'regular'} />
      ),
    },
    {
      name: 'agents',
      label: 'Agents',
      renderIcon: (active, color) => (
        <Robot size={22} color={color} weight={active ? 'fill' : 'regular'} />
      ),
    },
    {
      name: 'more',
      label: 'More',
      renderIcon: (active, color) => (
        <SquaresFour size={22} color={color} weight={active ? 'fill' : 'regular'} />
      ),
    },
  ];

  return (
    <View
      style={[
        styles.outer,
        {
          backgroundColor: theme.bgDeep,
          paddingBottom: Math.max(10, insets.bottom + (Platform.OS === 'ios' ? 0 : 4)),
        },
      ]}
    >
      <View
        style={[
          styles.pill,
          {
            backgroundColor: theme.bgSurface,
            borderColor: theme.borderSubtle,
          },
        ]}
      >
        {state.routes.map((route, index) => {
          const item = items.find((i) => i.name === route.name);
          if (!item) return null;
          const focused = state.index === index;
          const color = focused ? theme.textMain : theme.textDim;

          return (
            <TouchableOpacity
              key={route.key}
              accessibilityRole="button"
              accessibilityState={focused ? { selected: true } : {}}
              accessibilityLabel={item.label}
              onPress={() => {
                void Haptics.selectionAsync().catch(() => {});
                const event = emitter.emit({
                  type: 'tabPress',
                  target: route.key,
                  canPreventDefault: true,
                });
                if (!focused && !event.defaultPrevented) {
                  navigateToTab(route.key);
                }
              }}
              style={[
                styles.tabBtn,
                focused && { backgroundColor: theme.bgElevated },
              ]}
            >
              {item.renderIcon(focused, color)}
              <Text style={[styles.tabLabel, { color }]} numberOfLines={1}>
                {item.label}
              </Text>
            </TouchableOpacity>
          );
        })}
      </View>
    </View>
  );
}

export default function TabLayout() {
  const themeMode = useAppStore((s) => s.themeMode);
  const theme = useThemePreference(themeMode);

  return (
    <Tabs
      tabBar={(props) => <FloatingTabBar {...props} />}
      screenOptions={{
        headerShown: false,
        sceneStyle: { backgroundColor: theme.bgDeep },
      }}
    >
      <Tabs.Screen name="index" />
      <Tabs.Screen name="projects" />
      <Tabs.Screen name="agents" />
      <Tabs.Screen name="more" />
    </Tabs>
  );
}

const styles = StyleSheet.create({
  outer: {
    paddingHorizontal: 18,
    paddingTop: 6,
  },
  pill: {
    flexDirection: 'row',
    alignItems: 'center',
    borderWidth: 1,
    borderRadius: 30,
    padding: 5,
    gap: 4,
  },
  tabBtn: {
    flex: 1,
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'center',
    gap: 6,
    borderRadius: 24,
    paddingVertical: 10,
    paddingHorizontal: 6,
  },
  tabLabel: {
    fontSize: 12,
    fontWeight: '600',
  },
});
