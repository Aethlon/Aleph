/**
 * `sandboxRoot()` on the Tauri transport: the exact precedence, trim and
 * empty-string behaviour of `lib/api/files.ts:97-100`, which the transport
 * duplicates because importing the original would be a cycle.
 *
 * Asserted against the REAL stores rather than a mock, because the behaviour
 * under test is precisely "which store wins" - mocking them would assert the
 * mock.
 */
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { useHaruStore } from '../../../store/haruStore';
import { useStore } from '../../../store';
import { createTauriTransport } from '../tauri';

const project = (path: string) => ({
  id: 'p1',
  name: 'p1',
  path,
  added_at: 0,
  last_opened_at: 0,
});

const priorProject = useHaruStore.getState().currentProject;
const priorDir = useStore.getState().currentDir;

beforeEach(() => {
  useHaruStore.setState({ currentProject: null });
  useStore.setState({ currentDir: '' });
});

afterEach(() => {
  useHaruStore.setState({ currentProject: priorProject });
  useStore.setState({ currentDir: priorDir });
});

describe('tauri transport: sandboxRoot', () => {
  it('prefers currentProject.path', async () => {
    useHaruStore.setState({ currentProject: project('C:/project') });
    useStore.setState({ currentDir: 'C:/legacy' });
    await expect(createTauriTransport().sandboxRoot()).resolves.toBe('C:/project');
  });

  it('falls back to currentDir when no project is open', async () => {
    useHaruStore.setState({ currentProject: null });
    useStore.setState({ currentDir: 'C:/legacy' });
    await expect(createTauriTransport().sandboxRoot()).resolves.toBe('C:/legacy');
  });

  it('falls back to currentDir when the project has no path', async () => {
    useHaruStore.setState({ currentProject: project('') });
    useStore.setState({ currentDir: 'C:/legacy' });
    await expect(createTauriTransport().sandboxRoot()).resolves.toBe('C:/legacy');
  });

  it('returns null when nothing is open', async () => {
    await expect(createTauriTransport().sandboxRoot()).resolves.toBeNull();
  });

  it('returns null for a whitespace-only root, matching the original trim()', async () => {
    // `root && root.trim() ? root : null` is the whole rule: a path of spaces
    // is not a sandbox, and passing one through would scope the backend to a
    // directory that does not exist.
    useHaruStore.setState({ currentProject: project('   ') });
    useStore.setState({ currentDir: 'C:/legacy' });
    await expect(createTauriTransport().sandboxRoot()).resolves.toBeNull();
  });

  it('returns null for a whitespace-only currentDir', async () => {
    useStore.setState({ currentDir: '\t\n ' });
    await expect(createTauriTransport().sandboxRoot()).resolves.toBeNull();
  });

  it('does not trim the value it returns, only tests it', async () => {
    // Upstream returns the original string, untrimmed. Preserved deliberately:
    // a root that was stored with a trailing separator must reach
    // `agent_tools::check_scope` byte-identical to what it is today.
    useHaruStore.setState({ currentProject: project(' C:/project/ ') });
    await expect(createTauriTransport().sandboxRoot()).resolves.toBe(' C:/project/ ');
  });
});
