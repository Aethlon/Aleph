import * as Haptics from 'expo-haptics';
import React from 'react';
import { StyleSheet, Text, TouchableOpacity, View } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';
import { List } from 'phosphor-react-native';
import { useAppStore } from '../store/useAppStore';
import type { HaruTheme } from '../theme/tokens';

export function TopChrome({
  theme,
  title,
  right,
  leftAction,
}: {
  theme: HaruTheme;
  title?: string;
  right?: React.ReactNode;
  leftAction?: React.ReactNode;
}) {
  const insets = useSafeAreaInsets();
  const setDrawerOpen = useAppStore((s) => s.setDrawerOpen);
  const connState = useAppStore((s) => s.connState);

  const dotColor =
    connState === 'online'
      ? theme.success
      : connState === 'reconnecting'
        ? theme.warning
        : theme.error;

  return (
    <View style={[styles.bar, { paddingTop: Math.max(8, insets.top + 4) }]}>
      {leftAction ?? (
        <TouchableOpacity
          onPress={() => {
            void Haptics.selectionAsync().catch(() => {});
            setDrawerOpen(true);
          }}
          style={[
            styles.circleBtn,
            { backgroundColor: theme.bgElevated, borderColor: theme.borderSubtle },
          ]}
          accessibilityLabel="Open navigation drawer"
        >
          <List size={20} color={theme.textMain} weight="bold" />
          <View style={[styles.statusDot, { backgroundColor: dotColor, borderColor: theme.bgDeep }]} />
        </TouchableOpacity>
      )}

      {title ? (
        <Text style={[styles.title, { color: theme.textMain }]} numberOfLines={1}>
          {title}
        </Text>
      ) : (
        <View style={{ flex: 1 }} />
      )}

      <View style={styles.right}>{right}</View>
    </View>
  );
}

const styles = StyleSheet.create({
  bar: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    paddingHorizontal: 16,
    paddingBottom: 8,
    gap: 10,
  },
  circleBtn: {
    width: 42,
    height: 42,
    borderRadius: 21,
    borderWidth: 1,
    alignItems: 'center',
    justifyContent: 'center',
  },
  statusDot: {
    position: 'absolute',
    right: 2,
    bottom: 2,
    width: 9,
    height: 9,
    borderRadius: 5,
    borderWidth: 1.5,
  },
  title: {
    flex: 1,
    fontSize: 18,
    fontWeight: '700',
    letterSpacing: -0.3,
  },
  right: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: 8,
  },
});
