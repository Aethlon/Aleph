import { describe, expect, it } from 'vitest';
import type { CrewRoomMember } from '../../../lib/api/crewRooms';
import {
  buildConversationTimeline,
  directRoomNameFor,
  directRoomParties,
  eventAuthorMember,
  eventAvatarId,
  hasPendingReply,
  isInternalRoomEvent,
  isOwnRoomMessage,
  isRoomDeactivated,
  memberCountLabel,
  memberIsUnavailable,
  mentionAt,
  mentionCandidates,
  replyTargetLabelFor,
  resolveMentionTargets,
  roomDisplayName,
  roomStatusLabel,
  senderLabelFor,
  timestampMeta,
  type RoomMember,
} from '../roomModel';

const NOW = 1_700_000_000_000;

const BOT_ID = 'bot-8fd1fb36-cc82-467d-80cf-470cbf3e7285';

const MEMBERS: CrewRoomMember[] = [
  {
    room_id: 'room-1',
    bot_id: BOT_ID,
    name: 'Nova',
    role: 'lead',
    status: 'active',
    joined_at_ms: NOW,
  },
  {
    room_id: 'room-1',
    bot_id: 'bot-2',
    name: 'Ember',
    role: 'worker',
    status: 'idle',
    joined_at_ms: NOW,
  },
];

describe('direct rooms', () => {
  it('splits only well-formed direct names', () => {
    expect(directRoomParties('direct:a:b')).toEqual({ left: 'a', right: 'b' });
    expect(directRoomParties('direct:a:b:c')).toBeNull();
    expect(directRoomParties('direct:a')).toBeNull();
    expect(directRoomParties('Release room')).toBeNull();
  });

  it('leaves ordinary room names alone', () => {
    expect(roomDisplayName({ name: 'Release room' }, MEMBERS)).toBe('Release room');
  });

  it('resolves direct parties by bot id or member name', () => {
    expect(roomDisplayName({ name: `direct:${BOT_ID}:user` }, MEMBERS)).toBe('Nova');
    expect(roomDisplayName({ name: 'direct:ember:user' }, MEMBERS)).toBe('Ember');
    expect(roomDisplayName({ name: `direct:${BOT_ID}:bot-2` }, MEMBERS)).toBe('Nova & Ember');
  });

  it('never shows the raw direct prefix, even with no members loaded', () => {
    expect(roomDisplayName({ name: 'direct:user:user' }, [])).toBe('Direct message');
    const unknown = roomDisplayName({ name: `direct:${BOT_ID}:user` }, []);
    expect(unknown).toBe('Bot 8fd1fb36');
    expect(unknown).not.toContain('direct:');
  });

  it('builds the canonical sorted direct name for a member', () => {
    expect(directRoomNameFor(BOT_ID)).toBe(`direct:${BOT_ID}:user`);
    expect(directRoomNameFor('  ')).toBeNull();
  });
});

describe('mention fan-out and reply targets', () => {
  const members: CrewRoomMember[] = [
    ...MEMBERS,
    {
      room_id: 'room-1',
      bot_id: 'bot-3',
      name: 'Kitsu',
      role: 'member',
      status: 'active',
      joined_at_ms: NOW,
    },
  ];

  it('returns every tagged member so the composer shows all reply targets', () => {
    const targets = resolveMentionTargets('@Nova @Ember and @Kitsu please check', members);
    expect(targets.map((member) => member.bot_id).sort()).toEqual(
      [BOT_ID, 'bot-2', 'bot-3'].sort(),
    );
    expect(resolveMentionTargets('no tags here', members)).toEqual([]);
    // The longest mention consumes its span and is not counted again.
    expect(resolveMentionTargets('@Nova Prime and @Nova', [
      ...members,
      {
        room_id: 'room-1',
        bot_id: 'bot-prime',
        name: 'Nova Prime',
        role: 'member',
        status: 'active',
        joined_at_ms: NOW,
      },
    ]).map((member) => member.bot_id)).toEqual(['bot-prime', BOT_ID]);
  });

  it('labels every target recorded on a sent message', () => {
    const event = {
      id: 'e1',
      room_id: 'room-1',
      kind: 'message',
      message: 'hi',
      created_at_ms: NOW,
      detail_json: JSON.stringify({
        reply_to_bot_id: 'bot-2',
        reply_to_bot_ids: ['bot-2', BOT_ID],
      }),
    };
    expect(replyTargetLabelFor(event, members)).toBe('Ember, Nova');
  });
});

describe('room lifecycle', () => {
  it('treats only failed and cancelled rooms as deactivated', () => {
    expect(isRoomDeactivated('cancelled')).toBe(true);
    expect(isRoomDeactivated('CANCELED')).toBe(true);
    expect(isRoomDeactivated('failed')).toBe(true);
    expect(isRoomDeactivated('completed')).toBe(false);
    expect(isRoomDeactivated('running')).toBe(false);
    expect(isRoomDeactivated('blocked')).toBe(false);
    expect(isRoomDeactivated(null)).toBe(false);
  });

  it('labels a cancelled room as Deactivated and keeps the rest plain', () => {
    expect(roomStatusLabel('cancelled')).toBe('Deactivated');
    expect(roomStatusLabel('failed')).toBe('Failed');
    expect(roomStatusLabel('completed')).toBe('Completed');
    expect(roomStatusLabel('running')).toBe('Running');
    expect(roomStatusLabel('planning')).toBe('Planning');
  });
});

describe('message authorship', () => {
  it('marks only explicit user messages as own', () => {
    expect(isOwnRoomMessage({ bot_id: null, detail_json: '{"from":"user"}' })).toBe(true);
    expect(isOwnRoomMessage({ bot_id: 'user', detail_json: null })).toBe(true);
    // A mirrored bot message without a bot_id is not the user.
    expect(isOwnRoomMessage({ bot_id: null, detail_json: '{"from":"Nova"}' })).toBe(false);
    expect(isOwnRoomMessage({ bot_id: null, detail_json: null })).toBe(false);
    // A bot id wins over a user-ish detail marker.
    expect(isOwnRoomMessage({ bot_id: 'bot-1', detail_json: '{"from":"user"}' })).toBe(false);
  });

  it('labels a mirrored bot message by its member, never as the user', () => {
    expect(senderLabelFor({ kind: 'message', bot_id: null, detail_json: '{"from":"Nova"}' }, MEMBERS)).toBe('Nova');
    expect(senderLabelFor({ kind: 'message', bot_id: null, detail_json: '{"from":"bot-9"}' }, MEMBERS)).toBe('bot-9');
  });

  it('labels a user message as You and an unknown author honestly', () => {
    expect(senderLabelFor({ kind: 'message', bot_id: null, detail_json: '{"from":"user"}' }, MEMBERS)).toBe('You');
    expect(senderLabelFor({ kind: 'message', bot_id: null, detail_json: null }, MEMBERS)).toBe('Unknown');
  });

  it('resolves a known bot id to the member name', () => {
    expect(senderLabelFor({ kind: 'message', bot_id: BOT_ID }, MEMBERS)).toBe('Nova');
    expect(senderLabelFor({ kind: 'message', bot_id: 'bot-404' }, MEMBERS)).toBe('bot-404');
  });
});

describe('avatar attribution', () => {
  it('resolves a bot avatar from the member, the raw id or the from marker', () => {
    expect(eventAuthorMember({ bot_id: BOT_ID }, MEMBERS)?.name).toBe('Nova');
    expect(eventAvatarId({ bot_id: BOT_ID }, MEMBERS)).toBe(BOT_ID);
    // A bot with no member row still gets a deterministic fallback avatar.
    expect(eventAvatarId({ bot_id: 'bot-404' }, MEMBERS)).toBe('bot-404');
    expect(eventAvatarId({ bot_id: null, detail_json: '{"from":"Nova"}' }, MEMBERS)).toBe(BOT_ID);
  });

  it('never returns an avatar for the user or an unknown author', () => {
    expect(eventAvatarId({ bot_id: 'user' }, MEMBERS)).toBeNull();
    expect(eventAvatarId({ bot_id: null, detail_json: '{"from":"user"}' }, MEMBERS)).toBeNull();
    expect(eventAvatarId({ bot_id: null, detail_json: null }, MEMBERS)).toBeNull();
  });
});

describe('conversation timeline', () => {
  it('folds reply markers in and drops a pending row once its reply lands', () => {
    const timeline = buildConversationTimeline([
      { id: 'e1', room_id: 'r', bot_id: null, kind: 'message', message: 'Hi', created_at_ms: NOW },
      {
        id: 'e2',
        room_id: 'r',
        bot_id: 'bot-1',
        kind: 'reply.started',
        message: 'Nova is replying…',
        created_at_ms: NOW + 1,
      },
      { id: 'e3', room_id: 'r', bot_id: 'bot-1', kind: 'message', message: 'Hello', created_at_ms: NOW + 2 },
      {
        id: 'e4',
        room_id: 'r',
        bot_id: 'bot-2',
        kind: 'reply.started',
        message: 'Ember is replying…',
        created_at_ms: NOW + 3,
      },
      { id: 'e5', room_id: 'r', bot_id: 'bot-2', kind: 'reply.failed', message: 'boom', created_at_ms: NOW + 4 },
    ]);
    expect(timeline.map((entry) => entry.kind)).toEqual(['message', 'message', 'reply-failed']);
  });

  it('counts only fresh pending replies as in flight', () => {
    const detail = {
      room: { status: 'running' } as never,
      members: [],
      tasks: [],
      events: [{ id: 'e2', room_id: 'r', bot_id: 'bot-1', kind: 'reply.started', message: '…', created_at_ms: NOW }],
      verifications: [],
      changes: [],
      artifacts: [],
    } as never;
    expect(hasPendingReply(detail, NOW + 1000)).toBe(true);
    expect(hasPendingReply(detail, NOW + 3 * 60_000 + 1)).toBe(false);
  });

  it('keeps internal event kinds out of the transcript but keeps reply markers', () => {
    expect(isInternalRoomEvent('room.status')).toBe(true);
    expect(isInternalRoomEvent('task.started')).toBe(true);
    expect(isInternalRoomEvent('member.joined')).toBe(true);
    expect(isInternalRoomEvent('reply.started')).toBe(false);
    expect(isInternalRoomEvent('reply.failed')).toBe(false);
    expect(isInternalRoomEvent('message')).toBe(false);

    const timeline = buildConversationTimeline([
      { id: 'e1', room_id: 'r', bot_id: null, kind: 'room.status', message: 'running → blocked', created_at_ms: NOW },
      {
        id: 'e2',
        room_id: 'r',
        bot_id: null,
        kind: 'message',
        message: 'Hi',
        detail_json: '{"from":"user"}',
        created_at_ms: NOW + 1,
      },
      {
        id: 'e3',
        room_id: 'r',
        bot_id: 'bot-1',
        kind: 'reply.started',
        message: 'Nova is replying…',
        created_at_ms: NOW + 2,
      },
      { id: 'e4', room_id: 'r', bot_id: 'bot-1', kind: 'reply.failed', message: 'boom', created_at_ms: NOW + 3 },
    ]);
    expect(timeline.map((entry) => entry.event.id)).toEqual(['e2', 'e4']);
  });
});

describe('mentions', () => {
  it('opens only on a name-like mention after whitespace', () => {
    expect(mentionAt('@No', 3)).toEqual({ start: 0, query: 'No' });
    expect(mentionAt('hi @No', 6)).toEqual({ start: 3, query: 'No' });
    expect(mentionAt('mail@No', 7)).toBeNull();
    expect(mentionAt('@Nova ', 6)).toBeNull();
    expect(mentionAt('@No\nnext', 8)).toBeNull();
  });
});

describe('timestampMeta', () => {
  it('returns a machine-readable ISO value and a readable label', () => {
    const meta = timestampMeta(NOW);
    expect(meta?.iso).toBe(new Date(NOW).toISOString());
    expect(meta?.label).toBeTruthy();
    expect(timestampMeta(0)).toBeNull();
    expect(timestampMeta(null)).toBeNull();
  });
});

describe('unavailable members', () => {
  const GONE: RoomMember = { ...MEMBERS[1], unavailable: true };

  it('defaults to available when the field is absent', () => {
    expect(memberIsUnavailable(MEMBERS[0])).toBe(false);
    expect(memberIsUnavailable(GONE)).toBe(true);
  });

  it('counts only available members and names the rest', () => {
    expect(memberCountLabel([MEMBERS[0]])).toBe('1 member');
    expect(memberCountLabel([MEMBERS[0], GONE])).toBe('1 member · 1 unavailable');
    // No rows loaded: fall back to the room's own count.
    expect(memberCountLabel([], 3)).toBe('3 members');
  });

  it('never offers an unavailable member as a mention candidate', () => {
    expect(mentionCandidates([MEMBERS[0], GONE], '').map((member) => member.bot_id)).toEqual([
      MEMBERS[0].bot_id,
    ]);
    expect(mentionCandidates([MEMBERS[0], GONE], 'Ember')).toEqual([]);
  });
});
