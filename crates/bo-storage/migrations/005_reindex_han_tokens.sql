-- The old tokenizer omitted individual Han characters inside phrases.
-- Rebuild only derived data, lazily per session on its next search or commit.
DELETE FROM messages_fts;
DELETE FROM chat_unindexed;
INSERT INTO chat_unindexed(message_id, session_id)
SELECT id, session_id FROM messages WHERE type = 'message';
