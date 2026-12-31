-- Bots are accounts like any other, except that nobody can sign in to them. Behind one stand written answers, the AI of its
-- owner, plugins, or a program somewhere else.
alter table users add column is_bot boolean not null default false;

create table bots (
    user_id    uuid primary key references users on delete cascade,
    owner_id   uuid not null references users on delete cascade,
    -- Everyone on this server can add it to their chats. Otherwise only its owner.
    public     boolean not null default false,
    -- What it says and when, see `hubbub_protocol::bot::Habits`.
    habits     jsonb not null,
    -- Its owner's, for the few things it says that nobody has written.
    lang       text not null,
    utc_offset integer not null,
    -- For the program behind it. Only the hash, like for sessions.
    token_hash bytea unique,
    -- Where that program wants to hear about messages. Without it, it comes and asks.
    webhook    text,
    -- What went wrong last, for its owner.
    trouble    text,
    created_at timestamptz not null default now()
);
create index bots_owner on bots (owner_id);

-- Finds the bots of a chat without looking at every member.
alter table chat_members add column bot boolean not null default false;
create index chat_members_bots on chat_members (chat_id) where bot;

-- What a bot still has to look at. Whichever server takes a line off the list does the work.
create table bot_inbox (
    id         uuid primary key default gen_random_uuid(),
    bot_id     uuid not null references bots on delete cascade,
    chat_id    uuid not null references chats on delete cascade,
    -- One of the two: somebody wrote, or somebody came.
    message_id uuid references messages on delete cascade,
    newcomer   uuid references users on delete cascade,
    created_at timestamptz not null default clock_timestamp()
);
create index bot_inbox_message on bot_inbox (message_id);

-- What the program behind a bot has not fetched yet.
create table bot_updates (
    id         bigint generated always as identity primary key,
    bot_id     uuid not null references bots on delete cascade,
    data       jsonb not null,
    created_at timestamptz not null default now()
);
create index bot_updates_bot on bot_updates (bot_id, id);

-- How often a bot has asked the AI of its owner, so that strangers cannot run up a bill.
create table bot_usage (
    bot_id  uuid not null references bots on delete cascade,
    day     date not null default current_date,
    answers integer not null default 0,
    primary key (bot_id, day)
);

-- What a bot says by itself, at the same time on some days of the week.
create table bot_alarms (
    id         uuid primary key,
    bot_id     uuid not null references bots on delete cascade,
    chat_id    uuid not null references chats on delete cascade,
    body       text not null,
    -- Minutes after midnight, in this time zone.
    minute     smallint not null check (minute between 0 and 1439),
    zone       text not null,
    -- One bit for every day, Monday first.
    days       smallint not null check (days between 1 and 127),
    next_at    timestamptz not null
);
create index bot_alarms_due on bot_alarms (next_at);
create index bot_alarms_bot on bot_alarms (bot_id);

-- When the clocks in a time zone next show this time, on one of these days.
create function next_ring(minute smallint, days smallint, zone text, after timestamptz) returns timestamptz
stable language sql as $$
    select min(t.at) from generate_series(0, 8) as d
    cross join lateral (select date_trunc('day', after at time zone zone)
                               + make_interval(days => d, mins => minute::int) as wall) w
    cross join lateral (select w.wall at time zone zone as at) t
    where t.at > after and (days::int >> (extract(isodow from w.wall)::int - 1)) & 1 = 1
$$;
