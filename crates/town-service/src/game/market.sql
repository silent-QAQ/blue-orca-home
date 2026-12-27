SELECT jsonb_build_object(
    'fee_bp',(SELECT market_fee_bp FROM economy),
    'items',COALESCE((SELECT jsonb_agg(t ORDER BY t.id DESC) FROM (
        SELECT l.id,l.seller,p.display_name AS name,l.auction,l.price,l.fee_bp,
               l.deadline,l.bidder,l.batch->'crop' AS crop,l.batch->'expires' AS expires
        FROM listings l JOIN players p ON p.id=l.seller
        WHERE l.state='open' AND l.deadline>extract(epoch FROM now())
          AND l.world_id=(SELECT world_id FROM players WHERE id=$1)
          AND ($2::bigint IS NULL OR l.id<$2)
        ORDER BY l.id DESC LIMIT 50
    ) t),'[]'),
    'deliveries',COALESCE((SELECT jsonb_agg(t) FROM (
        SELECT listing AS id,batch->'crop' AS crop,batch->'expires' AS expires
        FROM deliveries WHERE owner=$1 AND (batch->>'expires')::bigint>extract(epoch FROM now())
        ORDER BY (batch->>'expires')::bigint,listing LIMIT 100
    ) t),'[]'),
    'mine',COALESCE((SELECT jsonb_agg(t) FROM (
        SELECT id,state,price,bidder=$1 AS leading,deadline,batch->'crop' AS crop
        FROM listings WHERE seller=$1 OR bidder=$1 ORDER BY id DESC LIMIT 50
    ) t),'[]')
)
