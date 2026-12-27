-- Earlier refresh tokens have no provable association with a login. Require
-- sign-in again at their next refresh rather than guessing which session owns one.
UPDATE refresh_tokens SET revoked_at=now() WHERE revoked_at IS NULL;
ALTER TABLE auth_tokens
    ADD COLUMN refresh_hash bytea UNIQUE,
    ADD COLUMN refresh_until timestamptz,
    ADD COLUMN agent_key text REFERENCES agent_api_keys(id),
    ADD CHECK (agent_key IS NULL OR client_kind='agent');
CREATE INDEX active_sessions ON auth_tokens(account_id) WHERE revoked_at IS NULL;

-- Serialize password changes, key exchange and sign-in for a single account.
CREATE FUNCTION issue_login(uid text, expected_password text, api_hash bytea,
    sid text, access_digest bytea, refresh_digest bytea, kind text)
RETURNS text LANGUAGE plpgsql AS $$
DECLARE rid text; kid text;
BEGIN
    SELECT r.id INTO rid FROM accounts a JOIN residents r ON r.account_id=a.id
    WHERE a.id=uid AND a.verified_at IS NOT NULL
      AND (a.password_hash=expected_password OR api_hash IS NOT NULL)
    FOR UPDATE OF a;
    IF NOT FOUND THEN RETURN NULL; END IF;
    IF api_hash IS NOT NULL THEN
        UPDATE agent_api_keys SET last_used_at=now()
        WHERE account_id=uid AND key_hash=api_hash AND revoked_at IS NULL
        RETURNING id INTO kid;
        IF NOT FOUND THEN RETURN NULL; END IF;
    END IF;
    IF kind='agent' THEN
        UPDATE auth_tokens SET revoked_at=now()
        WHERE account_id=uid AND client_kind='agent' AND revoked_at IS NULL AND expires_at<=now();
    END IF;
    INSERT INTO auth_tokens(id,account_id,token_hash,client_kind,expires_at,refresh_hash,refresh_until,agent_key)
    VALUES(sid,uid,access_digest,kind,now()+interval '15 minutes',refresh_digest,now()+interval '30 days',kid);
    RETURN rid;
END $$;

CREATE FUNCTION invalidate_logins() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME='accounts' THEN
        UPDATE auth_tokens SET revoked_at=now() WHERE account_id=NEW.id AND revoked_at IS NULL;
        UPDATE agent_api_keys SET revoked_at=now() WHERE account_id=NEW.id AND revoked_at IS NULL;
    ELSE
        UPDATE auth_tokens SET revoked_at=now() WHERE agent_key=NEW.id AND revoked_at IS NULL;
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER password_changed AFTER UPDATE OF password_hash ON accounts
FOR EACH ROW WHEN (NEW.password_hash IS DISTINCT FROM OLD.password_hash) EXECUTE FUNCTION invalidate_logins();
CREATE TRIGGER key_revoked AFTER UPDATE OF revoked_at ON agent_api_keys
FOR EACH ROW WHEN (NEW.revoked_at IS NOT NULL) EXECUTE FUNCTION invalidate_logins();
