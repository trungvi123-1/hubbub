-- People can sign in with Google.

-- Whoever came with Google has no password, until they set one.
alter table users alter column password_hash drop not null;

create table google_accounts (
    -- What Google calls "sub". It belongs to one person forever, while an e-mail address can change hands.
    subject    text primary key,
    user_id    uuid not null unique references users on delete cascade,
    -- Only shown to the person themselves, so that they recognize the account.
    email      text not null,
    created_at timestamptz not null default now()
);
