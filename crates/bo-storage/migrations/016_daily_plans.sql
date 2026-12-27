ALTER TABLE agent_plans ADD COLUMN daily_time TEXT;
ALTER TABLE agent_plans ADD COLUMN daily_zone TEXT
 CHECK ((daily_time IS NULL) = (daily_zone IS NULL));
