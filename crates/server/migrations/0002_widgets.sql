-- Widgets are made right in a chat, so nobody has to install anything.

-- The ready-made ones are cards that bring their own script instead of belonging to a plugin.
alter table plugin_cards add column source text;

-- The others are small web pages. They run in the browser of whoever looks at them; here is what they keep.
create table widgets (
    message_id uuid primary key references messages on delete cascade,
    source     text not null,
    data       jsonb not null default '{}',
    -- Goes up with every change, so that a device notices when it missed one.
    revision   bigint not null default 0
);

-- What each person keeps in a widget: a vote, a score. Others can see it, but not change it.
create table widget_parts (
    message_id uuid not null references widgets on delete cascade,
    user_id    uuid not null references users on delete cascade,
    data       jsonb not null,
    created_at timestamptz not null default now(),
    primary key (message_id, user_id)
);
