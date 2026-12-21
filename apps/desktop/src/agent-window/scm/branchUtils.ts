import type { ScmBranchItem } from '../../lib/api/scm';

/** Split a remote-tracking branch (`origin/article-engine`) into remote + short name. */
export function remoteBranchParts(branch: ScmBranchItem): { remote: string; short: string } {
  const shortRef = branch.name.replace(/^refs\/remotes\//, '');
  const slash = shortRef.indexOf('/');
  if (slash < 0) return { remote: 'remote', short: shortRef };
  return {
    remote: shortRef.slice(0, slash),
    short: shortRef.slice(slash + 1),
  };
}

export function branchDisplayName(branch: ScmBranchItem): string {
  return branch.isRemote ? remoteBranchParts(branch).short : branch.name;
}

export function branchMatchesSearch(branch: ScmBranchItem, query: string): boolean {
  const q = query.trim().toLowerCase();
  if (!q) return true;
  return (
    branch.name.toLowerCase().includes(q) ||
    branch.fullName.toLowerCase().includes(q) ||
    (branch.lastCommitSummary ?? '').toLowerCase().includes(q)
  );
}
