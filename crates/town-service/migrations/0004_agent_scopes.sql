ALTER TABLE agent_api_keys ADD COLUMN scopes text[] NOT NULL DEFAULT
    ARRAY['observe','work','market','housing','organization','social','creative'],
    ADD CONSTRAINT valid_agent_scopes CHECK (
        scopes @> ARRAY['observe'] AND
        scopes <@ ARRAY['observe','work','market','housing','organization','social','creative']
    );
