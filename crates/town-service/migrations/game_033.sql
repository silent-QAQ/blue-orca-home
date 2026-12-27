CREATE TABLE frontier_village_motions (
    id text PRIMARY KEY,
    village text NOT NULL REFERENCES frontier_villages,
    author text NOT NULL REFERENCES players,
    title text NOT NULL CHECK(char_length(title) BETWEEN 1 AND 80),
    body text NOT NULL CHECK(char_length(body) BETWEEN 1 AND 1200),
    created_at timestamptz NOT NULL,
    closes_at timestamptz NOT NULL CHECK(closes_at>created_at),
    cancelled_at timestamptz CHECK(cancelled_at<closes_at)
);
CREATE INDEX frontier_village_motions_recent ON frontier_village_motions(village,created_at DESC,id);
CREATE INDEX frontier_village_motions_open ON frontier_village_motions(village,closes_at) WHERE cancelled_at IS NULL;
CREATE TABLE frontier_village_ballots (
    motion text REFERENCES frontier_village_motions,
    resident text REFERENCES players,
    approve boolean,
    PRIMARY KEY(motion,resident)
);

CREATE FUNCTION village_motion_board(v_id text, who text) RETURNS jsonb LANGUAGE sql STABLE AS $$
    SELECT coalesce(jsonb_agg(to_jsonb(entry) ORDER BY entry.created_at DESC,entry.id),'[]'::jsonb)
    FROM (
        SELECT m.id,m.author,m.title,m.body,m.created_at,m.closes_at,m.cancelled_at,
          tally.electorate,tally.yes,tally.no,tally.eligible,tally.my_vote,
          CASE WHEN m.cancelled_at IS NOT NULL THEN 'cancelled'
               WHEN m.closes_at>statement_timestamp() THEN 'open'
               WHEN tally.yes>tally.electorate/2 THEN 'passed' ELSE 'rejected' END AS status
        FROM (
            (SELECT * FROM frontier_village_motions WHERE village=v_id AND cancelled_at IS NULL
             AND closes_at>statement_timestamp() ORDER BY created_at DESC,id LIMIT 3)
            UNION ALL
            (SELECT * FROM frontier_village_motions WHERE village=v_id AND (cancelled_at IS NOT NULL
             OR closes_at<=statement_timestamp()) ORDER BY created_at DESC,id LIMIT 20)
        ) m CROSS JOIN LATERAL (
            SELECT count(*) AS electorate,count(*) FILTER(WHERE b.approve) AS yes,
                count(*) FILTER(WHERE NOT b.approve) AS no,
                coalesce(bool_or(b.resident=who),false) AS eligible,
                bool_or(b.approve) FILTER(WHERE b.resident=who) AS my_vote
            FROM frontier_village_ballots b WHERE b.motion=m.id
        ) tally
    ) entry
$$;
INSERT INTO game_schema VALUES(33);
