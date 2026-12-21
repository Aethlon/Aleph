export interface ParsedCommit {
  hash: string;
  parents: string[];
  author: string;
  date: string;
  message: string;
  refs: string[];
  insertions: number;
  deletions: number;
  lane: number;
  incoming: (string | null)[];
  outgoing: (string | null)[];
}

export function parseRichLogLine(line: string): ParsedCommit | null {
  const parts = line.split('|');
  if (parts.length < 6) return null;
  const hash = parts[0] || '';
  if (!hash) return null;
  const parentStr = (parts[1] || '').trim();
  const parents = parentStr ? parentStr.split(' ').filter(Boolean) : [];
  const author = parts[2] || '';
  const date = parts[3] || '';
  // Guard against commit subjects that contain pipe characters.
  const [refsRaw, insRaw, delRaw] = parts.length > 8 ? parts.slice(-3) : parts.slice(5);
  const message = parts.length > 8 ? parts.slice(4, -3).join('|') : parts[4] || '';
  const refs = (refsRaw || '')
    .split(',')
    .map((r) => r.trim())
    .filter(Boolean);
  const insertions = parseInt(insRaw || '0', 10) || 0;
  const deletions = parseInt(delRaw || '0', 10) || 0;
  return {
    hash,
    parents,
    author,
    date,
    message,
    refs,
    insertions,
    deletions,
    lane: 0,
    incoming: [],
    outgoing: [],
  };
}

export function computeLanes(commits: ParsedCommit[]): ParsedCommit[] {
  let activeLanes: (string | null)[] = [];
  const result: ParsedCommit[] = [];
  for (const commit of commits) {
    const incoming = [...activeLanes];
    let myLane = incoming.indexOf(commit.hash);
    if (myLane === -1) {
      myLane = incoming.indexOf(null);
      if (myLane === -1) myLane = incoming.length;
    }
    const outgoing = [...incoming];
    outgoing[myLane] = null;
    if (commit.parents.length > 0) {
      const p0 = commit.parents[0];
      if (!outgoing.includes(p0)) outgoing[myLane] = p0;
      for (let i = 1; i < commit.parents.length; i++) {
        const p = commit.parents[i];
        if (!outgoing.includes(p)) {
          let free = outgoing.indexOf(null);
          if (free === -1) free = outgoing.length;
          outgoing[free] = p;
        }
      }
    }
    while (outgoing.length > 0 && outgoing[outgoing.length - 1] === null) outgoing.pop();
    result.push({ ...commit, lane: myLane, incoming, outgoing });
    activeLanes = outgoing;
  }
  return result;
}

export function parseCommitMessage(message: string): { tag: string; text: string } | null {
  const regex = /^(feat|fix|chore|docs|style|refactor|test|perf|build|ci|release)(?:\([\w-]+\))?!?\s*:\s*(.*)$/i;
  const match = message.match(regex);
  if (match) return { tag: match[1].toLowerCase(), text: match[2] };
  const squareRegex = /^\[(feat|fix|chore|docs|style|refactor|test|perf|build|ci|release)\]\s*(.*)$/i;
  const squareMatch = message.match(squareRegex);
  if (squareMatch) return { tag: squareMatch[1].toLowerCase(), text: squareMatch[2] };
  return null;
}

export function parseMergeSubject(message: string): { source: string; target: string } | null {
  const into = /^Merge (?:branch |pull request #\d+ from )?['`]?([^\s'`]+)['`]? into ['`]?([^\s'`]+)['`]?/i.exec(message);
  if (into) return { source: into[1], target: into[2] };
  const pr = /^Merge pull request #(\d+) from ([^\s]+)/i.exec(message);
  if (pr) return { source: `#${pr[1]} (${pr[2]})`, target: '' };
  const br = /^Merge (?:remote-tracking )?branch ['`]?([^\s'`]+)['`]?$/i.exec(message);
  if (br) return { source: br[1], target: '' };
  return null;
}
