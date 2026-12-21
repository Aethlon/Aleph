import { memo, useCallback, useEffect, useState } from 'react';
import {
  ChatCircleDotsIcon,
  FolderPlusIcon,
  GearIcon as Settings02Icon,
} from '@phosphor-icons/react';
import WindowControls from './WindowControls';
import WindowSwitch from './WindowSwitch';
import HomeDashboard, { type HomeDashboardSession } from './home/HomeDashboard';
import { useHaruStore } from '../store/haruStore';
import { harnessListSessions, type HarnessSession } from '../lib/api/harness';
import { openAgentWindow } from '../lib/windowAgent';

interface ProjectSelectorProps {
  onSelectDirectory: () => Promise<void>;
  onOpenSettings?: () => void;
}

/**
 * The IDE hub. It intentionally renders the same HomeDashboard as the agent
 * window, with IDE-specific verbs: selecting a project opens the workspace, and
 * a recent session opens the project it belongs to. The project/session source
 * and the actions differ; the frame does not.
 */
function ProjectSelector({ onSelectDirectory, onOpenSettings }: ProjectSelectorProps) {
  const projects = useHaruStore((s) => s.projects);
  const selectProject = useHaruStore((s) => s.selectProject);
  const addProject = useHaruStore((s) => s.addProject);
  const loadProjects = useHaruStore((s) => s.loadProjects);

  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [sessions, setSessions] = useState<HomeDashboardSession[]>([]);

  useEffect(() => {
    loadProjects();
  }, [loadProjects]);

  useEffect(() => {
    let alive = true;
    void harnessListSessions()
      .then((rows: HarnessSession[]) => {
        if (!alive) return;
        const byThread = new Map<string, HarnessSession[]>();
        for (const row of rows) {
          const key = row.thread_id || row.session_id;
          const list = byThread.get(key);
          if (list) list.push(row);
          else byThread.set(key, [row]);
        }
        const next: HomeDashboardSession[] = [];
        for (const [threadId, list] of byThread) {
          list.sort((a, b) => a.started_at_ms - b.started_at_ms);
          const first = list[0];
          const latest = list[list.length - 1];
          next.push({
            id: threadId,
            title: (first.prompt || first.current_stage || threadId).trim(),
            projectPath: latest.dir,
            startedAtMs: first.started_at_ms,
            running: list.some((row) => row.status === 'running' || row.status === 'queued'),
          });
        }
        setSessions(next);
      })
      .catch(() => {
        /* the hub still works without a recent-session list */
      });
    return () => {
      alive = false;
    };
  }, []);

  const handleBrowse = useCallback(async () => {
    if (onSelectDirectory) {
      await onSelectDirectory();
      return;
    }
    setLoading(true);
    setError(null);
    try {
      const selected = await import('@tauri-apps/plugin-dialog').then(({ open }) =>
        open({
          directory: true,
          multiple: false,
          title: 'Select a project directory',
        })
      );
      if (selected) {
        const existing = projects.find((p) => p.path === selected);
        const project = existing || (await addProject(selected as string));
        await selectProject(project);
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, [addProject, onSelectDirectory, projects, selectProject]);

  const handleOpenProject = useCallback(
    (path: string | null) => {
      if (!path) return;
      const project = projects.find((p) => p.path === path);
      if (project) void selectProject(project);
    },
    [projects, selectProject],
  );

  const handleOpenSession = useCallback(
    (threadId: string) => {
      const session = sessions.find((item) => item.id === threadId);
      if (session) handleOpenProject(session.projectPath);
    },
    [handleOpenProject, sessions],
  );

  return (
    <div className="haru-selector">
      <div className="haru-dashboard-frame">
        <header className="haru-dashboard-chrome" data-tauri-drag-region>
          <div style={{ flex: 1 }} data-tauri-drag-region />
          <div className="haru-no-drag haru-dashboard-window-actions">
            <WindowSwitch current="ide" />
            <WindowControls />
          </div>
        </header>

        <main className="haru-dashboard">
          {error && <div className="haru-dashboard-error">{error}</div>}
          <HomeDashboard
            projects={projects.map((project) => ({
              id: project.id,
              name: project.name,
              path: project.path,
            }))}
            selectedProjectPath={null}
            allowAllProjects={false}
            onSelectProject={handleOpenProject}
            onAddProject={() => void handleBrowse()}
            searchPlaceholder="Search projects and sessions"
            sessions={sessions}
            sessionTitle="Recent sessions"
            sessionsEmpty={{
              title: 'No recent sessions',
              hint: 'Pick a project above to open it in the IDE, or start one in the agent window.',
            }}
            onOpenSession={handleOpenSession}
            sessionOpenTitle="Open this session's project"
            primaryAction={{
              id: 'open-folder',
              label: loading ? 'Opening…' : 'Open folder',
              icon: FolderPlusIcon,
              onClick: () => void handleBrowse(),
            }}
            actions={[
              ...(onOpenSettings
                ? [{
                    id: 'settings',
                    label: 'Settings',
                    icon: Settings02Icon,
                    onClick: onOpenSettings,
                  }]
                : []),
              {
                id: 'agent-window',
                label: 'Agent window',
                icon: ChatCircleDotsIcon,
                onClick: () => void openAgentWindow(),
                title: 'Open the standalone agent window',
              },
            ]}
          />
        </main>
      </div>
    </div>
  );
}

export default memo(ProjectSelector);
