import { describe, expect, it } from 'vitest';
import {
  HEATMAP_WEEKS,
  buildHeatmap,
  bumpUsageDay,
  localDateKey,
  seedUsageHistory,
  usageStats,
  type UsageHistory,
} from '../usageHistory';

describe('usageHistory', () => {
  it('keys days by local calendar date', () => {
    expect(localDateKey(new Date(2026, 11, 16, 23, 59))).toBe('2026-12-16');
    expect(localDateKey(new Date(2026, 0, 5, 0, 1))).toBe('2026-01-05');
  });

  it('seeds conversation start days without inflating existing counts', () => {
    const existing: UsageHistory = { '2026-12-16': 3 };
    const seeded = seedUsageHistory(existing, [
      { startedAtMs: new Date(2026, 11, 16, 9).getTime() },
      { startedAtMs: new Date(2026, 11, 15, 9).getTime() },
      { startedAtMs: new Date(2026, 11, 15, 10).getTime() },
      { startedAtMs: 0 },
    ]);
    expect(seeded).toEqual({
      '2026-12-16': 3,
      '2026-12-15': 2,
    });
    // Nothing to add returns the same object reference.
    expect(seedUsageHistory(seeded, [{ startedAtMs: new Date(2026, 11, 15, 11).getTime() }])).toBe(
      seeded,
    );
  });

  it('bumps a day count', () => {
    expect(bumpUsageDay({ '2026-12-16': 1 }, '2026-12-16')).toEqual({ '2026-12-16': 2 });
    expect(bumpUsageDay({}, '2026-12-16')).toEqual({ '2026-12-16': 1 });
  });

  it('computes active days, current streak and longest streak', () => {
    const history: UsageHistory = {
      '2026-12-01': 1,
      '2026-12-02': 2,
      '2026-12-03': 1,
      '2026-12-13': 1,
      '2026-12-14': 1,
      '2026-12-15': 2,
      '2026-12-16': 4,
    };
    expect(usageStats(history, new Date(2026, 11, 16))).toEqual({
      activeDays: 7,
      currentStreak: 4,
      longestStreak: 4,
      totalUses: 12,
    });
    expect(usageStats(history, new Date(2026, 11, 18)).currentStreak).toBe(0);
  });

  it('builds a 53-week grid with levels, month labels and future flags', () => {
    const today = new Date(2026, 11, 16);
    const history: UsageHistory = {
      [localDateKey(today)]: 4,
      '2026-12-15': 1,
    };
    const weeks = buildHeatmap(history, today);
    expect(weeks).toHaveLength(HEATMAP_WEEKS);
    expect(weeks.every((week) => week.days.length === 7)).toBe(true);
    expect(weeks.some((week) => week.monthLabel)).toBe(true);

    const days = weeks.flatMap((week) => week.days);
    const todayCell = days.find((day) => day.dateKey === localDateKey(today));
    const lowCell = days.find((day) => day.dateKey === '2026-12-15');
    const emptyCell = days.find((day) => day.dateKey === '2026-12-14');
    expect(todayCell?.level).toBe(4);
    expect(lowCell?.level).toBe(1);
    expect(emptyCell?.level).toBe(0);
    expect(days.filter((day) => day.isFuture).length).toBeGreaterThan(0);
  });
});
