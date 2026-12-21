import { beforeEach, describe, expect, it } from 'vitest';
import {
  hasThreadIntent,
  migrateLegacyThreadSelection,
  selectedThreadFor,
  useThreadSelection,
} from '../threadSelection';

beforeEach(() => {
  useThreadSelection.setState({ byProject: {}, legacyMigrated: {} });
});

describe('thread selection', () => {
  it('keys the selected thread by canonical project root', () => {
    const store = useThreadSelection.getState();
    store.selectThread('C:/work/a', 'thread-a');
    store.selectThread('C:/work/b', 'thread-b');

    expect(selectedThreadFor('C:/work/a')).toBe('thread-a');
    expect(selectedThreadFor('C:/work/b')).toBe('thread-b');
  });

  it('clears one project without touching another', () => {
    const store = useThreadSelection.getState();
    store.selectThread('C:/work/a', 'thread-a');
    store.selectThread('C:/work/b', 'thread-b');
    store.selectThread('C:/work/a', null);

    expect(selectedThreadFor('C:/work/a')).toBeNull();
    expect(selectedThreadFor('C:/work/b')).toBe('thread-b');
  });

  it('returns null for a missing project or an unknown project', () => {
    expect(selectedThreadFor(null)).toBeNull();
    expect(selectedThreadFor('C:/work/unknown')).toBeNull();
  });

  it('treats an explicit clear as intent that a legacy cache cannot override', () => {
    useThreadSelection.getState().selectThread('C:/work/a', 'thread-a');
    useThreadSelection.getState().selectThread('C:/work/a', null);

    expect(hasThreadIntent('C:/work/a')).toBe(true);
    expect(migrateLegacyThreadSelection('C:/work/a', 'thread-a', ['thread-a'])).toBe(false);
    expect(selectedThreadFor('C:/work/a')).toBeNull();
  });

  it('migrates the legacy thread id once, then never again', () => {
    expect(migrateLegacyThreadSelection('C:/work/a', 'thread-a', ['thread-a'])).toBe(true);
    expect(selectedThreadFor('C:/work/a')).toBe('thread-a');

    useThreadSelection.getState().selectThread('C:/work/a', null);
    expect(migrateLegacyThreadSelection('C:/work/a', 'thread-a', ['thread-a'])).toBe(false);
    expect(selectedThreadFor('C:/work/a')).toBeNull();
  });

  it('does not consume the migration before the thread list is known', () => {
    expect(migrateLegacyThreadSelection('C:/work/a', 'thread-a', [])).toBe(false);
    expect(migrateLegacyThreadSelection('C:/work/a', 'thread-a', ['thread-a'])).toBe(true);
  });

  it('never adopts a legacy thread from another project', () => {
    expect(migrateLegacyThreadSelection('C:/work/b', 'thread-a', ['thread-b'])).toBe(false);
    expect(selectedThreadFor('C:/work/b')).toBeNull();
  });
});
