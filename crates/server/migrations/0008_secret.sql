-- Secret chats: two devices that talk in a way that only they can read.
create table secret_chats (
    id           uuid primary key,
    from_user    uuid not null references users on delete cascade,
    -- When one of the two devices signs out, its keys are gone, and so is the chat.
    from_session uuid not null references sessions on delete cascade,
    to_user      uuid not null references users on delete cascade,
    -- Set by the first device that opens the invitation.
    to_session   uuid references sessions on delete cascade,
    offer        jsonb not null,
    reply        jsonb,
    created_at   timestamptz not null default now()
);
create index secret_chats_from on secret_chats (from_session);
create index secret_chats_to on secret_chats (to_session);
create index secret_chats_invited on secret_chats (to_user) where to_session is null;

-- Sealed messages on their way. They are deleted as soon as they have arrived.
create table secret_messages (
    id         uuid primary key,
    chat_id    uuid not null references secret_chats on delete cascade,
    -- The device it is for.
    session_id uuid not null references sessions on delete cascade,
    number     bigint generated always as identity,
    sealed     text not null,
    created_at timestamptz not null default now()
);
create index secret_messages_waiting on secret_messages (session_id, number);

-- Sealed files. The key to them travels inside a sealed message.
alter table files add column secret_chat uuid references secret_chats on delete set null;
