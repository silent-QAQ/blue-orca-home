-- One private suggestion per lease, with a non-reused ID to disambiguate
-- successive requests for the same goal.
CREATE SEQUENCE frontier_suggestion_ids AS bigint;
ALTER TABLE resident_control
    ADD COLUMN suggestion_id bigint,
    ADD COLUMN suggestion_goal text CHECK (suggestion_goal IN ('auto','home','farm','earn','rest')),
    ADD COLUMN suggestion_decision text CHECK (suggestion_decision IN ('pending','accepted','deferred','declined')),
    ADD COLUMN agent_reason text NOT NULL DEFAULT '' CHECK (length(agent_reason)<=160),
    ADD CHECK (
        (suggestion_id IS NULL AND suggestion_goal IS NULL AND suggestion_decision IS NULL)
        OR (mode='agent' AND suggestion_id>0 AND suggestion_id IS NOT NULL
            AND suggestion_goal IS NOT NULL AND suggestion_decision IS NOT NULL)
    );

CREATE FUNCTION frontier_clear_suggestion() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.suggestion_id:=NULL;
    NEW.suggestion_goal:=NULL;
    NEW.suggestion_decision:=NULL;
    NEW.agent_reason:='';
    RETURN NEW;
END $$;
CREATE TRIGGER clear_lease_advice BEFORE UPDATE ON resident_control
    FOR EACH ROW WHEN (OLD.epoch IS DISTINCT FROM NEW.epoch
        OR OLD.client_id IS DISTINCT FROM NEW.client_id OR NEW.mode<>'agent')
    EXECUTE FUNCTION frontier_clear_suggestion();
INSERT INTO game_schema VALUES(53);
