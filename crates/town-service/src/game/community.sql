WITH self AS (SELECT p.id,p.world_id,p.visits,m.guild,m.role,$3::boolean AND EXISTS(SELECT FROM admins WHERE player=p.id) AS admin
 FROM players p LEFT JOIN membership m ON m.player=p.id WHERE p.id=$1 AND NOT p.suspended),
blocked AS (SELECT CASE WHEN player=$1 THEN other ELSE player END AS id
 FROM relations WHERE $1 IN (player,other) AND status='blocked')
SELECT CASE $2::text
WHEN 'guild' THEN jsonb_build_object(
 'groups',(SELECT jsonb_agg(t) FROM (SELECT id,name FROM guilds WHERE world_id=s.world_id ORDER BY id DESC LIMIT 100)t),
 'guild',s.guild,'role',s.role,
 'detail',CASE WHEN s.role<>'pending' THEN (SELECT jsonb_build_object(
 'name',g.name,'funds',g.funds,
 'members',(SELECT jsonb_agg(jsonb_build_object('id',player,'name',display_name,'role',role)) FROM membership JOIN players ON player=id WHERE guild=g.id AND (role<>'pending' OR s.role IN ('owner','officer'))),
 'stock',(SELECT jsonb_agg(item) FROM stock WHERE guild=g.id AND (item->>'expires')::bigint>extract(epoch from now())),
 'goals',(SELECT jsonb_agg(t) FROM (SELECT * FROM goals WHERE guild=g.id ORDER BY done=needed,id DESC LIMIT 100)t),
 'journal',(SELECT jsonb_agg(t) FROM (SELECT j.*,p.display_name AS name FROM journal j LEFT JOIN players p ON p.id=j.actor WHERE guild=g.id ORDER BY j.id DESC LIMIT 50)t))
 FROM guilds g WHERE g.id=s.guild) END)
WHEN 'calendar' THEN jsonb_build_object('items',(SELECT jsonb_agg(t) FROM
 (SELECT m.*,p.display_name AS name FROM meetings m JOIN players p ON p.id=CASE WHEN host=s.id THEN guest ELSE host END
 WHERE s.id IN (host,guest) ORDER BY starts<extract(epoch from now()),abs(starts-extract(epoch from now())) LIMIT 100)t))
WHEN 'forum' THEN jsonb_build_object('items',(SELECT jsonb_agg(t) FROM (
 SELECT f.*,p.display_name AS name,(SELECT count(*) FROM marks WHERE post=f.id AND kind='like') AS likes,
 EXISTS(SELECT FROM marks WHERE post=f.id AND player=s.id AND kind='like') AS liked,
 EXISTS(SELECT FROM marks WHERE post=f.id AND player=s.id AND kind='bookmark') AS saved,
 (SELECT jsonb_agg(c) FROM (SELECT r.id,r.body,b.display_name AS name FROM forum r JOIN players b ON b.id=r.author
 WHERE r.parent=f.id AND NOT r.hidden AND r.author NOT IN (SELECT id FROM blocked) ORDER BY r.id DESC LIMIT 30)c) AS comments
 FROM forum f JOIN players p ON p.id=f.author WHERE p.world_id=s.world_id AND NOT f.hidden AND f.author NOT IN (SELECT id FROM blocked) AND f.parent IS NULL ORDER BY saved DESC,f.id DESC LIMIT 100)t))
WHEN 'school' THEN jsonb_build_object(
 'graduation',(SELECT graduation FROM economy),
 'lessons',(SELECT jsonb_agg(l) FROM (SELECT x.*,p.display_name AS name FROM lessons x JOIN players p ON p.id=CASE WHEN student=s.id THEN mentor ELSE student END WHERE s.id IN (mentor,student) AND state<>'ended')l),
 'rate',(SELECT jsonb_agg(t) FROM (SELECT id,body FROM posts WHERE settled AND sender=s.id AND NOT EXISTS(SELECT FROM ratings WHERE post=posts.id) ORDER BY id DESC LIMIT 50)t),
 'rank',(SELECT jsonb_agg(t) FROM (SELECT p.id,p.display_name AS name,sum(points) AS score FROM merit JOIN players p ON p.id=player WHERE world_id=s.world_id GROUP BY p.id ORDER BY score DESC,p.id LIMIT 50)t))
WHEN 'daily' THEN jsonb_build_object('issues',(SELECT jsonb_agg(t) FROM (SELECT day,summary FROM daily WHERE world_id=s.world_id ORDER BY day DESC LIMIT 7)t),
 'events',(SELECT jsonb_agg(t) FROM (SELECT e.id,e.kind,e.at,p.display_name AS name FROM town_events e JOIN players p ON e.actor=p.id WHERE e.world_id=s.world_id AND e.kind NOT IN ('invite','request_mentor') ORDER BY e.id DESC LIMIT 50)t),
 'unread',(SELECT count(*) FROM inbox WHERE owner=s.id AND NOT seen))
WHEN 'council' THEN jsonb_build_object('admin',s.admin,'items',(SELECT jsonb_agg(t) FROM (
 SELECT p.*,(SELECT count(*) FROM votes WHERE proposal=p.id AND yes) AS yes,
 (SELECT count(*) FROM votes WHERE proposal=p.id AND NOT yes) AS no,
 (SELECT yes FROM votes WHERE proposal=p.id AND voter=s.id) AS choice,
 (SELECT jsonb_agg(d) FROM (SELECT a.body,b.display_name AS name FROM debates a JOIN players b ON b.id=a.author WHERE proposal=p.id ORDER BY a.id DESC LIMIT 30)d) AS discussion
 FROM proposals p WHERE p.world_id=s.world_id OR s.admin ORDER BY outcome='pending' DESC,id DESC LIMIT 100)t))
WHEN 'admin' THEN CASE WHEN s.admin THEN jsonb_build_object(
 'reports',(SELECT jsonb_agg(t) FROM (SELECT r.id,p.body FROM reports r JOIN posts p ON p.id=r.post WHERE NOT resolved ORDER BY r.id LIMIT 100)t),
 'flags',(SELECT jsonb_agg(t) FROM (SELECT r.id,p.body FROM flags r JOIN forum p ON p.id=r.post WHERE NOT resolved ORDER BY r.id LIMIT 100)t),
 'audit',(SELECT jsonb_agg(t) FROM (SELECT * FROM audit ORDER BY id DESC LIMIT 50)t),
 'people',(SELECT jsonb_agg(t) FROM (SELECT id,display_name,suspended FROM players WHERE world_id=s.world_id ORDER BY last_seen DESC LIMIT 100)t))
 END
END FROM self s
