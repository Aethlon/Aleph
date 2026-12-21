import { createPortal } from 'react-dom';
import EvoPanel from './EvoPanel';
import { useEvoStore } from './evoStore';
import { useAgentWindowStore } from '../agentStore';

/**
 * Single modal host for EVO. Mounted at the shell level so the notice action,
 * dashboard card, conversation strategy chip and history timeline all open the
 * same panel without duplicating modal state.
 */
export default function EvoPanelHost() {
  const panel = useEvoStore((state) => state.panel);
  const closePanel = useEvoStore((state) => state.closePanel);

  if (!panel) return null;

  return createPortal(
    <EvoPanel
      open
      onClose={closePanel}
      dir={panel.dir ?? undefined}
      botId={panel.botId ?? null}
      threadId={panel.threadId ?? null}
      focus={panel.focus ?? null}
      onOpenThread={(threadId, dir) => {
        closePanel();
        useAgentWindowStore.getState().openConversation(threadId, dir ?? panel.dir ?? undefined);
      }}
    />,
    document.body,
  );
}
