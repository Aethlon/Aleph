import { useEffect, useMemo, useState, type ReactNode } from 'react';
import type { Icon as PhosphorIconComponent } from '@phosphor-icons/react';
import { CaretRightIcon, FolderPlusIcon, MagnifyingGlassIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../PhosphorIcon';
import './home-dashboard.css';

/**
 * The Home surface shared by the standalone agent window and the IDE hub.
 *
 * ADE supplies its live conversation list and opens a thread in place; the IDE
 * supplies recent sessions and opens their project. The frame, project rail,
 * search, grouping and action row are one implementation so the two surfaces
 * cannot drift into separate designs.
 */

export interface HomeDashboardProject {
  id: string;
  name: string;
  path: string;
}

export interface HomeDashboardSession {
  id: string;
  title: string;
  projectPath: string;
  projectName?: string;
  startedAtMs: number;
  running?: boolean;
  active?: boolean;
}

export interface HomeDashboardAction {
  id: string;
  label: string;
  icon: PhosphorIconComponent;
  onClick: () => void;
  title?: string;
}

export interface HomeDashboardProps {
  projects: HomeDashboardProject[];
  selectedProjectPath: string | null;
  /** ADE shows an "All projects" row; the IDE hub does not. */
  allowAllProjects?: boolean;
  onSelectProject: (path: string | null) => void;
  onAddProject: () => void;
  searchPlaceholder: string;
  sessions: HomeDashboardSession[];
  sessionTitle: string;
  sessionsEmpty: { title: string; hint: string };
  onOpenSession?: (threadId: string) => void;
  sessionOpenTitle?: string;
  primaryAction?: HomeDashboardAction;
  actions?: HomeDashboardAction[];
  notice?: ReactNode;
  /**
   * Narrow list only: "Show all" for a project with more than three recent
   * sessions. The ADE passes its full session list (history window); when
   * omitted, Show all simply expands the project's row inline.
   */
  onShowAllSessions?: (projectPath: string) => void;
}

/** Below this width the home surface switches from the desktop grid to the
 *  plain project list. Matches the ADE narrow breakpoint (720px). */
const NARROW_HOME_BREAKPOINT = 720;

function useNarrowHome(): boolean {
  const [narrow, setNarrow] = useState(() =>
    typeof window !== 'undefined' ? window.innerWidth < NARROW_HOME_BREAKPOINT : false,
  );
  useEffect(() => {
    const onResize = () => setNarrow(window.innerWidth < NARROW_HOME_BREAKPOINT);
    window.addEventListener('resize', onResize);
    return () => window.removeEventListener('resize', onResize);
  }, []);
  return narrow;
}

const MAX_VISIBLE_PER_GROUP = 20;

function projectTone(projects: HomeDashboardProject[], path: string): number {
  const index = Math.max(0, projects.findIndex((project) => project.path === path));
  return (index % 8) + 1;
}

function projectInitial(name: string): string {
  return (Array.from(name.trim())[0] ?? '?').toUpperCase();
}

function projectNameFor(
  projects: HomeDashboardProject[],
  path: string,
): string {
  return (
    projects.find((project) => project.path === path)?.name ??
    path.split(/[\\/]/).filter(Boolean).pop() ??
    'Project'
  );
}

function SessionGroup({
  label,
  sessions,
  projects,
  showProject,
  onOpenSession,
  sessionOpenTitle,
}: {
  label: string;
  sessions: HomeDashboardSession[];
  projects: HomeDashboardProject[];
  showProject: boolean;
  onOpenSession?: (threadId: string) => void;
  sessionOpenTitle?: string;
}) {
  if (sessions.length === 0) return null;
  return (
    <div className="haru-home-session-group">
      <div className="haru-home-session-group-label">{label}</div>
      {sessions.map((session) => {
        const name = session.projectName ?? projectNameFor(projects, session.projectPath);
        return (
          <button
            key={session.id}
            type="button"
            className={`haru-home-session${session.active ? ' is-active' : ''}`}
            onClick={() => onOpenSession?.(session.id)}
            disabled={!onOpenSession}
            title={sessionOpenTitle}
          >
            <span
              className="haru-home-project-avatar"
              data-tone={projectTone(projects, session.projectPath)}
              aria-hidden="true"
            >
              {projectInitial(name)}
            </span>
            <span className="haru-home-session-body">
              <span className="haru-home-session-title">{session.title || 'Untitled session'}</span>
              {showProject && <span className="haru-home-session-project">{name}</span>}
            </span>
            {session.running && <span className="haru-home-session-live" aria-label="Running" />}
          </button>
        );
      })}
    </div>
  );
}

export default function HomeDashboard({
  projects,
  selectedProjectPath,
  allowAllProjects = true,
  onSelectProject,
  onAddProject,
  searchPlaceholder,
  sessions,
  sessionTitle,
  sessionsEmpty,
  onOpenSession,
  sessionOpenTitle,
  primaryAction,
  actions = [],
  notice,
  onShowAllSessions,
}: HomeDashboardProps) {
  const narrow = useNarrowHome();
  const [query, setQuery] = useState('');
  const [showAll, setShowAll] = useState(false);
  // Narrow list expansion: `undefined` means "not chosen yet" and falls back
  // to the selected project; null means every row is collapsed.
  const [expandedProject, setExpandedProject] = useState<string | null | undefined>(undefined);
  const [showAllProject, setShowAllProject] = useState<string | null>(null);

  const normalizedQuery = query.trim().toLowerCase();
  const searchedSessions = useMemo(
    () =>
      sessions
        .filter((session) => {
          if (!normalizedQuery) return true;
          const project = session.projectName ?? projectNameFor(projects, session.projectPath);
          return (
            session.title.toLowerCase().includes(normalizedQuery) ||
            project.toLowerCase().includes(normalizedQuery)
          );
        })
        .sort((a, b) => b.startedAtMs - a.startedAtMs)
        .filter((session, index, all) => all.findIndex((other) => other.id === session.id) === index),
    [normalizedQuery, projects, sessions],
  );
  const filteredSessions = useMemo(
    () =>
      searchedSessions.filter(
        (session) => !selectedProjectPath || session.projectPath === selectedProjectPath,
      ),
    [searchedSessions, selectedProjectPath],
  );

  // Narrow list rows: one per project (plus any project a searched session
  // belongs to that is not in the project list), each with its sessions
  // recent-first. The "All projects" filter chrome does not exist here.
  const listRows = useMemo(() => {
    const byPath = new Map<string, HomeDashboardSession[]>();
    for (const session of searchedSessions) {
      const list = byPath.get(session.projectPath);
      if (list) list.push(session);
      else byPath.set(session.projectPath, [session]);
    }
    const rows = projects.map((project) => ({
      path: project.path,
      name: project.name,
      sessions: byPath.get(project.path) ?? [],
    }));
    for (const [path, list] of byPath) {
      if (!rows.some((row) => row.path === path)) {
        rows.push({ path, name: projectNameFor(projects, path), sessions: list });
      }
    }
    if (!normalizedQuery) return rows;
    return rows.filter(
      (row) =>
        row.name.toLowerCase().includes(normalizedQuery) || row.sessions.length > 0,
    );
  }, [normalizedQuery, projects, searchedSessions]);
  const expandedListPath =
    expandedProject !== undefined
      ? expandedProject
      : selectedProjectPath && listRows.some((row) => row.path === selectedProjectPath)
        ? selectedProjectPath
        : null;

  const todayStart = new Date();
  todayStart.setHours(0, 0, 0, 0);
  const today = filteredSessions.filter((session) => session.startedAtMs >= todayStart.getTime());
  const older = filteredSessions.filter((session) => session.startedAtMs < todayStart.getTime());
  const visibleToday = showAll ? today : today.slice(0, MAX_VISIBLE_PER_GROUP);
  const visibleOlder = showAll ? older : older.slice(0, MAX_VISIBLE_PER_GROUP);

  return (
    <div className="haru-home-dashboard">
      <div className="haru-home-inner">
        <label className="haru-home-search">
          <PhosphorIcon
            icon={MagnifyingGlassIcon}
            size={16}
            strokeWidth={1.7}
            color="currentColor"
          />
          <input
            type="search"
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder={searchPlaceholder}
            aria-label="Search projects and sessions"
          />
        </label>

        {notice}

        {narrow ? (
          <div className="haru-home-list-wrap">
            <div className="haru-home-list-head">
              <span>Projects</span>
              <span className="haru-home-list-head-actions">
                {primaryAction && (
                  <button type="button" className="haru-home-primary" onClick={primaryAction.onClick}>
                    <PhosphorIcon icon={primaryAction.icon} size={14} strokeWidth={1.8} color="currentColor" />
                    <span>{primaryAction.label}</span>
                  </button>
                )}
                <button
                  type="button"
                  className="haru-home-icon-btn"
                  onClick={onAddProject}
                  title="Add project folder"
                  aria-label="Add project folder"
                >
                  <PhosphorIcon icon={FolderPlusIcon} size={15} strokeWidth={1.5} color="currentColor" />
                </button>
              </span>
            </div>
            <div className="haru-home-list haru-home-session-scroll" role="group" aria-label="Project list" tabIndex={0}>
              {listRows.map((row) => {
                const expanded = normalizedQuery
                  ? row.sessions.length > 0
                  : row.path === expandedListPath;
                const showAllInline = showAllProject === row.path;
                const visibleSessions = showAllInline ? row.sessions : row.sessions.slice(0, 3);
                return (
                  <div key={row.path} className="haru-home-list-project">
                    <button
                      type="button"
                      className="haru-home-list-row"
                      aria-expanded={expanded}
                      onClick={() =>
                        setExpandedProject(expanded ? null : row.path)
                      }
                      title={row.path}
                    >
                      <span
                        className="haru-home-project-avatar"
                        data-tone={projectTone(projects, row.path)}
                        aria-hidden="true"
                      >
                        {projectInitial(row.name)}
                      </span>
                      <span className="haru-home-project-name">{row.name}</span>
                      <span
                        className={`haru-home-list-chev${expanded ? ' is-expanded' : ''}`}
                        aria-hidden="true"
                      >
                        <PhosphorIcon icon={CaretRightIcon} size={14} strokeWidth={1.9} color="currentColor" />
                      </span>
                    </button>
                    {expanded && (
                      <div className="haru-home-list-sessions">
                        {visibleSessions.map((session) => (
                          <button
                            key={session.id}
                            type="button"
                            className={`haru-home-session haru-home-list-session${session.active ? ' is-active' : ''}`}
                            onClick={() => onOpenSession?.(session.id)}
                            disabled={!onOpenSession}
                            title={sessionOpenTitle}
                          >
                            <span className="haru-home-session-title">
                              {session.title || 'Untitled session'}
                            </span>
                            {session.running && (
                              <span className="haru-home-session-live" aria-label="Running" />
                            )}
                          </button>
                        ))}
                        {row.sessions.length === 0 && (
                          <div className="haru-home-list-empty">No sessions yet</div>
                        )}
                        {row.sessions.length > 3 && (
                          <button
                            type="button"
                            className="haru-home-showall haru-home-list-showall"
                            onClick={() => {
                              if (onShowAllSessions) onShowAllSessions(row.path);
                              else setShowAllProject(showAllInline ? null : row.path);
                            }}
                          >
                            {showAllInline && !onShowAllSessions ? 'Show less' : 'Show all'}
                          </button>
                        )}
                      </div>
                    )}
                  </div>
                );
              })}
              {listRows.length === 0 && (
                <div className="haru-home-projects-empty">
                  No projects yet. Add a folder to start a session.
                </div>
              )}
              {searchedSessions.length === 0 && (
                <div className="haru-home-sessions-empty">
                  <span>{sessionsEmpty.title}</span>
                  <span className="haru-home-sessions-empty-hint">{sessionsEmpty.hint}</span>
                </div>
              )}
            </div>
          </div>
        ) : (
        <div className="haru-home-grid">
          <aside className="haru-home-projects" aria-label="Projects">
            <div className="haru-home-section-head">
              <span>Projects</span>
              <button
                type="button"
                className="haru-home-icon-btn"
                onClick={onAddProject}
                title="Add project folder"
                aria-label="Add project folder"
              >
                <PhosphorIcon icon={FolderPlusIcon} size={15} strokeWidth={1.5} color="currentColor" />
              </button>
            </div>
            <div className="haru-home-project-scroll" role="group" aria-label="Project list" tabIndex={0}>
              {allowAllProjects && (
                <button
                  type="button"
                  className={`haru-home-project${!selectedProjectPath ? ' is-selected' : ''}`}
                  onClick={() => onSelectProject(null)}
                >
                  <span className="haru-home-project-avatar is-all" aria-hidden="true">All</span>
                  <span className="haru-home-project-name">All projects</span>
                </button>
              )}
              {projects.map((project) => (
                <button
                  key={project.id}
                  type="button"
                  className={`haru-home-project${project.path === selectedProjectPath ? ' is-selected' : ''}`}
                  onClick={() => onSelectProject(project.path)}
                  title={project.path}
                >
                  <span
                    className="haru-home-project-avatar"
                    data-tone={projectTone(projects, project.path)}
                    aria-hidden="true"
                  >
                    {projectInitial(project.name)}
                  </span>
                  <span className="haru-home-project-name">{project.name}</span>
                </button>
              ))}
              {projects.length === 0 && (
                <div className="haru-home-projects-empty">
                  No projects yet. Add a folder to start a session.
                </div>
              )}
            </div>
          </aside>

          <section className="haru-home-main" aria-label={sessionTitle}>
            <div className="haru-home-main-head">
              <h2>{sessionTitle}</h2>
              {primaryAction && (
                <button type="button" className="haru-home-primary" onClick={primaryAction.onClick}>
                  <PhosphorIcon icon={primaryAction.icon} size={14} strokeWidth={1.8} color="currentColor" />
                  <span>{primaryAction.label}</span>
                </button>
              )}
            </div>
            <div className="haru-home-session-scroll" role="group" aria-label="Session list" tabIndex={0}>
              <SessionGroup
                label="Today"
                sessions={visibleToday}
                projects={projects}
                showProject={!selectedProjectPath}
                onOpenSession={onOpenSession}
                sessionOpenTitle={sessionOpenTitle}
              />
              <SessionGroup
                label="Older"
                sessions={visibleOlder}
                projects={projects}
                showProject={!selectedProjectPath}
                onOpenSession={onOpenSession}
                sessionOpenTitle={sessionOpenTitle}
              />
              {filteredSessions.length === 0 && (
                <div className="haru-home-sessions-empty">
                  <span>{sessionsEmpty.title}</span>
                  <span className="haru-home-sessions-empty-hint">{sessionsEmpty.hint}</span>
                </div>
              )}
              {today.length + older.length > MAX_VISIBLE_PER_GROUP * 2 && (
                <button type="button" className="haru-home-showall" onClick={() => setShowAll((value) => !value)}>
                  {showAll ? 'Show less' : 'Show all sessions'}
                </button>
              )}
            </div>
          </section>
        </div>
        )}

        {actions.length > 0 && (
          <nav className="haru-home-links" aria-label="Resources">
            {actions.map((action) => (
              <button key={action.id} type="button" onClick={action.onClick} title={action.title}>
                <PhosphorIcon icon={action.icon} size={15} strokeWidth={1.6} color="currentColor" />
                <span>{action.label}</span>
              </button>
            ))}
          </nav>
        )}
      </div>
    </div>
  );
}
