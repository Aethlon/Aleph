# Crew rooms vs sub-agents (locked rules)

These rules are implemented in the system prompt
(`apps/desktop/src-tauri/src/agent/prompt.rs`), the Crew tool schemas
(`apps/desktop/src-tauri/src/swarm/llm.rs`) and the room runtime
(`crew_rooms.rs`, `crew_collab.rs`, `bots.rs`).

## When to use what

- **Sub-agents** (`delegate`, `delegate_task`) are ephemeral, internal, one-off
  workers inside the current session. They are the default for decomposing
  work when the user did not explicitly ask for named or persistent agents.
- **Crew members** (`crew_create`) are persistent device profiles with their
  own thread, memory and persona. Create them only when the user asks for a
  Crew, a named/persistent agent, or a shared room.
- **Rooms** (`crew_room_create`) are shared conversations with a goal. Create
  exactly the members the user requested (e.g. "4 agents" -> those 4 members).

## Room isolation and conversation

- A room contains **the user and its listed member agents only**. Non-members
  are never woken, mentioned, or given the transcript.
- Every member reads the same room transcript and can talk to every other
  member in that room. Collaboration happens with `crew_room_post` and `@Name`
  mentions; the mentioned teammates are woken in the same room.
- Never use `crew_message_send` direct messages for a room/team task. Direct
  messages are only for one-to-one follow-ups.
- User messages can tag one or more members (`@Name`); every tagged member is
  woken and replies directly to the user (capped at 4 per message).
- A member's final answer is settled into the room transcript even if it did
  not call `crew_room_post`.

## Temporary members (like sub-agents)

- Rooms created by the main orchestrator (`crew_room_create` called from a
  non-Crew session) mark their members **ephemeral** by default.
- Completing the room (`room_complete`) deletes those member profiles while the
  room transcript, tasks, events, artifacts and results stay stored. Member
  display names are snapshotted on the room rows so history stays readable.
- Pass `keep_members: true` when the user wants to keep those agents.
- `crew_delete` removes one Crew member manually; its room work stays stored.

## UI

- There is no dedicated Rooms tab. The **Crew** screen lists **Rooms** by name
  (with member avatars) and **Agents**; clicking either opens its chat in the
  Crew screen.
- Direct rooms appear as agent rows; clicking one opens the agent's Crew chat.
- Clicking a group room (from the Crew list or the sidebar History) opens that
  room's shared chat inside the Crew screen.
