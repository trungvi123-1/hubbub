-- Voice messages are recorded right in the app.

alter table files drop constraint files_kind_check;
alter table files add constraint files_kind_check check (kind in ('photo', 'file', 'avatar', 'voice'));

-- How long it is and how loud over time, so that it can be drawn before anyone loads it.
alter table files add column voice jsonb;
