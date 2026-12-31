-- Large files arrive in parts, so that a lost connection costs one part and not everything.

-- What the bucket calls the unfinished file.
alter table files add column upload text;

create table file_parts (
    file_id uuid not null references files on delete cascade,
    number  integer not null,
    -- What the bucket calls this part. It wants to hear all of them again at the end.
    tag     text not null,
    primary key (file_id, number)
);
