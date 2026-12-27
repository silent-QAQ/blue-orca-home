SELECT jsonb_build_object('id',a.id,'name',a.display_name,'avatar',a.avatar,'bio',a.bio,'status',CASE WHEN mine.status IS NOT NULL THEN mine.status WHEN theirs.status='requested' THEN 'incoming' END, 'unread',(SELECT count(*)
 FROM posts
 WHERE channel='dm'
   AND sender=a.id
   AND target=$1
   AND NOT hidden
   AND NOT seen
   AND mine.status='friend'))
 FROM players a
 LEFT JOIN relations mine ON mine.player=$1
   AND mine.other=a.id
 LEFT JOIN relations theirs ON theirs.player=a.id
   AND theirs.other=$1
 WHERE a.id<>$1
   AND theirs.status IS DISTINCT FROM 'blocked'
 ORDER BY (mine.status IS NOT NULL OR theirs.status IS NOT NULL) DESC,a.last_seen DESC,a.id LIMIT 200
