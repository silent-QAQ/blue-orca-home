-- Frontier is an explicit cutover. Never infer consent to move existing homes.
LOCK TABLE players IN ACCESS EXCLUSIVE MODE;
DO $$
BEGIN
    IF EXISTS (SELECT FROM players) THEN
        RAISE EXCEPTION 'frontier requires an empty game database; migrate existing homes separately';
    END IF;
END $$;

-- A verified identity can prepare its appearance before entering a world.
-- It has no wallet, position, deeds or grant until the join transaction commits.
CREATE TABLE resident_profiles (
    id text PRIMARY KEY,
    appearance_version integer NOT NULL DEFAULT 0 CHECK (appearance_version >= 0),
    appearance jsonb,
    CHECK (appearance_version > 0 OR appearance IS NULL)
);
ALTER TABLE players
    ALTER COLUMN ox DROP NOT NULL, ALTER COLUMN oy DROP NOT NULL,
    ADD CHECK (ox IS NULL AND oy IS NULL),
    ADD FOREIGN KEY (id) REFERENCES resident_profiles,
    ADD COLUMN birth_tower text NOT NULL,
    ADD COLUMN deeds integer NOT NULL DEFAULT 8 CHECK (deeds >= 0),
    ADD COLUMN revision bigint NOT NULL DEFAULT 1,
    ADD COLUMN view_epoch bigint NOT NULL DEFAULT 1,
    ADD COLUMN home_ready_at timestamptz,
    ADD COLUMN tower_ready_at timestamptz;
ALTER TABLE receipts DROP CONSTRAINT receipts_player_fkey,
    ADD FOREIGN KEY (player) REFERENCES resident_profiles;
ALTER TABLE town_files DROP CONSTRAINT town_files_owner_fkey,
    ADD FOREIGN KEY (owner) REFERENCES resident_profiles;
CREATE TABLE appearance_frames (
    resident text NOT NULL REFERENCES resident_profiles,
    asset text PRIMARY KEY REFERENCES town_files
);
CREATE INDEX appearance_by_resident ON appearance_frames(resident);
UPDATE economy SET starter=200;

CREATE TABLE inventory_batches (
    id text PRIMARY KEY,
    owner text NOT NULL REFERENCES players,
    item text NOT NULL,
    quantity integer NOT NULL CHECK (quantity > 0),
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz,
    source_key text NOT NULL,
    CHECK (expires_at IS NULL OR expires_at > created_at)
);
CREATE INDEX inventory_by_owner ON inventory_batches(owner,expires_at,id);
INSERT INTO game_schema VALUES (11);
