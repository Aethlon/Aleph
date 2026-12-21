import { useEffect, useState } from 'react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { BotAvatar } from '../../components/BotAvatar';
import ComposerShell from '../composer/ComposerShell';
import { botList, botRun, type BotProfile } from '../../lib/api/bots';
import { refreshConversations } from '../conversations/useConversations';
import { useAgentWindowStore } from '../agentStore';
import {
  DesktopIcon as ComputerIcon,
  FolderIcon,
  GlobeIcon,
} from '@phosphor-icons/react';

function baseName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}

/**
 * First conversation with a crew member that has no thread yet. Sending the
 * first message starts the crew run; once it returns, the durable thread opens
 * in the normal conversation view.
 */
export default function CrewChatView({ botId }: { botId: string | null }) {
  const [bot, setBot] = useState<BotProfile | null>(null);
  const [loading, setLoading] = useState(true);
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const focusTick = useAgentWindowStore((s) => s.composerFocusTick);
  const sessions = useAgentWindowStore((s) => s.sessions);

  useEffect(() => {
    let alive = true;
    setLoading(true);
    Promise.resolve()
      .then(() => botList())
      .then((list) => {
        if (!alive) return;
        const bots = Array.isArray(list) ? list : [];
        setBot((botId ? bots.find((row) => row.id === botId) : bots[0]) ?? null);
      })
      .catch(() => {
        if (alive) setBot(null);
      })
      .finally(() => {
        if (alive) setLoading(false);
      });
    return () => {
      alive = false;
    };
  }, [botId]);

  // If the crew already owns a thread that is loaded, open the real
  // conversation (with its history) instead of an empty crew chat. Watching
  // `sessions` covers the case where the list arrives after the bot profile.
  useEffect(() => {
    if (!bot?.thread_id) return;
    const hasThread = sessions.some(
      (session) => (session.thread_id || session.session_id) === bot.thread_id,
    );
    if (hasThread) useAgentWindowStore.getState().openConversation(bot.thread_id, bot.dir);
  }, [bot, sessions]);

  const submit = async (text: string) => {
    const task = text.trim();
    if (!bot || !task || sending) return;
    setSending(true);
    setError(null);
    try {
      const result = await botRun(bot.id, task);
      await refreshConversations();
      useAgentWindowStore.getState().openConversation(result.thread_id, bot.dir);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setSending(false);
    }
  };

  if (loading) {
    return (
      <div className="haw-crew-chat" role="status">
        <span className="haw-crew-chat-empty">Opening crew chat…</span>
      </div>
    );
  }

  if (!bot) {
    return (
      <div className="haw-crew-chat" role="alert">
        <span className="haw-crew-chat-empty">This crew member is no longer available.</span>
      </div>
    );
  }

  return (
    <div className="haw-crew-chat">
      <div className="haw-crew-chat-scroll">
        <div className="haw-captain-header">
          <div className="haw-captain-avatar">
            <BotAvatar id={bot.id} avatar={bot.avatar} size={64} />
          </div>
          <h2 className="haw-captain-name">{bot.name}</h2>
          <div className="haw-captain-meta">
            <span className="haw-captain-meta-item">
              <PhosphorIcon icon={FolderIcon} size={14} strokeWidth={1.7} color="currentColor" />
              {baseName(bot.dir)}
            </span>
            <span className="haw-captain-meta-item">
              <PhosphorIcon icon={ComputerIcon} size={14} strokeWidth={1.7} color="currentColor" />
              This computer
              <i className="haw-captain-dot" aria-hidden="true" />
            </span>
            <span className="haw-captain-meta-item">
              <PhosphorIcon icon={GlobeIcon} size={14} strokeWidth={1.7} color="currentColor" />
              Only you
            </span>
          </div>
          <p className="haw-crew-chat-persona">{bot.persona || 'Start a conversation with this crew member.'}</p>
        </div>
      </div>
      <div className="haw-crew-chat-composer">
        <div className="haw-conv-composer-inner">
          {error && (
            <div className="haw-run-reconcile" role="alert">
              <span>{error}</span>
            </div>
          )}
          <ComposerShell
            projectRoot={bot.dir}
            onSubmit={submit}
            placeholder={`Message ${bot.name}`}
            streaming={false}
            sendDisabled={sending}
            focusTick={focusTick}
            draftKey={`crew:${bot.id}`}
            hideContext
            hideExecutionMode
          />
          <div className="haw-captain-composer-meta">
            <span className="haw-captain-composer-model">{bot.model || 'Default model'}</span>
            <span className="haw-captain-composer-machine">This computer</span>
          </div>
        </div>
      </div>
    </div>
  );
}
