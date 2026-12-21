import { useState, type KeyboardEvent as ReactKeyboardEvent } from 'react';
import {
  ArrowClockwiseIcon,
  ArrowLeftIcon,
  CaretDownIcon,
  CheckCircleIcon,
  DotsThreeIcon,
  FolderSimpleIcon,
  GitBranchIcon,
  InfoIcon,
  RobotIcon,
  ShieldCheckIcon,
  XCircleIcon,
} from '@phosphor-icons/react';
import { BotAvatar } from '../../components/BotAvatar';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import ProgressDots from '../../components/agentic/ProgressDots';
import type { CrewRoomChange, CrewRoomDetail, CrewRoomMember, CrewRoomTask } from '../../lib/api/crewRooms';
import type { BotProfile } from '../../lib/api/bots';
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from '../ui/primitives/DropdownMenu';
import { StatusBadge } from './RoomBadge';
import MemberPanel from './MemberPanel';
import {
  ActivityPanel,
  AgentsPanel,
  ArtifactsPanel,
  ChangesPanel,
  ConversationPanel,
  OverviewPanel,
  TasksPanel,
  VerificationPanel,
} from './RoomPanels';
import {
  availableMembers,
  clampProgress,
  directRoomMember,
  formatLabel,
  hasPendingReply,
  isConversationEvent,
  isRoomTerminal,
  memberCountLabel,
  memberDisplayName,
  memberIsUnavailable,
  ROOM_MORE_TAB_IDS,
  ROOM_PRIMARY_TAB_IDS,
  ROOM_TABS,
  roomDisplayName,
  roomStatusLabel,
  roomStatusTone,
  type RoomTabId,
} from './roomModel';

export interface RoomDetailProps {
  compact?: boolean;
  /** Rendered inside the ADE canvas (room picked in the rail). */
  embedded?: boolean;
  detail: CrewRoomDetail;
  botsById?: Map<string, BotProfile>;
  activeTab: RoomTabId;
  onTabChange: (tab: RoomTabId) => void;
  busyAction: string | null;
  onDelegate: () => void;
  onComplete: () => void;
  onCancel: () => void;
  onRefresh: () => void;
  onDetail: (next: CrewRoomDetail) => void;
  onTaskSaved: (task: CrewRoomTask) => void;
  onChanges: (roomId: string, changes: CrewRoomChange[]) => void;
  onOpenArtifacts: () => void;
  /** Start a fresh chat: a new direct chat for a DM, else the create-room flow. */
  onStartNewChat?: (member: CrewRoomMember | null) => void | Promise<void>;
}

export default function RoomDetail({
  compact,
  embedded,
  detail,
  botsById,
  activeTab,
  onTabChange,
  busyAction,
  onDelegate,
  onComplete,
  onCancel,
  onRefresh,
  onDetail,
  onTaskSaved,
  onChanges,
  onOpenArtifacts,
  onStartNewChat,
}: RoomDetailProps) {
  const { room } = detail;
  const [selectedMemberId, setSelectedMemberId] = useState<string | null>(null);
  const selectedMember = selectedMemberId
    ? detail.members.find((member) => member.bot_id === selectedMemberId) ?? null
    : null;
  const openMember = (member: CrewRoomMember) => setSelectedMemberId(member.bot_id);
  const tone = roomStatusTone(room.status);
  const resumable = tone === 'completed' || tone === 'failed' || tone === 'cancelled';
  const terminal = isRoomTerminal(room.status);
  const pct = clampProgress(room.progress);
  const leadMember = room.lead_bot_id ? detail.members.find((member) => member.bot_id === room.lead_bot_id) : undefined;
  const leadName = leadMember ? memberDisplayName(leadMember) : room.lead_bot_id || 'Unassigned';
  const busy = busyAction !== null;
  const displayName = roomDisplayName(room, detail.members);
  const dmMember = directRoomMember(detail);
  const identity = dmMember ?? leadMember ?? availableMembers(detail.members)[0] ?? detail.members[0] ?? null;
  const groupMembers = detail.members
    .filter((member) => member.bot_id.trim().toLowerCase() !== 'user' && !memberIsUnavailable(member))
    .slice(0, 4);
  const showGroupStack = !dmMember && groupMembers.length > 1;
  const pendingReply = hasPendingReply(detail);
  const chatSubtitle = dmMember
    ? [
        formatLabel(dmMember.role || 'member'),
        memberIsUnavailable(dmMember) ? 'unavailable' : dmMember.status || 'idle',
      ].join(' · ')
    : [roomStatusLabel(room.status || 'unknown'), memberCountLabel(detail.members)].join(' · ');

  const counts: Record<RoomTabId, number | undefined> = {
    overview: undefined,
    conversation: detail.events.filter((event) => isConversationEvent(event.kind)).length,
    agents: detail.members.length,
    tasks: detail.tasks.length,
    changes: detail.changes.length,
    verification: detail.verifications.length,
    activity: detail.events.length,
    artifacts: detail.artifacts.length,
  };

  const primaryTabs = ROOM_TABS.filter((tab) => ROOM_PRIMARY_TAB_IDS.includes(tab.id));
  const moreTabs = ROOM_TABS.filter((tab) => ROOM_MORE_TAB_IDS.includes(tab.id));
  const activeMoreTab = moreTabs.find((tab) => tab.id === activeTab);
  const tabOrder = activeMoreTab ? [...primaryTabs, activeMoreTab] : primaryTabs;

  const renderTab = (tab: { id: RoomTabId; label: string }) => {
    const selected = activeTab === tab.id;
    const count = counts[tab.id];
    return (
      <button
        key={tab.id}
        type="button"
        role="tab"
        id={`haru-room-tab-${tab.id}`}
        aria-selected={selected}
        aria-controls={`haru-room-panel-${tab.id}`}
        tabIndex={selected ? 0 : -1}
        className={`haru-room-tab${selected ? ' is-active' : ''}`}
        onClick={() => onTabChange(tab.id)}
      >
        {tab.label}
        {typeof count === 'number' && count > 0 ? (
          <span className="haru-room-tab-count" aria-hidden="true">
            {count}
          </span>
        ) : null}
      </button>
    );
  };

  const handleTabKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!['ArrowRight', 'ArrowLeft', 'Home', 'End'].includes(event.key)) return;
    const current = tabOrder.findIndex((tab) => tab.id === activeTab);
    const index = current < 0 ? 0 : current;
    let next = index;
    if (event.key === 'ArrowRight') next = (index + 1) % tabOrder.length;
    else if (event.key === 'ArrowLeft') next = (index - 1 + tabOrder.length) % tabOrder.length;
    else if (event.key === 'Home') next = 0;
    else next = tabOrder.length - 1;
    event.preventDefault();
    const tab = tabOrder[next];
    onTabChange(tab.id);
    requestAnimationFrame(() => document.getElementById(`haru-room-tab-${tab.id}`)?.focus());
  };

  return (
    <div className="haru-room-detail">
      {compact ? (
        <header className="haru-room-chat-header">
          <div className="haru-room-chat-identity">
            {showGroupStack ? (
              <span
                className="haru-room-avatar-stack"
                title={groupMembers.map(memberDisplayName).join(', ')}
                aria-label={`Agents: ${groupMembers.map(memberDisplayName).join(', ')}`}
              >
                {groupMembers.slice(0, 3).map((member) => (
                  <span key={member.bot_id} className="haru-room-avatar-stack-item">
                    <BotAvatar
                      id={member.bot_id}
                      avatar={botsById?.get(member.bot_id)?.avatar}
                      size={22}
                      running={pendingReply}
                    />
                  </span>
                ))}
              </span>
            ) : identity ? (
              <button
                type="button"
                className="haru-room-identity-btn"
                aria-label={`Open ${memberDisplayName(identity)} details`}
                title={`Open ${memberDisplayName(identity)} details`}
                onClick={() => openMember(identity)}
              >
                <BotAvatar id={identity.bot_id} size={26} running={pendingReply} />
              </button>
            ) : (
              <BotAvatar id={room.lead_bot_id ?? room.id} size={26} running={pendingReply} />
            )}
            <div className="haru-room-chat-name">
              <h2 className="haru-room-title" title={displayName}>
                {displayName}
              </h2>
              <span className="haru-room-chat-sub">{chatSubtitle}</span>
            </div>
            {pendingReply ? <ProgressDots size={3} gap={2} /> : null}
          </div>
          <button
            type="button"
            className="haru-room-icon-btn"
            aria-label="Room details"
            title="Room details"
            onClick={() => onTabChange('overview')}
          >
            <PhosphorIcon icon={InfoIcon} size={16} strokeWidth={1.7} color="currentColor" />
          </button>
        </header>
      ) : (
        <>
          <header className="haru-room-header">
            <div className="haru-room-detail-title-row">
              {embedded ? (
                <button
                  type="button"
                  className="haru-room-icon-btn haru-room-back"
                  aria-label="Back to chat"
                  title="Back to chat"
                  onClick={() => onTabChange('conversation')}
                >
                  <PhosphorIcon icon={ArrowLeftIcon} size={15} strokeWidth={1.8} color="currentColor" />
                </button>
              ) : null}
              {showGroupStack ? (
                <span
                  className="haru-room-avatar-stack haru-room-avatar-stack--lg"
                  title={groupMembers.map(memberDisplayName).join(', ')}
                  aria-label={`Agents: ${groupMembers.map(memberDisplayName).join(', ')}`}
                >
                  {groupMembers.slice(0, 3).map((member) => (
                    <span key={member.bot_id} className="haru-room-avatar-stack-item">
                      <BotAvatar
                        id={member.bot_id}
                        avatar={botsById?.get(member.bot_id)?.avatar}
                        size={28}
                        running={pendingReply}
                      />
                    </span>
                  ))}
                </span>
              ) : identity ? (
                <button
                  type="button"
                  className="haru-room-identity-btn"
                  aria-label={`Open ${memberDisplayName(identity)} details`}
                  title={`Open ${memberDisplayName(identity)} details`}
                  onClick={() => openMember(identity)}
                >
                  <BotAvatar id={identity.bot_id} size={30} running={pendingReply} />
                </button>
              ) : (
                <BotAvatar id={room.lead_bot_id ?? room.id} size={30} running={pendingReply} />
              )}
              <div className="haru-room-detail-title-group">
                <div className="haru-room-title-line">
                  <h2 className="haru-room-title" title={displayName}>
                    {displayName}
                  </h2>
                  <StatusBadge label={roomStatusLabel(room.status)} tone={tone} />
                </div>
                <div className="haru-room-meta">
                  <span className="haru-room-meta-item">{formatLabel(room.kind)}</span>
                  {room.workspace_dir ? (
                    <span className="haru-room-meta-item" title={room.workspace_dir}>
                      <PhosphorIcon icon={FolderSimpleIcon} size={13} strokeWidth={1.6} color="currentColor" />
                      <span className="haru-room-meta-path">{room.workspace_dir}</span>
                    </span>
                  ) : null}
                  {room.branch ? (
                    <span className="haru-room-meta-item">
                      <PhosphorIcon icon={GitBranchIcon} size={13} strokeWidth={1.6} color="currentColor" />
                      <span>{room.branch}</span>
                    </span>
                  ) : null}
                  {room.worktree_dir ? (
                    <span className="haru-room-meta-item" title={room.worktree_dir}>
                      <span className="haru-room-meta-path">worktree: {room.worktree_dir}</span>
                    </span>
                  ) : null}
                  <span className="haru-room-meta-item">
                    <PhosphorIcon icon={RobotIcon} size={13} strokeWidth={1.6} color="currentColor" />
                    <span>Lead: {leadName}</span>
                  </span>
                </div>
              </div>
              <div className="haru-room-detail-actions">
                <button
                  type="button"
                  className="haru-room-btn haru-room-btn-primary"
                  onClick={onDelegate}
                  disabled={busy}
                >
                  {busyAction === 'delegate' ? 'Delegating…' : resumable ? 'Resume' : 'Delegate'}
                </button>
                <DropdownMenu>
                  <DropdownMenuTrigger>
                    <button
                      type="button"
                      className="haru-room-icon-btn"
                      aria-label="More room actions"
                      title="More room actions"
                    >
                      <PhosphorIcon icon={DotsThreeIcon} size={18} strokeWidth={2} color="currentColor" />
                    </button>
                  </DropdownMenuTrigger>
                  <DropdownMenuContent align="end" aria-label="More room actions">
                    <DropdownMenuItem onSelect={() => onTabChange('verification')}>
                      <PhosphorIcon icon={ShieldCheckIcon} size={13} strokeWidth={1.7} color="currentColor" />
                      Verify…
                    </DropdownMenuItem>
                    {tone !== 'completed' ? (
                      <DropdownMenuItem onSelect={onComplete} disabled={busy || tone === 'cancelled'}>
                        <PhosphorIcon icon={CheckCircleIcon} size={13} strokeWidth={1.7} color="currentColor" />
                        {busyAction === 'complete' ? 'Completing…' : 'Complete room'}
                      </DropdownMenuItem>
                    ) : null}
                    {terminal ? null : (
                      <DropdownMenuItem danger onSelect={onCancel} disabled={busy}>
                        <PhosphorIcon icon={XCircleIcon} size={13} strokeWidth={1.7} color="currentColor" />
                        {busyAction === 'cancel' ? 'Cancelling…' : 'Cancel room'}
                      </DropdownMenuItem>
                    )}
                    <DropdownMenuSeparator />
                    <DropdownMenuItem onSelect={onRefresh} disabled={busy}>
                      <PhosphorIcon icon={ArrowClockwiseIcon} size={13} strokeWidth={1.8} color="currentColor" />
                      Refresh
                    </DropdownMenuItem>
                  </DropdownMenuContent>
                </DropdownMenu>
              </div>
            </div>

            <div className="haru-room-progress-row">
              <div
                className="haru-room-progress"
                role="progressbar"
                aria-label="Room progress"
                aria-valuenow={pct}
                aria-valuemin={0}
                aria-valuemax={100}
              >
                <div className="haru-room-progress-fill" style={{ width: `${pct}%` }} />
              </div>
              <span className="haru-room-progress-label">{pct}%</span>
            </div>
          </header>

          <div className="haru-room-tabs-row">
            <div className="haru-room-tabs" role="tablist" aria-label="Room views" onKeyDown={handleTabKeyDown}>
              {tabOrder.map(renderTab)}
            </div>
            <DropdownMenu>
              <DropdownMenuTrigger>
                <button
                  type="button"
                  className="haru-room-tab-more"
                  aria-label="More room views"
                  title="More room views"
                >
                  More
                  <PhosphorIcon icon={CaretDownIcon} size={11} strokeWidth={2} color="currentColor" />
                </button>
              </DropdownMenuTrigger>
              <DropdownMenuContent align="end" aria-label="More room views">
                {moreTabs.map((tab) => {
                  const count = counts[tab.id];
                  return (
                    <DropdownMenuItem
                      key={tab.id}
                      role="menuitemradio"
                      checked={activeTab === tab.id}
                      onSelect={() => onTabChange(tab.id)}
                    >
                      {tab.label}
                      {typeof count === 'number' && count > 0 ? (
                        <span className="haru-room-tab-count">{count}</span>
                      ) : null}
                    </DropdownMenuItem>
                  );
                })}
              </DropdownMenuContent>
            </DropdownMenu>
          </div>
        </>
      )}
      <div className="haru-room-detail-body">
      <div
        role={compact ? 'region' : 'tabpanel'}
        aria-label={compact ? 'Conversation' : undefined}
        id={`haru-room-panel-${activeTab}`}
        aria-labelledby={compact ? undefined : `haru-room-tab-${activeTab}`}
        className={`haru-room-panel${activeTab === 'conversation' ? ' is-conversation' : ''}`}
        tabIndex={compact ? undefined : 0}
      >
        {activeTab === 'overview' ? (
          <OverviewPanel detail={detail} onOpenTab={onTabChange} onDetail={onDetail} />
        ) : null}
        {activeTab === 'conversation' ? (
          <ConversationPanel
            key={room.id}
            detail={detail}
            botsById={botsById}
            onDetail={onDetail}
            onStartNewChat={onStartNewChat}
            onOpenMember={openMember}
          />
        ) : null}
        {activeTab === 'agents' ? (
          <AgentsPanel detail={detail} botsById={botsById} onOpenMember={openMember} />
        ) : null}
        {activeTab === 'tasks' ? <TasksPanel detail={detail} onTaskSaved={onTaskSaved} /> : null}
        {activeTab === 'changes' ? <ChangesPanel detail={detail} onChanges={onChanges} /> : null}
        {activeTab === 'verification' ? <VerificationPanel detail={detail} onDetail={onDetail} /> : null}
        {activeTab === 'activity' ? <ActivityPanel detail={detail} /> : null}
        {activeTab === 'artifacts' ? <ArtifactsPanel detail={detail} onOpenArtifacts={onOpenArtifacts} /> : null}
      </div>
      {selectedMember ? (
        <MemberPanel
          key={selectedMember.bot_id}
          detail={detail}
          member={selectedMember}
          onClose={() => setSelectedMemberId(null)}
          onDetail={onDetail}
        />
      ) : null}
      </div>
    </div>
  );
}
