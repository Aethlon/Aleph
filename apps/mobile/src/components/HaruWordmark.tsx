import React from 'react';
import { StyleSheet, Text, View } from 'react-native';
import type { HaruTheme } from '../theme/tokens';

export function HaruWordmark({
  theme,
  size = 24,
  subtitle,
}: {
  theme: HaruTheme;
  size?: number;
  subtitle?: string;
}) {
  return (
    <View style={styles.row} accessibilityRole="header" accessibilityLabel={`Aleph ${subtitle ?? ''}`.trim()}>
      <Text
        style={[
          styles.text,
          {
            color: theme.textMain,
            fontSize: size,
            letterSpacing: -0.03 * size,
          },
        ]}
      >
        Aleph
      </Text>
      <View
        style={[
          styles.dot,
          {
            width: Math.max(5, Math.round(size * 0.22)),
            height: Math.max(5, Math.round(size * 0.22)),
            borderRadius: Math.max(3, Math.round(size * 0.11)),
            backgroundColor: theme.accent,
            marginBottom: Math.round(size * 0.12),
          },
        ]}
      />
      {subtitle ? (
        <Text style={[styles.sub, { color: theme.textDim, fontSize: Math.max(13, size * 0.62) }]}>
          {' '}
          {subtitle}
        </Text>
      ) : null}
    </View>
  );
}

const styles = StyleSheet.create({
  row: {
    flexDirection: 'row',
    alignItems: 'flex-end',
  },
  text: {
    fontWeight: '700',
  },
  dot: {
    marginLeft: 2,
  },
  sub: {
    fontWeight: '500',
  },
});
