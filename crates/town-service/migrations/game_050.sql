CREATE TABLE frontier_budget_holds (
    kind text NOT NULL CHECK (kind IN ('auction','bounty','commission')),
    reference text NOT NULL,
    resident text NOT NULL REFERENCES players(id) ON DELETE CASCADE,
    budget_day date NOT NULL,
    amount bigint NOT NULL CHECK (amount > 0),
    agent boolean NOT NULL,
    PRIMARY KEY (kind,reference,resident,budget_day,agent)
);
CREATE INDEX frontier_budget_holds_resident ON frontier_budget_holds(resident,budget_day);

-- Historical debits do not record the actor. Count them against both limits
-- until the underlying commitment closes.
INSERT INTO frontier_budget_holds(kind,reference,resident,budget_day,amount,agent)
SELECT 'auction',o.id,o.leader,(l.at AT TIME ZONE 'Asia/Shanghai')::date,
       sum(l.frozen_delta),true
FROM frontier_market_orders o
JOIN frontier_market_bids b ON b.order_id=o.id AND b.bidder=o.leader
 AND b.version>coalesce((SELECT max(other.version) FROM frontier_market_bids other
                          WHERE other.order_id=o.id AND other.bidder<>o.leader),0)
JOIN ledger l ON l.player=b.bidder AND l.key=b.request_key
WHERE o.status='active' AND l.frozen_delta>0
GROUP BY o.id,o.leader,(l.at AT TIME ZONE 'Asia/Shanghai')::date;

INSERT INTO frontier_budget_holds(kind,reference,resident,budget_day,amount,agent)
SELECT 'commission',c.id,c.owner,(l.at AT TIME ZONE 'Asia/Shanghai')::date,c.fee,true
FROM frontier_commissions c JOIN ledger l ON l.player=c.owner AND l.key='commission:'||c.id||':reserve'
WHERE c.status IN ('open','running');

INSERT INTO frontier_budget_holds(kind,reference,resident,budget_day,amount,agent)
SELECT 'bounty',p.id::text,p.sender,(l.at AT TIME ZONE 'Asia/Shanghai')::date,p.reward,true
FROM posts p JOIN ledger l ON l.player=p.sender AND l.key='reserve:'||p.id
WHERE p.channel='help' AND p.reward>0 AND NOT p.closed;

CREATE FUNCTION frontier_budget_carry(who text, day date)
RETURNS TABLE(total bigint, agent_total bigint) LANGUAGE sql STABLE AS $$
    SELECT coalesce(sum(amount),0)::bigint,
           coalesce(sum(amount) FILTER (WHERE agent),0)::bigint
    FROM frontier_budget_holds WHERE resident=who AND budget_day<day
$$;

INSERT INTO game_schema VALUES (50);
