/**
 * Grouping rules for the ADE transcript's activity wrapper.
 *
 * A run writes a lot of quiet rows - a reasoning burst, one line per tool
 * call, a lifecycle row, a system notice. Each row is useful on demand, but
 * as a wall they bury the answer. This module folds consecutive activity
 * entries into one run and names that run in at most four words
 * ("Thinking", "Reading 3 files", "Running tests", "Done").
 *
 * Everything here is pure so the summary rules can be tested without a DOM.
 * The transcript itself no longer draws a group header: the run order helpers
 * are still used to keep each answer ahead of its trace.
 */

export type ActivityOutcome = 'completed' | 'failed' | 'stopped' | 'interrupted';

export interface ActivityToolSignal {
  name: string;
  status?: string;
  input?: Record<string, unknown>;
  output?: string;
}

/** The minimum a transcript entry has to expose to be summarised. */
export interface ActivitySignal {
  kind: 'work' | 'run' | 'system' | 'marker';
  tools?: ActivityToolSignal[];
  reasoning?: boolean;
  outcome?: ActivityOutcome;
  title?: string;
  detail?: string;
  markerKind?: string;
  running?: boolean;
}

export interface ActivitySummary {
  /** Header text. Never more than four words. */
  summary: string;
  /** Quiet secondary count on the right, when there is one. */
  meta?: string;
  hasError: boolean;
  running: boolean;
}

export type ActivityToolKind =
  | 'read'
  | 'edit'
  | 'run'
  | 'test'
  | 'search'
  | 'delegate'
  | 'web'
  | 'memory'
  | 'other';

/** At most four words, whitespace collapsed. */
export function wordLimit(text: string, max = 4): string {
  const words = text.trim().split(/\s+/).filter(Boolean);
  if (words.length <= max) return words.join(' ');
  return words.slice(0, max).join(' ');
}

function firstString(input: Record<string, unknown> | undefined, keys: string[]): string {
  if (!input) return '';
  for (const key of keys) {
    const value = input[key];
    if (typeof value === 'string' && value.trim()) return value.trim();
  }
  return '';
}

/** A shell command that runs a test suite, however the project spells it. */
const TEST_COMMAND =
  /\b(?:tests?|testing|vitest|jest|pytest|spec|playwright|cypress)\b|cargo\s+test|go\s+test|npm\s+(?:run\s+)?test|pnpm\s+test|yarn\s+test|dotnet\s+test|ctest/i;

/**
 * What a tool call did, in the same vocabulary the transcript uses. The order
 * matters: delegation and shell calls are checked before the generic
 * read/write substrings so `delegate_task` never counts as a read.
 */
export function activityToolKind(tool: ActivityToolSignal): ActivityToolKind {
  const name = (tool.name ?? '').toLowerCase();
  if (/delegate|swarm|sub[_-]?agent/.test(name)) return 'delegate';
  if (/run_command|run_terminal|execute_command|bash|shell|terminal|command/.test(name)) {
    const command = firstString(tool.input, ['command', 'cmd', 'script', 'shell_command']);
    return command && TEST_COMMAND.test(command) ? 'test' : 'run';
  }
  if (/write|edit|patch|create|apply|replace|insert|delete/.test(name)) return 'edit';
  if (/grep|search|find|glob|query/.test(name)) return 'search';
  if (/read|view|batch|list|open|file/.test(name)) return 'read';
  if (/browse|browser|fetch|web|http|url/.test(name)) return 'web';
  if (/memory|remember|recall|knowledge/.test(name)) return 'memory';
  return 'other';
}

function plural(count: number, noun: string): string {
  return `${count} ${noun}${count === 1 ? '' : 's'}`;
}

function markerSummary(kind: string | undefined): string {
  switch (kind) {
    case 'instructions':
      return 'Instructions updated';
    case 'profile':
      return 'Model switched';
    case 'failover':
      return 'Failover';
    case 'compaction':
      return 'Context compacted';
    default:
      return 'Session updated';
  }
}

/**
 * The one-line summary of an activity run.
 *
 * Precedence is deliberate:
 * 1. a failure always wins, so a red run can never read "Done";
 * 2. tool work describes what was done, by the most specific category;
 * 3. reasoning alone is "Thinking";
 * 4. a lifecycle row alone is its outcome ("Done", "Run failed");
 * 5. system notices and markers fall back to their own short label.
 */
export function summarizeActivity(entries: readonly ActivitySignal[]): ActivitySummary {
  const safe = entries.filter(Boolean);
  const tools = safe.flatMap((entry) => entry.tools ?? []);
  const toolKinds = tools.map(activityToolKind);
  const running =
    safe.some((entry) => entry.running) ||
    tools.some((tool) => tool.status === 'running' || tool.status === 'started');
  const outcomes = safe.flatMap((entry) => (entry.outcome ? [entry.outcome] : []));
  const failedRun = outcomes.includes('failed');
  const failedTool = tools.some(
    (tool) =>
      tool.status === 'failed' ||
      tool.status === 'error' ||
      (typeof tool.output === 'string' && tool.output.startsWith('Tool error:')),
  );
  const warned = safe.some((entry) =>
    /error|failed|denied|blocked|rejected/i.test(`${entry.title ?? ''} ${entry.detail ?? ''}`),
  );
  const hasError = failedRun || failedTool || warned;
  const count = (kind: ActivityToolKind) => toolKinds.filter((value) => value === kind).length;

  let summary: string;
  if (failedRun) {
    summary = 'Run failed';
  } else if (failedTool) {
    summary = 'Tool failed';
  } else if (warned) {
    summary = 'Needs attention';
  } else if (tools.length > 0) {
    if (count('edit')) summary = `Editing ${plural(count('edit'), 'file')}`;
    else if (count('test')) summary = 'Running tests';
    else if (count('run')) summary = 'Running commands';
    else if (count('read')) summary = `Reading ${plural(count('read'), 'file')}`;
    else if (count('search')) summary = 'Searching files';
    else if (count('delegate')) summary = 'Delegating work';
    else if (count('web')) summary = 'Browsing pages';
    else if (count('memory')) summary = 'Recalling memory';
    else summary = 'Using tools';
  } else if (safe.some((entry) => entry.reasoning)) {
    summary = 'Thinking';
  } else if (outcomes.length > 0) {
    const outcome = outcomes[outcomes.length - 1];
    summary =
      outcome === 'failed'
        ? 'Run failed'
        : outcome === 'stopped'
          ? 'Run stopped'
          : outcome === 'interrupted'
            ? 'Run interrupted'
            : 'Done';
  } else if (safe.length > 0 && safe.every((entry) => entry.kind === 'system')) {
    const titles = [...new Set(safe.map((entry) => wordLimit(entry.title ?? '')).filter(Boolean))];
    summary = titles.length === 1 ? titles[0] : 'System notes';
  } else if (safe.some((entry) => entry.kind === 'marker')) {
    summary = markerSummary(safe.find((entry) => entry.kind === 'marker')?.markerKind);
  } else {
    summary = running ? 'Working' : 'Done';
  }

  return {
    summary: wordLimit(summary),
    meta: safe.length > 1 ? String(safe.length) : undefined,
    hasError,
    running,
  };
}

export type ActivityRun<T> =
  | { kind: 'activity'; key: string; entries: T[]; coalesced?: number }
  | { kind: 'plain'; key: string; entry: T };

/**
 * Fold consecutive activity entries into runs.
 *
 * A lone activity entry stays plain: it is already one row, and wrapping it
 * would add a second line to say what the row already says. `minEntries`
 * exists so a caller can force even single entries behind the wrapper.
 */
export function buildActivityRuns<T>(
  items: readonly T[],
  isActivity: (item: T) => boolean,
  keyOf: (item: T) => string,
  minEntries = 2,
): ActivityRun<T>[] {
  const runs: ActivityRun<T>[] = [];
  let pending: T[] = [];
  const flush = () => {
    if (pending.length === 0) return;
    if (pending.length >= Math.max(1, minEntries)) {
      runs.push({ kind: 'activity', key: `activity:${keyOf(pending[0])}`, entries: pending });
    } else {
      for (const entry of pending) runs.push({ kind: 'plain', key: keyOf(entry), entry });
    }
    pending = [];
  };
  for (const item of items) {
    if (isActivity(item)) {
      pending.push(item);
    } else {
      flush();
      runs.push({ kind: 'plain', key: keyOf(item), entry: item });
    }
  }
  flush();
  return runs;
}

/** Newest runs kept as individual groups; the rest fold into one row. */
export const MAX_ACTIVITY_GROUPS = 6;

/**
 * Cap the visible activity runs. Older runs are coalesced into a single
 * "Earlier activity" run at the top of the transcript, so a long thread has
 * a constant number of activity rows no matter how many turns it holds.
 *
 * Runs that carry an error are never coalesced: folding one into a big group
 * would either hide it while collapsed or force the whole group open. They
 * stay individual rows at their original position.
 */
export function capActivityRuns<T>(
  runs: readonly ActivityRun<T>[],
  maxGroups = MAX_ACTIVITY_GROUPS,
  isError?: (entries: T[]) => boolean,
): ActivityRun<T>[] {
  const groups = runs.filter(
    (run): run is Extract<ActivityRun<T>, { kind: 'activity' }> => run.kind === 'activity',
  );
  const limit = Math.max(1, maxGroups);
  if (groups.length <= limit) return [...runs];
  const keep = limit - 1;
  const older = groups
    .slice(0, groups.length - keep)
    .filter((group) => !isError?.(group.entries));
  if (older.length === 0) return [...runs];
  const olderKeys = new Set(older.map((group) => group.key));
  const merged: ActivityRun<T> = {
    kind: 'activity',
    key: 'activity:earlier',
    entries: older.flatMap((group) => group.entries),
    coalesced: older.length,
  };
  return [merged, ...runs.filter((run) => !(run.kind === 'activity' && olderKeys.has(run.key)))];
}

/**
 * Move each run segment's activity disclosures after its final answer.
 *
 * A run segment is delimited by a boundary entry (the next user prompt). The
 * reader wants the assistant's answer first and the trace afterwards, so
 * every activity run in the segment moves behind the last plain entry that
 * counts as an answer. Activity runs keep their relative order; a segment
 * without an answer keeps the original order untouched.
 */
export function orderActivityAfterAnswer<T>(
  runs: readonly ActivityRun<T>[],
  isSegmentBoundary: (entry: T) => boolean,
  isFinalAnswer: (entry: T) => boolean,
): ActivityRun<T>[] {
  const ordered: ActivityRun<T>[] = [];
  let segment: ActivityRun<T>[] = [];
  const flush = () => {
    if (segment.length === 0) return;
    let answer: ActivityRun<T> | undefined;
    for (let index = segment.length - 1; index >= 0; index -= 1) {
      const run = segment[index];
      if (run.kind === 'plain' && isFinalAnswer(run.entry)) {
        answer = run;
        break;
      }
    }
    const activities = segment.filter(
      (run): run is Extract<ActivityRun<T>, { kind: 'activity' }> => run.kind === 'activity',
    );
    if (!answer || activities.length === 0) {
      ordered.push(...segment);
      segment = [];
      return;
    }
    const rest: ActivityRun<T>[] = segment.filter((run) => run.kind !== 'activity');
    const at = rest.indexOf(answer);
    ordered.push(...rest.slice(0, at + 1), ...activities, ...rest.slice(at + 1));
    segment = [];
  };
  for (const run of runs) {
    segment.push(run);
    if (run.kind === 'plain' && isSegmentBoundary(run.entry)) flush();
  }
  flush();
  return ordered;
}
