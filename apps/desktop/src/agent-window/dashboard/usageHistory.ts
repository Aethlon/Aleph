/**
 * Daily usage history for the Dashboard activity heatmap.
 *
 * Stored as `{ "YYYY-MM-DD": count }` under `haru:usage-history:v1`. Dates are
 * local calendar days so the streak and "today" column match the person's
 * clock, not UTC midnight.
 */

export const USAGE_HISTORY_KEY = 'haru:usage-history:v1';
export const HEATMAP_WEEKS = 53;

export type UsageHistory = Record<string, number>;

export interface UsageConversation {
  startedAtMs?: number;
  running?: boolean;
  threadId?: string;
}

export interface HeatmapDay {
  dateKey: string;
  date: Date;
  count: number;
  level: 0 | 1 | 2 | 3 | 4;
  isFuture: boolean;
}

export interface HeatmapWeek {
  days: HeatmapDay[];
  monthLabel: string | null;
}

export interface UsageStats {
  activeDays: number;
  currentStreak: number;
  longestStreak: number;
  totalUses: number;
}

export function localDateKey(date: Date): string {
  const year = date.getFullYear();
  const month = String(date.getMonth() + 1).padStart(2, '0');
  const day = String(date.getDate()).padStart(2, '0');
  return `${year}-${month}-${day}`;
}

function startOfLocalDay(date: Date): Date {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate());
}

function addDays(date: Date, days: number): Date {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate() + days);
}

function dayNumber(dateKey: string): number | null {
  const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(dateKey);
  if (!match) return null;
  const year = Number(match[1]);
  const month = Number(match[2]);
  const day = Number(match[3]);
  if (!Number.isFinite(year) || month < 1 || month > 12 || day < 1 || day > 31) return null;
  return Math.floor(Date.UTC(year, month - 1, day) / 86_400_000);
}

export function readUsageHistory(): UsageHistory {
  try {
    const raw = localStorage.getItem(USAGE_HISTORY_KEY);
    if (!raw) return {};
    const parsed: unknown = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    const out: UsageHistory = {};
    for (const [key, value] of Object.entries(parsed as Record<string, unknown>)) {
      if (!/^\d{4}-\d{2}-\d{2}$/.test(key)) continue;
      if (typeof value !== 'number' || !Number.isFinite(value) || value <= 0) continue;
      out[key] = Math.floor(value);
    }
    return out;
  } catch {
    return {};
  }
}

export function writeUsageHistory(history: UsageHistory): void {
  try {
    localStorage.setItem(USAGE_HISTORY_KEY, JSON.stringify(history));
  } catch {
    /* Storage is optional; a full/disabled store must not break the dashboard. */
  }
}

/** Merge conversation start days into the stored history without inflating. */
export function seedUsageHistory(
  history: UsageHistory,
  conversations: readonly UsageConversation[],
): UsageHistory {
  const seeded: UsageHistory = {};
  for (const conversation of conversations) {
    const ts = conversation.startedAtMs;
    if (typeof ts !== 'number' || !Number.isFinite(ts) || ts <= 0) continue;
    const date = new Date(ts);
    if (Number.isNaN(date.getTime())) continue;
    const key = localDateKey(date);
    seeded[key] = (seeded[key] ?? 0) + 1;
  }
  const next: UsageHistory = { ...history };
  let changed = false;
  for (const [key, count] of Object.entries(seeded)) {
    const current = next[key] ?? 0;
    if (count > current) {
      next[key] = count;
      changed = true;
    }
  }
  return changed ? next : history;
}

export function bumpUsageDay(
  history: UsageHistory,
  dateKey: string,
  amount = 1,
): UsageHistory {
  const current = history[dateKey] ?? 0;
  return { ...history, [dateKey]: Math.max(0, current + amount) };
}

export function usageStats(history: UsageHistory, today = new Date()): UsageStats {
  const entries = Object.entries(history)
    .filter(([key, count]) => count > 0 && dayNumber(key) !== null)
    .sort(([a], [b]) => a.localeCompare(b));
  const activeDays = entries.length;
  const totalUses = entries.reduce((sum, [, count]) => sum + count, 0);

  let longestStreak = 0;
  let run = 0;
  let previousDay: number | null = null;
  for (const [key] of entries) {
    const day = dayNumber(key);
    if (day === null) continue;
    if (previousDay !== null && day === previousDay + 1) run += 1;
    else run = 1;
    if (run > longestStreak) longestStreak = run;
    previousDay = day;
  }

  let currentStreak = 0;
  let cursor = startOfLocalDay(today);
  while ((history[localDateKey(cursor)] ?? 0) > 0) {
    currentStreak += 1;
    cursor = addDays(cursor, -1);
  }

  return { activeDays, currentStreak, longestStreak, totalUses };
}

function levelFor(count: number, max: number): 0 | 1 | 2 | 3 | 4 {
  if (count <= 0) return 0;
  if (max <= 1) return 2;
  const ratio = count / max;
  if (ratio <= 0.25) return 1;
  if (ratio <= 0.5) return 2;
  if (ratio <= 0.75) return 3;
  return 4;
}

export function buildHeatmap(
  history: UsageHistory,
  today = new Date(),
  weeksCount = HEATMAP_WEEKS,
): HeatmapWeek[] {
  const todayDay = startOfLocalDay(today);
  const currentWeekStart = addDays(todayDay, -todayDay.getDay());
  const firstWeekStart = addDays(currentWeekStart, -(weeksCount - 1) * 7);
  const max = Object.values(history).reduce((value, count) => Math.max(value, count), 0);
  const weeks: HeatmapWeek[] = [];
  let previousMonth: number | null = null;

  for (let weekIndex = 0; weekIndex < weeksCount; weekIndex += 1) {
    const weekStart = addDays(firstWeekStart, weekIndex * 7);
    const days: HeatmapDay[] = [];
    for (let dayIndex = 0; dayIndex < 7; dayIndex += 1) {
      const date = addDays(weekStart, dayIndex);
      const dateKey = localDateKey(date);
      const count = history[dateKey] ?? 0;
      days.push({
        dateKey,
        date,
        count,
        level: levelFor(count, max),
        isFuture: date.getTime() > todayDay.getTime(),
      });
    }
    const month = weekStart.getMonth();
    const monthLabel =
      previousMonth === null || month !== previousMonth
        ? weekStart.toLocaleString(undefined, { month: 'short' })
        : null;
    previousMonth = month;
    weeks.push({ days, monthLabel });
  }

  return weeks;
}
