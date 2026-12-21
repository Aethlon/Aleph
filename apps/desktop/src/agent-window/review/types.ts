export type ReviewSide = 'new' | 'old';

/** One inline review note attached to a changed line. */
export interface ReviewComment {
  id: string;
  path: string;
  /** New-side line for additions/context, old-side for deletions. */
  line: number;
  side: ReviewSide;
  body: string;
  createdAt: number;
  /** Set when this note was published to the hosting provider. */
  publishedAt?: number;
  publishedUrl?: string;
}

export type ReviewTab = 'changes' | 'checkpoints' | 'runs' | 'checks' | 'pr' | 'design' | 'quality';
