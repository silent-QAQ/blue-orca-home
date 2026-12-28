SELECT jsonb_build_object(
    'server_time',to_char(now() AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.MS"Z"'),
    'weather_changes_at',to_char(to_timestamp((floor(extract(epoch FROM now())/7200)+1)*7200)
        AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.MS"Z"'),
    'resident_id',p.id,'display_name',p.display_name,'bio',p.bio,'revision',p.revision,
    'appearance_version',a.appearance_version,'appearance',a.appearance,
    'birth_tower',p.birth_tower,'view_epoch',p.view_epoch,
    'location',jsonb_build_object('world_id',p.world_id,'x',p.x-$2,'y',p.y-$2),
    'wallet',jsonb_build_object('available_coins',p.balance,'frozen_coins',
        (SELECT coalesce(sum(highest_bid),0) FROM frontier_market_orders
         WHERE leader=p.id AND status='active') + (SELECT coalesce(sum(fee),0) FROM frontier_commissions WHERE owner=p.id AND status IN ('open','running'))),
    'deeds',jsonb_build_object('total',p.deeds,'available',greatest(0,p.deeds-land.used),'reserved',land.reserved),
    'fields',land.fields,
    'food_effect',(SELECT jsonb_build_object('item',item,'expires_at',expires_at) FROM frontier_food_effects WHERE resident=p.id AND expires_at>statement_timestamp()),
    'vehicle',(SELECT jsonb_build_object('item',item,'equipped_at',equipped_at)
        FROM frontier_vehicle_state WHERE owner=p.id),
    'farm_events',coalesce((SELECT jsonb_agg(e ORDER BY e.id DESC) FROM
        (SELECT id,x-$2 AS x,y-$2 AS y,event,at_ms FROM farm_events
         WHERE owner=p.id ORDER BY id DESC LIMIT 20) e),'[]'::jsonb),
    'home',(SELECT jsonb_build_object('cx',cx-$2,'cy',cy-$2,'level',level,
        'size',4+2*level,'interior_size',8+4*level,'door_x',door_x-$2,'door_y',door_y-$2,
        'legacy_f3',level=6 AND EXISTS(SELECT FROM home_canvas_revisions WHERE owner=p.id AND layer='f3'))
        FROM frontier_homes WHERE owner=p.id),'village',frontier_village_info(p.id,$2),
    'residence',(SELECT jsonb_build_object('owner',owner,'door_x',door_x-$2,'door_y',door_y-$2)
        FROM frontier_homes WHERE owner=frontier_residence(p.id,rental_ms())),
    'work',coalesce((SELECT jsonb_build_object('work_id',work_id,'item',item,'x',x-$2,'y',y-$2,
        'generation',generation,'duration_ms',duration_ms,'finish_at',finish_at)
        FROM gather_nodes WHERE worker=p.id),site.task,
        (SELECT jsonb_build_object('type','work.fish','work_id',work_id,'item','fish','x',x-$2,'y',y-$2,
            'duration_ms',duration_ms,'weather',weather,'finish_at',finish_at) FROM frontier_fishing_jobs WHERE worker=p.id)),
    'skills',coalesce((SELECT jsonb_object_agg(profession,jsonb_build_object(
        'worked_ms',worked_ms,'xp',worked_ms/60000,'level',gather_level(worked_ms)))
        FROM gathering_skills WHERE owner=p.id),'{}'::jsonb)
        || jsonb_build_object('farming',jsonb_build_object('xp',p.farming_xp,'level',gather_level(p.farming_xp*60000))),
    'cooldowns',jsonb_build_object(
        'home_ready_at',to_char(p.home_ready_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.MS"Z"'),
        'tower_ready_at',to_char(p.tower_ready_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.MS"Z"')),
    'inventory',coalesce((SELECT jsonb_agg(jsonb_build_object(
        'id',b.id,'item',b.item,'quantity',b.quantity,'expires_at',b.expires_at)
        ORDER BY b.expires_at,b.id) FROM inventory_batches b
        WHERE b.owner=p.id AND (b.expires_at IS NULL OR b.expires_at>now())),'[]'::jsonb),
    'inventory_capacity',frontier_inventory_limit(p.id)
        + CASE WHEN EXISTS(SELECT FROM frontier_vehicle_state WHERE owner=p.id AND item='levitating_cart')
            THEN 1 ELSE 0 END,
    'allowed_actions',jsonb_build_array('appearance.publish','move.step','move.teleport','food.eat')
        || CASE WHEN EXISTS(SELECT FROM frontier_vehicle_state WHERE owner=p.id)
            THEN '["vehicle.pack"]'::jsonb
            WHEN EXISTS(SELECT FROM inventory_batches WHERE owner=p.id
                AND item IN ('rune_ferry','levitating_cart')
                AND (expires_at IS NULL OR expires_at>statement_timestamp()))
            THEN '["vehicle.mount"]'::jsonb ELSE '[]'::jsonb END
        || CASE WHEN site.task IS NOT NULL OR EXISTS(SELECT FROM gather_nodes WHERE worker=p.id) OR EXISTS(SELECT FROM frontier_fishing_jobs WHERE worker=p.id) THEN '["work.stop"]'::jsonb
            ELSE '["work.gather","work.fish","farm.ditch","farm.fill","farm.release","farm.sow","farm.harvest","farm.abandon"]'::jsonb
                || CASE WHEN land.used<p.deeds THEN '["farm.till"]'::jsonb ELSE '[]'::jsonb END
                || CASE WHEN EXISTS(SELECT FROM frontier_homes WHERE owner=p.id) THEN '[]'::jsonb ELSE '["home.build"]'::jsonb END END
),p.x,p.y,w.seed,floor(extract(epoch FROM now())/7200)::int,floor(extract(epoch FROM now())*1000)::bigint,p.inside IS NULL
FROM players p JOIN resident_profiles a ON a.id=p.id JOIN worlds w ON w.id=p.world_id
LEFT JOIN LATERAL (
    SELECT jsonb_build_object('work_id',job,'type',CASE WHEN ditch THEN 'farm.ditch' ELSE 'farm.till' END,
        'x',x-$2,'y',y-$2,'duration_ms',coalesce(duration_ms,CASE WHEN ditch THEN 60000 ELSE 180000 END),
        'finish_at',finish_at) AS task FROM farm_cells WHERE owner=p.id AND job IS NOT NULL
) site ON true
CROSS JOIN LATERAL (
    SELECT count(*) AS used,count(job) AS reserved,coalesce(jsonb_agg(jsonb_build_object(
        'x',x-$2,'y',y-$2,'wet',wet,'plant',plant) ORDER BY y,x) FILTER(WHERE job IS NULL),'[]'::jsonb) AS fields
    FROM farm_cells WHERE owner=p.id AND NOT ditch
) land
WHERE p.id=$1 AND NOT p.suspended
