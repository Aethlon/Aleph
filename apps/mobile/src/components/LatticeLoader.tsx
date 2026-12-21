import React, { useEffect, useRef } from 'react';
import { Animated, StyleSheet, View } from 'react-native';

const GRID = 5;
const CELL_COUNT = GRID * GRID;

/**
 * 5x5 lattice activity indicator for running sessions in the sidebar.
 * Each cell pulses in a diagonal wave; native-driver animations keep it cheap.
 */
export function LatticeLoader({ color, size = 24 }: { color: string; size?: number }) {
  const cellSize = Math.max(2, Math.floor((size - (GRID - 1) * 2) / GRID));
  const values = useRef(
    Array.from({ length: CELL_COUNT }, () => new Animated.Value(0.18)),
  ).current;

  useEffect(() => {
    const animations = values.map((value, index) => {
      const row = Math.floor(index / GRID);
      const col = index % GRID;
      const phase = (row + col) * 45;
      return Animated.loop(
        Animated.sequence([
          Animated.delay(phase),
          Animated.timing(value, {
            toValue: 1,
            duration: 220,
            useNativeDriver: true,
          }),
          Animated.timing(value, {
            toValue: 0.18,
            duration: 360,
            useNativeDriver: true,
          }),
          Animated.delay((GRID * 2 - 2) * 45),
        ]),
      );
    });
    animations.forEach((animation) => animation.start());
    return () => animations.forEach((animation) => animation.stop());
  }, [values]);

  return (
    <View
      style={[styles.grid, { width: size, height: size }]}
      accessibilityRole="progressbar"
      accessibilityLabel="Running"
    >
      {Array.from({ length: GRID }, (_, row) => (
        <View key={row} style={styles.row}>
          {Array.from({ length: GRID }, (_, col) => {
            const value = values[row * GRID + col];
            return (
              <Animated.View
                key={col}
                style={{
                  width: cellSize,
                  height: cellSize,
                  borderRadius: 1,
                  backgroundColor: color,
                  opacity: value,
                  transform: [
                    {
                      scale: value.interpolate({
                        inputRange: [0.18, 1],
                        outputRange: [0.72, 1],
                      }),
                    },
                  ],
                }}
              />
            );
          })}
        </View>
      ))}
    </View>
  );
}

const styles = StyleSheet.create({
  grid: {
    justifyContent: 'space-between',
  },
  row: {
    flexDirection: 'row',
    justifyContent: 'space-between',
  },
});
