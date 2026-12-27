ALTER TABLE resident_control
    ADD COLUMN agent_daily_limit bigint NOT NULL DEFAULT 0 CHECK (agent_daily_limit >= 0),
    ADD COLUMN agent_single_limit bigint NOT NULL DEFAULT 0 CHECK (agent_single_limit >= 0),
    ADD COLUMN agent_min_balance bigint NOT NULL DEFAULT 0 CHECK (agent_min_balance >= 0),
    ADD CHECK (agent_single_limit <= agent_daily_limit);

ALTER TABLE frontier_daily_budget
    ADD COLUMN agent_spent bigint NOT NULL DEFAULT 0 CHECK (agent_spent BETWEEN 0 AND spent);

INSERT INTO game_schema VALUES (49);
