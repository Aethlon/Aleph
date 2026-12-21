import { beforeEach, describe, expect, it } from 'vitest';
import { useAgentPrefs } from '../prefs';

beforeEach(() => {
  useAgentPrefs.setState({ reviewComments: {} });
});

describe('review comment publishing state', () => {
  it('marks a note as published and keeps the hosted url', () => {
    useAgentPrefs.setState({
      reviewComments: {
        t1: [
          {
            id: 'rc-1',
            path: 'src/lib.rs',
            line: 42,
            side: 'new',
            body: 'simplify',
            createdAt: 1,
          },
        ],
      },
    });
    useAgentPrefs.getState().markReviewCommentPublished('t1', 'rc-1', 'https://github.com/o/r/pull/1#discussion_r1');
    const comment = useAgentPrefs.getState().reviewComments.t1[0];
    expect(comment.publishedAt).toBeGreaterThan(0);
    expect(comment.publishedUrl).toContain('discussion_r1');
  });

  it('does not touch other notes', () => {
    useAgentPrefs.setState({
      reviewComments: {
        t1: [
          { id: 'a', path: 'a', line: 1, side: 'new', body: 'a', createdAt: 1 },
          { id: 'b', path: 'b', line: 2, side: 'new', body: 'b', createdAt: 2 },
        ],
      },
    });
    useAgentPrefs.getState().markReviewCommentPublished('t1', 'a', null);
    expect(useAgentPrefs.getState().reviewComments.t1[0].publishedAt).toBeGreaterThan(0);
    expect(useAgentPrefs.getState().reviewComments.t1[1].publishedAt).toBeUndefined();
  });
});
