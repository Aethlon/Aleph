// Dependency-free subsequence fuzzy matcher used by the command palette /
// quick open. Case-insensitive; scoring favors consecutive matches, word-
// boundary starts, camelCase humps, whole-query prefixes and shorter targets.

export interface FuzzyMatch {
  score: number;
  /** Indices into the target string where query chars matched. */
  positions: number[];
}

const SEPARATOR_RE = /[\s\-_.\\/]/;

function isUpper(ch: string): boolean {
  return ch >= 'A' && ch <= 'Z';
}

function isLower(ch: string): boolean {
  return ch >= 'a' && ch <= 'z';
}

function isDigit(ch: string): boolean {
  return ch >= '0' && ch <= '9';
}

/**
 * Bonus for matching `target[idx]`, given the previous matched position
 * (`prevIdx`, -1 for the first match).
 */
function charBonus(target: string, idx: number, prevIdx: number): number {
  let score = 10; // base match

  if (prevIdx >= 0) {
    if (idx === prevIdx + 1) {
      score += 14; // consecutive streak
    } else {
      score -= Math.min(idx - prevIdx - 1, 8) * 0.6; // gap penalty (capped)
    }
  }

  if (idx === 0) {
    score += 20; // start-of-string boundary
  } else {
    const prev = target[idx - 1];
    const cur = target[idx];
    if (SEPARATOR_RE.test(prev)) {
      score += 18; // after -, _, ., /, space…
    } else if (isLower(prev) && isUpper(cur)) {
      score += 14; // camelCase hump
    } else if ((isDigit(prev) || isDigit(cur)) && isDigit(prev) !== isDigit(cur)) {
      score += 10; // letter?digit transition
    }
  }

  return score;
}

/** Max gap carried into the memo key (beyond this all gaps score the same). */
const GAP_BUCKETS = 9;

/**
 * Score `query` against `target` as a case-insensitive subsequence match.
 * Returns null when the query cannot be matched. An empty query matches
 * everything with score 0 and no positions.
 */
export function fuzzyScore(query: string, target: string): FuzzyMatch | null {
  if (!query) return { score: 0, positions: [] };

  const q = query.toLowerCase();
  const t = target.toLowerCase();
  const m = q.length;
  const n = t.length;
  if (m > n) return null;

  // Fast feasibility check: every query char must exist in the target.
  for (let i = 0; i < m; i++) {
    if (!t.includes(q[i])) return null;
  }

  type Res = { score: number; positions: number[] };
  const memo = new Map<number, Res | null>();

  // Match q[qi..] somewhere in t[ti..]; `gap` = chars skipped since the last
  // match (-1 when no char matched yet). Returns best (score, positions).
  function best(qi: number, ti: number, gap: number): Res | null {
    if (qi === m) return { score: 0, positions: [] };
    if (n - ti < m - qi) return null;

    const bucket = gap < 0 ? 0 : Math.min(gap, GAP_BUCKETS - 2) + 1;
    const key = (qi * (n + 1) + ti) * GAP_BUCKETS + bucket;
    const hit = memo.get(key);
    if (hit !== undefined) return hit;

    // Option A: match q[qi] at t[ti]. Preferred over skipping on score ties,
    // so equal-scoring alignments resolve to the earliest match.
    let matchRes: Res | null = null;
    if (q.charCodeAt(qi) === t.charCodeAt(ti)) {
      const prevIdx = gap < 0 ? -1 : ti - gap - 1;
      const sub = best(qi + 1, ti + 1, 0);
      if (sub) {
        const total = charBonus(target, ti, prevIdx) + sub.score;
        matchRes = { score: total, positions: [ti, ...sub.positions] };
      }
    }

    // Option B: skip t[ti].
    const skipRes = best(qi, ti + 1, gap < 0 ? -1 : gap + 1);

    let result: Res | null;
    if (matchRes !== null && (skipRes === null || matchRes.score >= skipRes.score)) {
      result = matchRes;
    } else {
      result = skipRes;
    }

    memo.set(key, result);
    return result;
  }

  const res = best(0, 0, -1);
  if (!res) return null;

  let score = res.score;
  // Whole-query prefix bonus ("app" ranking "application" high).
  if (t.startsWith(q)) score += 25;
  // Shorter targets rank higher for equal-quality matches.
  score -= n * 0.05;

  return { score, positions: res.positions };
}

export interface FuzzyFilterResult<T> {
  item: T;
  score: number;
  positions: number[];
}

/**
 * Convenience filter: fuzzy-scores every item via `getText` and returns the
 * matches sorted by score descending. With an empty query every item passes
 * with score 0, preserving input order.
 */
export function fuzzyFilter<T>(
  query: string,
  items: readonly T[],
  getText: (item: T) => string,
): FuzzyFilterResult<T>[] {
  if (!query) {
    return items.map((item) => ({ item, score: 0, positions: [] }));
  }
  const out: FuzzyFilterResult<T>[] = [];
  for (const item of items) {
    const res = fuzzyScore(query, getText(item));
    if (res) out.push({ item, score: res.score, positions: res.positions });
  }
  out.sort((a, b) => b.score - a.score);
  return out;
}
