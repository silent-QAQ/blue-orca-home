CREATE TABLE frontier_budget_config (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    daily_limit bigint NOT NULL CHECK (daily_limit > 0),
    single_limit bigint NOT NULL CHECK (single_limit > 0 AND single_limit <= daily_limit)
);

INSERT INTO frontier_budget_config(singleton, daily_limit, single_limit)
VALUES (true, 5000, 3000);

CREATE TABLE frontier_daily_budget (
    resident text NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    budget_day date NOT NULL,
    spent bigint NOT NULL CHECK (spent >= 0),
    PRIMARY KEY (resident, budget_day)
);

INSERT INTO game_schema VALUES (48);
