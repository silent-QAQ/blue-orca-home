SELECT coalesce(jsonb_agg(to_jsonb(p) ORDER BY close_at,id),'[]'::jsonb) FROM (
    SELECT 'commission' AS type,c.id,c.recipe,c.plan_id,c.runs,c.fee,c.owner,p.display_name,
           c.venue_id,c.deadline,c.close_at,
           CASE WHEN m.village IS NOT NULL THEN jsonb_build_object(
               'name',v.name,'x',m.x-$3,'y',m.y-$3) END AS location
    FROM frontier_commissions c JOIN players p ON p.id=c.owner
    LEFT JOIN frontier_village_markets m ON m.village=c.venue_id AND m.world_id=c.world_id
    LEFT JOIN frontier_villages v ON v.id=m.village
    WHERE c.world_id=$2 AND c.status='open' AND c.close_at>statement_timestamp()
      AND NOT EXISTS(SELECT FROM relations r WHERE r.status='blocked'
        AND ((r.player=$1 AND r.other=c.owner) OR (r.other=$1 AND r.player=c.owner)))
    ORDER BY c.close_at,c.id LIMIT 32
) p;
