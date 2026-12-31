-- The Hubbub database.
--
-- Conventions: primary keys are UUIDv7 (they grow with time, so inserts are fast, yet nobody can guess them), and
-- *_text columns have their accents removed, so searching "cafe" finds "Café".

create table users (
    id              uuid primary key,
    username        text not null unique,
    display_name    text not null,
    bio             text not null default '',
    avatar_id       uuid,
    password_hash   text not null,
    search_text     text not null,
    ai_instructions text not null default '',
    created_at      timestamptz not null default now(),
    last_seen_at    timestamptz,
    -- Online until then. The server keeps extending it while a device is connected, so when a server
    -- crashes the status runs out by itself instead of getting stuck.
    online_until    timestamptz
);

create table sessions (
    id           uuid primary key,
    user_id      uuid not null references users on delete cascade,
    -- Only the hash: a leaked database cannot be used to sign in as anyone.
    token_hash   bytea not null unique,
    user_agent   text not null,
    ip           text not null,
    created_at   timestamptz not null default now(),
    last_used_at timestamptz not null default now(),
    expires_at   timestamptz not null
);
create index sessions_user on sessions (user_id);

create table files (
    id          uuid primary key,
    owner_id    uuid not null references users on delete cascade,
    kind        text not null check (kind in ('photo', 'file', 'avatar')),
    name        text not null,
    mime        text not null,
    size        bigint not null check (size > 0),
    width       integer,
    height      integer,
    storage_key text not null unique,
    -- Type of the thumbnail, empty when there is none.
    thumb_mime  text,
    ready       boolean not null default false,
    created_at  timestamptz not null default now()
);
create index files_owner on files (owner_id);

create table chats (
    id              uuid primary key,
    kind            text not null check (kind in ('saved', 'assistant', 'direct', 'group', 'channel')),
    title           text not null default '',
    about           text not null default '',
    handle          text unique,
    avatar_id       uuid references files on delete set null,
    created_by      uuid references users on delete set null,
    -- Two people have one direct chat only: this key is made of both user ids.
    direct_key      text unique,
    invite_code     text unique,
    ai_allowed      boolean not null default true,
    member_count    integer not null default 0,
    -- Both counters only move while the row is locked, so messages and events within a chat are numbered
    -- without gaps or duplicates.
    last_seq        bigint not null default 0,
    last_event      bigint not null default 0,
    last_message_at timestamptz not null default now(),
    created_at      timestamptz not null default now()
);

create table chat_members (
    chat_id       uuid not null references chats on delete cascade,
    user_id       uuid not null references users on delete cascade,
    role          text not null default 'member' check (role in ('member', 'admin', 'owner')),
    last_read_seq bigint not null default 0,
    muted         boolean not null default false,
    pinned        boolean not null default false,
    archived      boolean not null default false,
    joined_at     timestamptz not null default now(),
    primary key (chat_id, user_id)
);
create index chat_members_user on chat_members (user_id);

create table messages (
    id             uuid primary key,
    chat_id        uuid not null references chats on delete cascade,
    seq            bigint not null,
    kind           text not null default 'text' check (kind in ('text', 'system', 'assistant')),
    sender_id      uuid references users on delete set null,
    client_id      uuid,
    body           text not null default '',
    search_text    text not null default '',
    reply_to       uuid references messages on delete set null,
    thread_root    uuid references messages on delete cascade,
    replies        integer not null default 0,
    last_reply_at  timestamptz,
    forwarded_from text,
    via            jsonb,
    card           jsonb,
    system         jsonb,
    pinned_at      timestamptz,
    edited_at      timestamptz,
    deleted_at     timestamptz,
    created_at     timestamptz not null default now(),
    unique (chat_id, seq)
);
-- On a bad network devices send again: the same client_id makes one message only.
create unique index messages_client on messages (sender_id, client_id) where client_id is not null;
create index messages_thread on messages (thread_root, seq) where thread_root is not null;
create index messages_pinned on messages (chat_id, pinned_at) where pinned_at is not null;
create index messages_search on messages using gin (to_tsvector('simple', search_text));

create table message_files (
    message_id uuid not null references messages on delete cascade,
    file_id    uuid not null references files on delete cascade,
    position   smallint not null,
    primary key (message_id, file_id)
);
create index message_files_file on message_files (file_id);

create table reactions (
    message_id uuid not null references messages on delete cascade,
    user_id    uuid not null references users on delete cascade,
    emoji      text not null,
    created_at timestamptz not null default now(),
    primary key (message_id, user_id, emoji)
);

create table activity (
    id         uuid primary key,
    user_id    uuid not null references users on delete cascade,
    kind       text not null check (kind in ('mention', 'thread_reply', 'reaction')),
    actor_id   uuid not null references users on delete cascade,
    chat_id    uuid not null references chats on delete cascade,
    message_id uuid not null references messages on delete cascade,
    emoji      text,
    created_at timestamptz not null default now(),
    read_at    timestamptz
);
create index activity_user on activity (user_id, created_at desc);
create index activity_unread on activity (user_id, chat_id) where read_at is null;

-- Event log, so a device that comes back online gets exactly what it missed.
create table chat_events (
    chat_id    uuid not null references chats on delete cascade,
    event      bigint not null,
    data       jsonb not null,
    -- No longer members but still have to know, for example because they were just removed.
    also_to    uuid[] not null default '{}',
    created_at timestamptz not null default now(),
    primary key (chat_id, event)
);
create index chat_events_age on chat_events (created_at);

-- NOTIFY carries 8000 bytes at most. Anything larger waits here and only its id is sent.
create unlogged table bus_parcels (
    id         uuid primary key,
    payload    text not null,
    created_at timestamptz not null default now()
);

create table ai_connections (
    id           uuid primary key,
    user_id      uuid not null references users on delete cascade,
    provider     text not null check (provider in ('anthropic', 'openai_compatible')),
    label        text not null,
    base_url     text,
    -- The encrypted API key, tied to this person and this row.
    key_sealed   bytea not null,
    key_hint     text not null,
    model        text not null,
    is_default   boolean not null default false,
    created_at   timestamptz not null default now(),
    last_used_at timestamptz
);
create unique index ai_connections_default on ai_connections (user_id) where is_default;
create index ai_connections_user on ai_connections (user_id);

create table ai_usage (
    user_id       uuid not null references users on delete cascade,
    day           date not null default current_date,
    model         text not null,
    runs          bigint not null default 0,
    input_tokens  bigint not null default 0,
    output_tokens bigint not null default 0,
    primary key (user_id, day, model)
);

create table plugins (
    id             uuid primary key,
    -- Empty for built-in plugins, which come from the plugins/ folder of the source code.
    author_id      uuid references users on delete cascade,
    builtin        text unique,
    public         boolean not null default false,
    latest_version integer not null default 1,
    installs       integer not null default 0,
    created_at     timestamptz not null default now(),
    updated_at     timestamptz not null default now(),
    check ((author_id is null) = (builtin is not null))
);
create index plugins_author on plugins (author_id);

-- Every change is a new version. People keep running the version they agreed to, so an author cannot quietly turn a
-- good plugin into a bad one.
create table plugin_versions (
    plugin_id   uuid not null references plugins on delete cascade,
    version     integer not null,
    runtime     text not null check (runtime in ('script', 'wasm')),
    manifest    jsonb not null,
    code        bytea not null,
    search_text text not null,
    created_at  timestamptz not null default now(),
    primary key (plugin_id, version)
);

create table plugin_installs (
    id           uuid primary key,
    user_id      uuid not null references users on delete cascade,
    plugin_id    uuid not null references plugins on delete cascade,
    version      integer not null,
    enabled      boolean not null default true,
    granted      jsonb not null default '[]',
    installed_at timestamptz not null default now(),
    unique (user_id, plugin_id),
    foreign key (plugin_id, version) references plugin_versions
);

create table plugin_data (
    install_id uuid not null references plugin_installs on delete cascade,
    key        text not null,
    value      jsonb not null,
    updated_at timestamptz not null default now(),
    primary key (install_id, key)
);

-- State of the interactive cards in chats.
create table plugin_cards (
    message_id uuid primary key references messages on delete cascade,
    install_id uuid references plugin_installs on delete set null,
    -- The language and time zone the card was made in. It keeps them, whoever presses a button.
    lang       text not null default 'en',
    utc_offset integer not null default 0,
    state      jsonb not null default 'null',
    revision   bigint not null default 0
);
