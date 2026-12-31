-- Every new message brings a chat back from the archive. This finds those few people without looking at every member.
create index chat_members_archived on chat_members (chat_id) where archived;
