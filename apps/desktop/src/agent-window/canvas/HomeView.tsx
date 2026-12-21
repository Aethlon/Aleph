import { useCallback, useEffect, useRef, useState } from 'react';
import { motion } from 'framer-motion';
import { ArrowRightIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import ComposerShell, { type ComposerSubmitMeta } from '../composer/ComposerShell';
import { XW_EVENTS, emitToAgentWindow } from '../../lib/windowAgent';
import { useHaruStore } from '../../store/haruStore';
import { useStore } from '../../store';
import { harnessStartTask } from '../../lib/api/harness';
import { harnessWorktreeRemove } from '../../lib/api/worktree';
import { providerList } from '../../lib/api/providers';
import { useAgentWindowStore } from '../agentStore';
import { useAgentPrefs } from '../prefs';
import { HARU_COMPOSER_QUOTE_EVENT, type ComposerElementQuoteDetail } from '../../lib/api/componentInspector';
import PixelHaru from './PixelHaru';
import ProjectScopeBar from './ProjectScopeBar';
import { createSessionWorktree } from './worktreeLaunch';
import { resolveDefaultWorkspaceDir } from './defaultWorkspace';
import { invalidateRepoFacts, loadRepoFacts } from './repoFacts';
import { Loader } from '../../packages/motion';
import { clearThreadSelectionForProject } from '../threadSelectionBridge';
import HomeBackdrop from './HomeBackdrop';

/**
 * HomeView - the new-task surface.
 *
 * A short, top-anchored heading over a composer DOCKED to the bottom of the
 * viewport. It used to be a single vertically-centred stack, which stranded the
 * input in the middle of an otherwise empty window with the project chip above
 * it and the scope chip below it - three separate islands and ~500px of void.
 * Submitting starts a fresh harness task and jumps straight into the new
 * conversation.
 */

const EASE_SNAPPY: [number, number, number, number] = [0.16, 1, 0.3, 1];

const SUGGESTIONS = [
  'Explain the architecture',
  'Fix a failing check',
  'Add a focused test',
];

const GENERAL_SUGGESTIONS = [
  'What can you help me with?',
  'Configure a daily automation',
  'Set up a Crew member',
];

export interface HomeViewProps {
  streaming: boolean;
  onStop: () => void;
  focusTick: number;
  /** Canvas supplies one persistent backdrop across Home and New session. */
  showBackdrop?: boolean;
}

export default function HomeView({
  streaming,
  onStop,
  focusTick,
  showBackdrop = true,
}: HomeViewProps) {
  const projects = useHaruStore((s) => s.projects);
  const lastProjectPath = useAgentPrefs((s) => s.lastProjectPath);
  const setLastProjectPath = useAgentPrefs((s) => s.setLastProjectPath);
  const worktreeEnabled = useAgentPrefs((s) => s.worktreeEnabled);
  const setWorktreeEnabled = useAgentPrefs((s) => s.setWorktreeEnabled);

  const setSelectedProjectId = useAgentWindowStore((s) => s.setSelectedProjectId);
  const addPending = useAgentWindowStore((s) => s.addPending);
  const openConversation = useAgentWindowStore((s) => s.openConversation);
  const showSyncNote = useAgentWindowStore((s) => s.showSyncNote);
  const seedComposer = useAgentWindowStore((s) => s.seedComposer);

  const [projectPath, setProjectPath] = useState<string | null>(null);
  const [projectExplicit, setProjectExplicit] = useState(false);
  const [sessionKind, setSessionKind] = useState<'general' | 'code'>('general');

  const [needsProvider, setNeedsProvider] = useState(false);
  const [trusting, setTrusting] = useState(false);
  const [submitPhase, setSubmitPhase] = useState<'idle' | 'worktree' | 'starting'>('idle');
  const [worktreeFailure, setWorktreeFailure] = useState<string | null>(null);
  const [baseBranch, setBaseBranch] = useState<string | null>(null);
  const [sshServerId, setSshServerId] = useState<string | null>(null);
  const submitLock = useRef(false);
  const seed = useAgentWindowStore((s) => s.composerSeed?.threadId === null ? s.composerSeed : null);
  const [quote, setQuote] = useState<{ text: string; nonce: number } | null>(null);

  const selectedProject = projects.find((project) => project.path === projectPath) ?? null;
  const selectedProjectName = selectedProject?.name ?? null;
  const untrusted = selectedProject?.trusted === false;

  const beginNewDraft = useCallback((text: string) => {
    clearThreadSelectionForProject(projectPath);
    seedComposer(text);
  }, [projectPath, seedComposer]);

  const trustWorkspace = useCallback(async () => {
    if (!selectedProject || trusting) return;
    setTrusting(true);
    try {
      await useHaruStore.getState().setProjectTrusted(selectedProject.id, true);
      showSyncNote('Workspace trusted. Crew can start here now.');
    } catch (cause) {
      showSyncNote(`Could not trust this workspace: ${cause instanceof Error ? cause.message : String(cause)}`);
    } finally {
      setTrusting(false);
    }
  }, [selectedProject, showSyncNote, trusting]);

  useEffect(() => {
    const onElementQuote = (event: Event) => {
      const detail = (event as CustomEvent<ComposerElementQuoteDetail>).detail;
      if (!detail?.text.trim()) return;
      setQuote({ text: detail.text, nonce: Date.now() });
    };
    window.addEventListener(HARU_COMPOSER_QUOTE_EVENT, onElementQuote);
    return () => {
      window.removeEventListener(HARU_COMPOSER_QUOTE_EVENT, onElementQuote);
    };
  }, []);
  const setSettingsOpen = useAgentWindowStore((s) => s.setSettingsOpen);

  // The window is the product now, so its first screen has to say why nothing
  // will run. A missing key used to surface only as a failed request after the
  // user had typed a whole task.
  useEffect(() => {
    let alive = true;
    void providerList()
      .then((list) => {
        if (!alive) return;
        const connected = Array.isArray(list) && list.some((p) => p.has_key);
        setNeedsProvider(!connected);
      })
      .catch(() => {
        if (alive) setNeedsProvider(false);
      });
    return () => {
      alive = false;
    };
  }, []);

  // General chat is repo-independent by default: it uses the DB-backed
  // `default` workspace until the person explicitly picks a project. Code
  // tasks still auto-select the most recent project.
  useEffect(() => {
    if (projectExplicit) return;
    if (sessionKind !== 'code' || !projects.length) {
      setProjectPath(null);
      return;
    }
    setProjectPath((current) => {
      if (current && projects.some((p) => p.path === current)) return current;
      if (lastProjectPath && projects.some((p) => p.path === lastProjectPath)) return lastProjectPath;
      return [...projects].sort((a, b) => b.last_opened_at - a.last_opened_at)[0].path;
    });
  }, [projects, lastProjectPath, projectExplicit, sessionKind]);

  // A project header's "+" opens a fresh composer scoped to that project.
  useEffect(() => {
    const onNewInProject = (event: Event) => {
      const detail = (event as CustomEvent<{ dir?: string }>).detail;
      const dir = detail?.dir;
      if (!dir) return;
      setProjectExplicit(true);
      setProjectPath(dir);
      setLastProjectPath(dir);
    };
    window.addEventListener('haru:new-chat-in-project', onNewInProject);
    return () => window.removeEventListener('haru:new-chat-in-project', onNewInProject);
  }, [setLastProjectPath]);

  const handleSubmit = useCallback(async (text: string, meta: ComposerSubmitMeta | undefined) => {
    if (submitLock.current) return;

    let dir = projectPath;
    if (!dir) {
      if (sessionKind !== 'general') {
        showSyncNote('Choose a project to start a Work session.');
        return;
      }
      try {
        dir = await resolveDefaultWorkspaceDir();
      } catch {
        showSyncNote('Could not prepare the default workspace.');
        return;
      }
    }
    if (selectedProject?.trusted === false) {
      showSyncNote('This workspace is untrusted. Trust it once before starting an agent session.');
      return;
    }

    const profile = useStore.getState().profile;
    const threadId =
      typeof crypto !== 'undefined' && 'randomUUID' in crypto
        ? crypto.randomUUID()
        : `thread-${Date.now().toString(36)}`;

    /** Put the prompt back in the home composer when a start attempt stops. */
    const restoreDraft = () => {
      const key = `home:${dir ?? 'none'}`;
      const prefs = useAgentPrefs.getState();
      if (!prefs.drafts[key]) prefs.setDraft(key, text);
      beginNewDraft(text);
    };

    submitLock.current = true;
    setWorktreeFailure(null);
    const isolated = sessionKind === 'code' && worktreeEnabled;
    const executionMode = useAgentPrefs.getState().executionMode;
    const sessionMode = sessionKind === 'general' ? 'general' : executionMode;
    setSubmitPhase(isolated ? 'worktree' : 'starting');

    let worktree: string | undefined;
    let worktreeBranch: string | undefined;

    try {
      // Isolation is decided before the run exists. If git cannot create the
      // worktree we stop here: silently falling back to the project checkout
      // would change where every tool writes without the user choosing it.
      if (isolated) {
        // The scope row's list is cached so it opens instantly. Before creating
        // anything, verify the repository and the chosen base against a fresh
        // read; the worktree command itself still revalidates in git.
        const fresh = await loadRepoFacts(dir, { force: true });
        if (fresh.status !== 'ready') {
          restoreDraft();
          setWorktreeFailure(
            fresh.error
              ? `Git status could not be verified: ${fresh.error}`
              : 'Git status could not be verified, so nothing was started.',
          );
          showSyncNote('Worktree could not be created. Nothing was started.');
          return;
        }
        const freshLocal = fresh.branches.filter((branch) => !branch.isRemote);
        if (freshLocal.length === 0) {
          restoreDraft();
          setWorktreeFailure('This repository has no commits yet, so a worktree cannot start from a branch.');
          showSyncNote('Worktree could not be created. Nothing was started.');
          return;
        }
        if (baseBranch && !freshLocal.some((branch) => branch.name === baseBranch)) {
          restoreDraft();
          setWorktreeFailure(`The base branch "${baseBranch}" no longer exists. Choose a current branch and try again.`);
          showSyncNote('Worktree could not be created. Nothing was started.');
          return;
        }
        const launch = await createSessionWorktree(threadId, dir, true, baseBranch);
        if (launch.status === 'failed') {
          invalidateRepoFacts(dir);
          restoreDraft();
          setWorktreeFailure(launch.message);
          showSyncNote('Worktree could not be created. Nothing was started.');
          return;
        }
        if (launch.status === 'created') {
          worktree = launch.worktree;
          worktreeBranch = launch.branch;
          invalidateRepoFacts(dir);
        }
      }

      setSubmitPhase('starting');
      const placeholderId = `pending-${threadId}`;
      const ts = Date.now();
      addPending({
        sessionId: placeholderId,
        threadId,
        dir,
        mode: sessionMode,
        remoteServerId: sshServerId ?? undefined,
        prompt: text,
        ts,
      });
      openConversation(threadId);

      try {
        const attachments = meta?.attachments?.map((file) => ({
          path: file.path,
          media_type: file.mediaType ?? '',
        }));
        const sessionId = await harnessStartTask({
          dir,
          thread_id: threadId,
          worktree,
          remote_server_id: sshServerId ?? undefined,
          prompt: text,
          mode: sessionMode,
          provider: profile?.aiEditApiProvider || undefined,
          model: profile?.aiModel || undefined,
          thinking_mode: profile?.aiThinkingMode || undefined,
          thinking_level: profile?.aiThinkingLevel || undefined,
          skills: meta?.skills,
          attachments: attachments?.length ? attachments : undefined,
          fresh: true,
          auto_approve_plan: useAgentPrefs.getState().autoApprovePlans || undefined,
        });
        // Replace optimistic placeholder id with the real session id.
        addPending({
          sessionId,
          threadId,
          dir,
          mode: sessionMode,
          worktree,
          worktreeBranch,
          remoteServerId: sshServerId ?? undefined,
          prompt: text,
          ts,
        });
        useAgentWindowStore.getState().dropPending(placeholderId);
        if (!sessionId.startsWith('queued-')) {
          void emitToAgentWindow(XW_EVENTS.sessionStarted, { sessionId, projectId: dir });
        }
      } catch (e) {
        console.error('[haru-agent] start task failed', e);
        useAgentWindowStore.getState().dropPending(placeholderId);
        if (useAgentWindowStore.getState().openConversationId === threadId) {
          useAgentWindowStore.getState().closeConversation();
        }
        if (worktree) {
          // No run was created for the mapping; do not leave an orphan branch.
          void harnessWorktreeRemove(threadId, true)
            .catch(() => {})
            .finally(() => invalidateRepoFacts(dir));
        }
        restoreDraft();
        showSyncNote(`Failed to start: ${String(e)}`);
      }
    } finally {
      submitLock.current = false;
      setSubmitPhase('idle');
    }
  }, [addPending, baseBranch, beginNewDraft, openConversation, projectPath, selectedProject, sessionKind, showSyncNote, sshServerId, worktreeEnabled]);

  const handleChangeProject = useCallback((path: string | null) => {
    setProjectExplicit(true);
    setProjectPath(path);
    if (path) setLastProjectPath(path);
    setBaseBranch(null);
    setWorktreeFailure(null);
    const project = path ? useHaruStore.getState().projects.find((p) => p.path === path) : null;
    setSelectedProjectId(project?.id ?? null);
  }, [setLastProjectPath, setSelectedProjectId]);

  return (
    <div className="haw-home">
      {showBackdrop && <HomeBackdrop />}
      <div className="haw-home-main">
        <motion.div
          initial={{ opacity: 0, y: 6 }}
          animate={{ opacity: 1, y: 0 }}
          transition={{ duration: 0.2, ease: EASE_SNAPPY }}
          className="haw-home-column"
        >
          <div className="haw-home-head">
            <div className="haw-home-mark">
              <PixelHaru size={120} />
            </div>
            <h1 className="haw-home-title">
              {selectedProjectName ? `Start a new session in ${selectedProjectName}` : 'Start a new session'}
            </h1>
            <p className="haw-home-hint">
              {sessionKind === 'general'
                ? 'Ask anything. Aleph uses your memory and Vanta context, and can help configure automations and Crew.'
                : worktreeEnabled
                  ? 'Describe what to build, fix or investigate. Aleph works in a new worktree, so your checkout stays untouched.'
                  : 'Describe what to build, fix or investigate. Aleph works directly in the selected checkout.'}
            </p>
            {needsProvider && (
              <div className="haw-inline-notice haw-provider-notice" role="status">
                <span className="haw-provider-notice-mark" aria-hidden="true">!</span>
                <span className="haw-provider-notice-copy">
                  <strong>Connect a model</strong>
                  <span>Connect a model provider to run tasks. Keys stay in the OS credential store.</span>
                </span>
                <button type="button" className="haw-mini-btn haw-primary" onClick={() => setSettingsOpen(true)}>
                  Open providers
                </button>
              </div>
            )}
            {untrusted && selectedProject && (
              <div className="haw-inline-notice haw-trust-notice" role="status">
                <span>This workspace is untrusted, so agent runs cannot start here.</span>
                <button
                  type="button"
                  className="haw-mini-btn haw-primary"
                  disabled={trusting}
                  onClick={() => void trustWorkspace()}
                >
                  {trusting ? 'Trusting?' : 'Trust workspace'}
                </button>
              </div>
            )}
          </div>


          <div className="haw-home-compose">
            <div className="haw-home-topline">
              <div className="haw-session-kind-toggle" role="group" aria-label="Session type">
                <button
                  type="button"
                  className="haw-session-kind-btn"
                  data-active={sessionKind === 'general' ? 'true' : undefined}
                  aria-pressed={sessionKind === 'general'}
                  onClick={() => setSessionKind('general')}
                >
                  Chat
                </button>
                <button
                  type="button"
                  className="haw-session-kind-btn"
                  data-active={sessionKind === 'code' ? 'true' : undefined}
                  aria-pressed={sessionKind === 'code'}
                  onClick={() => setSessionKind('code')}
                >
                  Work
                </button>
              </div>
            </div>

            <div className="haw-home-suggestions" aria-label="Suggested prompts">
              {(sessionKind === 'general' ? GENERAL_SUGGESTIONS : SUGGESTIONS).map((prompt) => (
                <button
                  key={prompt}
                  type="button"
                  className="haw-suggestion"
                  onClick={() => beginNewDraft(prompt)}
                >
                  <span className="haw-suggestion-label">{prompt}</span>
                  <span className="haw-suggestion-arrow" aria-hidden="true">
                    <PhosphorIcon icon={ArrowRightIcon} size={14} strokeWidth={1.8} color="currentColor" />
                  </span>
                </button>
              ))}
            </div>
            <ComposerShell
              projectRoot={projectPath}
              onSubmit={handleSubmit}
              hideExecutionMode={sessionKind === 'general'}
              placeholder="Ask anything, / for commands, @ for context"
              quote={quote}
              seed={seed}
              streaming={streaming}
              onStop={onStop}
              allowStop={false}
              focusTick={focusTick}
              draftKey={`home:${projectPath ?? 'none'}`}
              onProjectChange={handleChangeProject}
              hideContext
              worktreeEnabled={sessionKind === 'code' && worktreeEnabled}
              onToggleWorktree={() => setWorktreeEnabled(!worktreeEnabled)}
              sendDisabled={submitPhase !== 'idle'}
            />

            <ProjectScopeBar
              projectPath={projectPath}
              onProjectChange={handleChangeProject}
              generalChat={sessionKind === 'general'}
              worktreeEnabled={worktreeEnabled}
              onToggleWorktree={() => setWorktreeEnabled(!worktreeEnabled)}
              baseBranch={baseBranch}
              onBaseBranchChange={setBaseBranch}
              sshServerId={sshServerId}
              onSshServerChange={setSshServerId}
              busy={submitPhase !== 'idle'}
            />

            {submitPhase === 'worktree' && (
              <div className="haw-worktree-status haw-worktree-progress" role="status" aria-live="polite">
                <Loader variant="dots" size={3} />
                <span>Creating an isolated worktree...</span>
              </div>
            )}

            {worktreeFailure && (
              <div className="haw-worktree-status haw-worktree-error" role="alert">
                <div className="haw-worktree-error-copy">
                  <span>Worktree could not be created, so nothing was started.</span>
                  <code className="haw-worktree-error-detail">{worktreeFailure}</code>
                </div>
                <div className="haw-worktree-error-actions">
                  <button
                    type="button"
                    className="haw-mini-btn"
                    onClick={() => setWorktreeFailure(null)}
                  >
                    Dismiss
                  </button>
                  <button
                    type="button"
                    className="haw-mini-btn haw-primary"
                    title="Keep the draft and switch to the project checkout"
                    onClick={() => {
                      setWorktreeEnabled(false);
                      setWorktreeFailure(null);
                    }}
                  >
                    Use current checkout
                  </button>
                </div>
              </div>
            )}

          </div>
        </motion.div>
      </div>
    </div>
  );
}
