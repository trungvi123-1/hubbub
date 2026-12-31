-- Messages that the server sends when their time has come.
create table later_messages (
    id          uuid primary key,
    chat_id     uuid not null references chats on delete cascade,
    user_id     uuid not null references users on delete cascade,
    body        text not null,
    reply_to    uuid references messages on delete set null,
    thread_root uuid references messages on delete cascade,
    send_at     timestamptz not null,
    -- Could not be sent, for example because this person has left the chat.
    failed      boolean not null default false,
    created_at  timestamptz not null default now()
);
create index later_messages_due on later_messages (send_at) where not failed;
create index later_messages_mine on later_messages (user_id, chat_id, send_at);

create table later_files (
    later_id uuid not null references later_messages on delete cascade,
    file_id  uuid not null references files,
    position smallint not null,
    primary key (later_id, position)
);
create index later_files_file on later_files (file_id);
