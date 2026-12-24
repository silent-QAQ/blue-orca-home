-- Used by both migration 009 and v8 backup restore. Keep manual connections
-- to the same host and providers repurposed for a different endpoint.
CREATE TEMP VIEW retired_relay AS
SELECT id FROM providers WHERE id = 'dafeiyu_account'
  AND base_url IN ('https://api.mcour.homes:26555/v1', 'https://api.dafeiyu.bond/v1');

WITH retired_models AS (SELECT id FROM models WHERE provider_id IN retired_relay)
DELETE FROM app_settings WHERE key IN (
    SELECT 'model_profile:' || id FROM retired_models
    UNION ALL SELECT 'model_compatibility:' || id FROM retired_models
);
-- Foreign keys remove only this provider's models and bindings.
DELETE FROM providers WHERE id IN retired_relay;
DROP VIEW temp.retired_relay;
