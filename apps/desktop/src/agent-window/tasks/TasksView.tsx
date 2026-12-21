import { useMemo, useState } from 'react';
import { useHaruStore } from '../../store/haruStore';
import SchedulesTab from './SchedulesTab';

/**
 * Automation workspace: lists saved automations and opens any workflow on its
 * interactive node canvas, leaving execution, tooling, and retries to HARU's
 * background agent loop.
 */
export default function TasksView() {
  const projects = useHaruStore((s) => s.projects);
  const projectDir = useMemo(() => {
    const sorted = [...projects].sort((a, b) => b.last_opened_at - a.last_opened_at);
    return sorted[0]?.path ?? null;
  }, [projects]);

  const [canvasOpen, setCanvasOpen] = useState(false);
  const [activeCount, setActiveCount] = useState<number | null>(null);

  const projectName = projectDir
    ? projects.find((p) => p.path === projectDir)?.name ?? projectDir.split(/[/\\]/).pop() ?? projectDir
    : 'No project';

  return (
    <div className="haw-tasks">
      <div className="haw-tasks-head">
        <div className="haw-tasks-head-row">
          <div className="haw-tasks-heading">
            <h1>Automations</h1>
            <p>Recurring and chat-triggered workflows. Aleph runs them in the background.</p>
          </div>
          <div className="haw-tasks-head-actions">
            {activeCount !== null && (
              <span className="haw-tasks-count">{activeCount} active</span>
            )}
            <span className="haw-tasks-scope" title={projectDir ?? ''}>
              {projectName}
            </span>
            <span className="haw-tasks-live" title="Updates live as workflows run">
              <span className="haw-tasks-live-dot" />
              Live
            </span>
          </div>
        </div>
      </div>

      <div className="haw-tasks-body">
        <div
          className="haw-tasks-column"
          style={canvasOpen ? { maxWidth: '100%' } : undefined}
        >
          {!projectDir ? (
            <div className="haw-empty-state">
              <span>No project selected</span>
              <span className="haw-empty-sub">Open or add a project to create background automations.</span>
            </div>
          ) : (
            <SchedulesTab
              key={projectDir}
              projectPath={projectDir}
              onCountChange={setActiveCount}
              onCanvasOpenChange={setCanvasOpen}
            />
          )}
        </div>
      </div>
    </div>
  );
}
