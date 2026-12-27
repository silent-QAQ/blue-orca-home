ALTER TABLE town_files DROP CONSTRAINT town_files_kind_check;
ALTER TABLE town_files ADD CONSTRAINT town_files_kind_check
 CHECK(kind IN ('avatar','attachment','sprite'));
ALTER TABLE players ADD COLUMN sprite text REFERENCES town_files;
INSERT INTO game_schema VALUES(10);
