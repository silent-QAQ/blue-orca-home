ALTER TABLE frontier_commissions
    ADD COLUMN plan_id text REFERENCES frontier_production_plans,
    ADD COLUMN plan_snapshot jsonb,
    ADD CONSTRAINT frontier_commission_plan_snapshot_object
        CHECK(plan_snapshot IS NULL OR jsonb_typeof(plan_snapshot)='object'),
    ADD CONSTRAINT frontier_commission_plan_reference
        CHECK((plan_id IS NULL)=(plan_snapshot IS NULL));

CREATE INDEX frontier_commission_plan ON frontier_commissions(plan_id) WHERE plan_id IS NOT NULL;

INSERT INTO game_schema VALUES(44);
