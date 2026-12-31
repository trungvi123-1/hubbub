-- Groups inside a group. A space is a chat where nobody writes. Its channels are ordinary groups and channels that know
-- which space they belong to, and everyone in the space has a row in chat_members for every open one.
alter table chats drop constraint chats_kind_check;
alter table chats add constraint chats_kind_check
    check (kind in ('saved', 'assistant', 'direct', 'group', 'channel', 'space'));

alter table chats
    add column space_id uuid references chats on delete cascade,
    -- Only for the people who were added to it, and for the owner of the space.
    add column private  boolean not null default false,
    -- Where it stands in the list of its space: under which heading, and in which order.
    add column section  uuid,
    add column position integer not null default 0,
    -- The headings of a space, in order: [{ "id": …, "title": … }]
    add column sections jsonb not null default '[]';
create index chats_space on chats (space_id) where space_id is not null;

-- The name of a chat where it stands alone: "general (Class of 2026)".
create function full_title(c chats) returns text stable language sql as $$
    select case when c.space_id is null then c.title
                else c.title || ' (' || (select s.title from chats s where s.id = c.space_id) || ')' end
$$;
