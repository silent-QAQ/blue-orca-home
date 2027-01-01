ALTER TABLE field_trips ADD COLUMN queue jsonb NOT NULL DEFAULT '[]'
  CHECK (jsonb_typeof(queue)='array' AND jsonb_array_length(queue)<=9);
INSERT INTO game_schema VALUES(55);
