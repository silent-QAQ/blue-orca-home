SELECT jsonb_build_object('id',p.id,'name',p.display_name,'bio',p.bio,'exterior',(SELECT cells
 FROM designs
 WHERE player=p.id
   AND layer=3
 ORDER BY revision DESC LIMIT 1),'world',w.id,'town',w.name,'x',x,'y',y,'ox',ox,'oy',oy,'coins',balance,'farm',farm,'now',floor(extract(epoch from now())),
 'avatar',p.avatar,'sprite',p.sprite,'admin',EXISTS(SELECT FROM admins WHERE player=p.id),'visits',p.visits,
 'bounty_earned',bounty_earned(p.id,now()),
 'room',CASE WHEN allowed_visit(p.id,p.inside) THEN jsonb_build_object('owner',p.inside,'x',p.ix,'y',p.iy,'layer',p.floor_no,
 'cells',(SELECT cells FROM designs WHERE player=p.inside AND layer=p.floor_no ORDER BY revision DESC LIMIT 1),
 'objects',(SELECT jsonb_agg(f) FROM furniture f WHERE owner=p.inside AND layer=p.floor_no)) END,
 'unread',(SELECT count(*) FROM posts m JOIN relations f ON f.player=m.target AND f.other=m.sender AND NOT m.hidden
           WHERE m.channel='dm' AND m.target=p.id AND NOT m.seen AND f.status='friend'),
 'inbox',(SELECT jsonb_agg(n)
 FROM (SELECT i.id,i.subject,i.message,a.display_name AS actor
 FROM inbox i JOIN players a ON a.id=i.actor
 WHERE i.owner=p.id
   AND NOT i.seen
 ORDER BY i.id ASC LIMIT 50) n),
 'terrain',(SELECT jsonb_object_agg(concat(t.x,',',t.y),t.tile)
    FROM terrain_overlays t WHERE t.world_id=p.world_id AND t.x BETWEEN p.ox AND p.ox+15 AND t.y BETWEEN p.oy AND p.oy+15),
 'costs',(SELECT jsonb_object_agg(concat(source,',',dest),price) FROM terrain_cost),
 'economy',(SELECT to_jsonb(e)
 FROM economy e),
 'ledger',(SELECT jsonb_agg(l)
 FROM (SELECT reason,delta,balance
 FROM ledger
 WHERE player=p.id
 ORDER BY id DESC LIMIT 10) l),
 'near',(SELECT jsonb_agg(q)
 FROM (SELECT a.id,a.display_name AS name,a.x,a.y,a.ox,a.oy,
 CASE WHEN NOT a.suspended AND NOT p.suspended AND NOT EXISTS (
   SELECT FROM relations WHERE status='blocked' AND
    ((player=p.id AND other=a.id) OR (player=a.id AND other=p.id))
 ) THEN a.sprite END AS sprite,(SELECT cells
 FROM designs
 WHERE player=a.id
   AND layer=3
 ORDER BY revision DESC LIMIT 1) AS exterior,a.farm->'fields' AS fields,a.inside IS NULL AND a.last_seen>now()-interval '30 seconds' AS online
 FROM players a
 WHERE a.world_id=p.world_id
   AND a.id<>p.id
   AND ((abs(a.x-p.x)<32
   AND abs(a.y-p.y)<18
   AND a.last_seen>now()-interval '30 seconds') OR (abs(a.ox-p.x)<48
   AND abs(a.oy-p.y)<34)) LIMIT 100) q))
 FROM players p JOIN worlds w ON p.world_id=w.id
 WHERE p.id=$1
