-- Browsers that want to hear about messages while Hubbub is closed. Signing out ends it.
create table push_subscriptions (
    session_id uuid primary key references sessions on delete cascade,
    -- Where the browser's maker takes notes for it.
    endpoint   text not null unique,
    -- With these two a note is sealed, so that only this browser can read it.
    p256dh     bytea not null,
    auth       bytea not null,
    lang       text not null,
    created_at timestamptz not null default now()
);

-- Messages that may still have to wake somebody up. Whichever server takes one off the list passes it on.
create table push_queue (
    message_id uuid primary key references messages on delete cascade,
    created_at timestamptz not null default now()
);
