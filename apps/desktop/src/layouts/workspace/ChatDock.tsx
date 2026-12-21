import { AnimatePresence, motion } from 'framer-motion';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import {
  FileIcon,
  HardDrivesIcon,
  XIcon as Cancel01Icon,
} from '@phosphor-icons/react';
import FilePanel from '../../agent-window/right/FilePanel';
import SftpBrowser from '../../components/sftp/SftpBrowser';
import { DockPanel, type DockTab } from '../../packages/workbench';
import './chat-dock.css';

export type ChatDockSurface = 'files' | 'sftp';

const TABS: { id: ChatDockSurface; label: string; icon: typeof FileIcon }[] = [
  { id: 'files', label: 'Files', icon: FileIcon },
  { id: 'sftp', label: 'Server files', icon: HardDrivesIcon },
];

/**
 * The chat side's workspace dock. It is the shared `DockPanel`/`DockTabs`
 * (roving tab stop, arrow keys, overflow) over the two real surfaces: Files and
 * Server files. Both are the components the ADE uses, and the file preview
 * hands a file to the IDE editor through `onOpenInIde`.
 */
export default function ChatDock({
  open,
  active,
  onActiveChange,
  onClose,
  projectDir,
  onOpenInIde,
}: {
  open: boolean;
  active: ChatDockSurface;
  onActiveChange: (surface: ChatDockSurface) => void;
  onClose: () => void;
  /** Project root, so the dock also lists project-scoped saved servers. */
  projectDir?: string | null;
  /** Open the previewed file in the IDE editor. */
  onOpenInIde?: (path: string) => void;
}) {
  const tabs: DockTab[] = TABS.map((tab) => ({
    id: tab.id,
    label: tab.label,
    icon: (
      <PhosphorIcon
        icon={tab.icon}
        size={13}
        strokeWidth={1.7}
        color="currentColor"
        filled={active === tab.id}
      />
    ),
  }));

  return (
    <AnimatePresence initial={false}>
      {open && (
        <motion.div
          className="haru-chat-dock"
          initial={{ opacity: 0, y: 10 }}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0, y: 8 }}
          transition={{ duration: 0.2, ease: [0.16, 1, 0.3, 1] }}
        >
          <DockPanel
            id="haru-chat-dock"
            className="haru-chat-dock-panel"
            ariaLabel="Workspace dock"
            side="bottom"
            tabs={tabs}
            activeId={active}
            onActivate={(id) => onActiveChange(id as ChatDockSurface)}
            headerActions={
              <button
                type="button"
                className="haru-chat-dock-close"
                onClick={onClose}
                aria-label="Close workspace dock"
                title="Close workspace dock"
              >
                <PhosphorIcon icon={Cancel01Icon} size={13} strokeWidth={1.9} color="currentColor" />
              </button>
            }
          >
            {active === 'files' ? (
              projectDir ? (
                <FilePanel root={projectDir} onOpenInIde={onOpenInIde} />
              ) : (
                <div className="haru-chat-dock-empty">
                  <PhosphorIcon icon={FileIcon} size={22} strokeWidth={1.5} color="currentColor" />
                  <strong>Open a project to browse files</strong>
                  <span>Pick a project first, then this panel can search and preview it.</span>
                </div>
              )
            ) : (
              <SftpBrowser variant="dock" projectDir={projectDir} />
            )}
          </DockPanel>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
