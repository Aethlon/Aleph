import { invoke } from '../transport';

export interface BlameEntry {
  sha: string;
  start_line: number;
  end_line: number;
  original_line_number: number;
  author: string | null;
  author_mail: string | null;
  author_time: number | null;
  author_tz: string | null;
  committer: string | null;
  committer_mail: string | null;
  committer_time: number | null;
  committer_tz: string | null;
  summary: string | null;
  previous: string | null;
  filename: string;
}

export interface StashEntry {
  index: number;
  message: string;
  branch: string | null;
  timestamp: number;
}

export interface GitRemote {
  name: string;
  url: string;
  fetch_url: string;
}

export interface PullRequest {
  title: string;
  url: string;
  number: number;
  author: string;
  state: string;
  body: string;
  head_branch: string;
  base_branch: string;
}

export const getBlame = (filePath: string) =>
  invoke<BlameEntry[]>('git_blame', { filePath });

export const getStashList = (dir: string) =>
  invoke<StashEntry[]>('git_stash_list', { dir });

export const stashSave = (dir: string, message: string) =>
  invoke<void>('git_stash_save', { dir, message });

export const stashApply = (dir: string, index: number) =>
  invoke<void>('git_stash_apply', { dir, index });

export const stashDrop = (dir: string, index: number) =>
  invoke<void>('git_stash_drop', { dir, index });

export const getRemotes = (dir: string) =>
  invoke<GitRemote[]>('git_fetch_remotes', { dir });

export const listPRs = (dir: string) =>
  invoke<PullRequest[]>('git_list_prs', { dir });

export const createPR = (dir: string, title: string, body: string, head: string, base: string) =>
  invoke<string>('git_create_pr', { dir, title, body, head, base });
