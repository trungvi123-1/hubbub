-- Calls. Only who is in them: what is said never comes through the server.
create table calls (
    id          uuid primary key,
    chat_id     uuid not null references chats on delete cascade,
    started_by  uuid not null references users on delete cascade,
    video       boolean not null,
    started_at  timestamptz not null default now(),
    -- When a second person came in.
    answered_at timestamptz,
    ended_at    timestamptz
);
-- One at a time in every chat.
create unique index calls_running on calls (chat_id) where ended_at is null;

-- One row for every device in a call.
create table call_seats (
    id        uuid primary key,
    call_id   uuid not null references calls on delete cascade,
    user_id   uuid not null references users on delete cascade,
    sound     boolean not null,
    camera    boolean not null,
    screen    boolean not null,
    joined_at timestamptz not null default now(),
    -- A device that stays silent for too long has lost its network.
    seen_at   timestamptz not null default now()
);
create index call_seats_call on call_seats (call_id, joined_at);
