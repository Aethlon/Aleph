import { MagnifyingGlassIcon, PlusIcon, WarningCircleIcon } from '@phosphor-icons/react';
import { PhosphorIcon } from '../../components/PhosphorIcon';
import { BotAvatar } from '../../components/BotAvatar';
import ProgressDots from '../../components/agentic/ProgressDots';
import { StateBlock } from '../ui/patterns/StateBlock';
import type { CrewRoom } from '../../lib/api/crewRooms';
import type { BotProfile } from '../../lib/api/bots';
import {
  clampProgress,
  ROOM_STATUS_FILTERS,
  roomDisplayName,
  roomStatusTone,
  type RoomStatusFilter,
} from './roomModel';

export interface RoomSidebarProps {
  rooms: CrewRoom[];
  filteredRooms: CrewRoom[];
  botsById?: Map<string, BotProfile>;
  status: 'loading' | 'ready' | 'error';
  error: string | null;
  query: string;
  onQueryChange: (query: string) => void;
  statusFilter: RoomStatusFilter;
  onStatusFilterChange: (filter: RoomStatusFilter) => void;
  selectedRoomId: string | null;
  onSelectRoom: (roomId: string) => void;
  onNewRoom: () => void;
  onRetry: () => void;
  onClearFilters: () => void;
}

function SkeletonRows() {
  return (
    <div className="haru-room-skeletons" aria-hidden="true">
      {[0, 1, 2, 3].map((index) => (
        <div key={index} className="haru-room-skeleton-row" />
      ))}
    </div>
  );
}

function RoomRow({
  room,
  selected,
  onSelect,
  botsById,
}: {
  room: CrewRoom;
  selected: boolean;
  onSelect: () => void;
  botsById?: Map<string, BotProfile>;
}) {
  const tone = roomStatusTone(room.status);
  const progress = clampProgress(room.progress);
  const blockers = room.blockers_count ?? 0;
  const tasksDone = room.tasks_done ?? 0;
  const tasksTotal = room.tasks_total ?? 0;
  const displayName = roomDisplayName(room);
  const memberIds = (room.member_bot_ids ?? []).filter(
    (id) => id && id.trim().toLowerCase() !== 'user',
  );
  const memberNames = memberIds.map((id) => botsById?.get(id)?.name?.trim() || id);
  return (
    <li>
      <button
        type="button"
        className={`haru-room-row${selected ? ' is-selected' : ''}`}
        aria-current={selected ? 'true' : undefined}
        aria-label={`${displayName}, ${room.status || 'unknown'}, ${progress}% complete${
          memberNames.length ? `, agents ${memberNames.join(', ')}` : ''
        }`}
        onClick={onSelect}
      >
        <span className="haru-room-row-top">
          <span className="haru-room-dot" data-tone={tone} aria-hidden="true" />
          <span className="haru-room-row-name" title={displayName}>
            {displayName}
          </span>
          {tone === 'running' ? <ProgressDots size={3} gap={2} /> : null}
          <span className="haru-room-row-progress">{progress}%</span>
        </span>
        {memberIds.length > 0 ? (
          <span className="haru-room-row-agents" title={memberNames.join(', ')}>
            <span className="haru-room-row-avatars" aria-hidden="true">
              {memberIds.slice(0, 3).map((id) => (
                <span key={id} className="haru-room-row-avatar">
                  <BotAvatar id={id} avatar={botsById?.get(id)?.avatar} size={18} />
                </span>
              ))}
              {memberIds.length > 3 ? (
                <span className="haru-room-row-avatar-more">+{memberIds.length - 3}</span>
              ) : null}
            </span>
            <span className="haru-room-row-agent-names">{memberNames.join(', ')}</span>
          </span>
        ) : null}
        {room.objective ? (
          <span className="haru-room-row-objective">{room.objective}</span>
        ) : null}
        <span className="haru-room-row-meta">
          <span>{room.active_agents ?? 0} active</span>
          <span>
            {tasksDone}/{tasksTotal} tasks
          </span>
          {blockers > 0 ? (
            <span className="haru-room-row-blockers">
              {blockers} blocker{blockers === 1 ? '' : 's'}
            </span>
          ) : null}
        </span>
      </button>
    </li>
  );
}

export default function RoomSidebar({
  rooms,
  filteredRooms,
  botsById,
  status,
  error,
  query,
  onQueryChange,
  statusFilter,
  onStatusFilterChange,
  selectedRoomId,
  onSelectRoom,
  onNewRoom,
  onRetry,
  onClearFilters,
}: RoomSidebarProps) {
  const filtersActive = query.trim().length > 0 || statusFilter !== 'All';
  return (
    <aside className="haru-room-sidebar" aria-label="Rooms">
      <div className="haru-room-sidebar-head">
        <div className="haru-room-sidebar-title-row">
          <h1 className="haru-room-sidebar-title">Rooms</h1>
          <button
            type="button"
            className="haru-room-btn haru-room-btn-primary haru-room-new-btn"
            onClick={onNewRoom}
            aria-label="New room"
          >
            <PhosphorIcon icon={PlusIcon} size={13} strokeWidth={2} color="currentColor" />
            New room
          </button>
        </div>

        <label className="haru-room-search">
          <PhosphorIcon icon={MagnifyingGlassIcon} size={14} strokeWidth={1.7} color="currentColor" />
          <input
            type="search"
            aria-label="Search rooms"
            placeholder="Search rooms"
            value={query}
            onChange={(event) => onQueryChange(event.target.value)}
          />
        </label>

        <div className="haru-room-chips" role="group" aria-label="Filter rooms by status">
          {ROOM_STATUS_FILTERS.map((filter) => {
            const active = statusFilter === filter;
            return (
              <button
                key={filter}
                type="button"
                className={`haru-room-chip${active ? ' is-active' : ''}`}
                aria-pressed={active}
                onClick={() => onStatusFilterChange(filter)}
              >
                {filter}
              </button>
            );
          })}
        </div>
      </div>

      <div className="haru-room-list-wrap">
        {status === 'loading' && rooms.length === 0 ? (
          <SkeletonRows />
        ) : status === 'error' && rooms.length === 0 ? (
          <StateBlock
            tone="error"
            icon={<PhosphorIcon icon={WarningCircleIcon} size={24} strokeWidth={1.5} color="currentColor" />}
            sentence={error ?? 'Could not load rooms.'}
            action={
              <button type="button" className="haru-room-btn" onClick={onRetry}>
                Retry
              </button>
            }
          />
        ) : rooms.length === 0 ? (
          <StateBlock
            icon={<PhosphorIcon icon={PlusIcon} size={24} strokeWidth={1.5} color="currentColor" />}
            sentence="No rooms yet."
            hint="Create a room to coordinate a crew around an objective."
            action={
              <button type="button" className="haru-room-btn" onClick={onNewRoom}>
                Create room
              </button>
            }
          />
        ) : filteredRooms.length === 0 ? (
          <StateBlock
            icon={
              <PhosphorIcon
                icon={MagnifyingGlassIcon}
                size={24}
                strokeWidth={1.5}
                color="currentColor"
              />
            }
            sentence="No rooms match these filters."
            hint="Try another status or search."
            action={
              filtersActive ? (
                <button type="button" className="haru-room-btn" onClick={onClearFilters}>
                  Clear filters
                </button>
              ) : undefined
            }
          />
        ) : (
          <ul className="haru-room-list" aria-label="Room list">
            {filteredRooms.map((room) => (
              <RoomRow
                key={room.id}
                room={room}
                botsById={botsById}
                selected={room.id === selectedRoomId}
                onSelect={() => onSelectRoom(room.id)}
              />
            ))}
          </ul>
        )}
        {status === 'error' && rooms.length > 0 && error ? (
          <p className="haru-room-error" role="alert">
            {error}
          </p>
        ) : null}
      </div>
    </aside>
  );
}
