-- Alloy local store, schema version 8 (time-ordered message access).
--
-- Migrations are append-only; 0001..0007 stay byte-identical because their checksums are
-- recorded in `schema_migrations`.

-- Newest-first over every chat, for the opt-in message mirror. `messages` is keyed by
-- `message_id` and indexed by `(chat_id, sent_at DESC, message_id)`, so a global newest-first
-- slice had no ordered access path and sorted the whole table on every call. With this index
-- SQLite walks it in order and stops at the LIMIT.
CREATE INDEX idx_messages_mirror_time
    ON messages (sent_at DESC, message_id DESC);
