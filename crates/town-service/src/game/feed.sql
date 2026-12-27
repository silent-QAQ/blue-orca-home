SELECT jsonb_build_object('id',m.id,'sender',m.sender,'avatar',a.avatar,'attachment',m.attachment,'name',a.display_name,'text',m.body,'at',floor(extract(epoch from m.created_at)),'seen',m.seen,'closed',m.closed,'reward',m.reward,'worker',m.worker,'settled',m.settled,'worker_name',(SELECT display_name
 FROM players
 WHERE id=m.worker))
 FROM posts m JOIN players a ON a.id=m.sender
 WHERE channel=$2 AND NOT m.hidden
   AND ($4::bigint IS NULL OR m.id>$4)
   AND (channel IN ('hall','help') OR (channel='board'
   AND target=$3) OR (channel='dm'
   AND ((sender=$1
   AND target=$3) OR (sender=$3
   AND target=$1))
   AND EXISTS(SELECT 1 FROM relations
 WHERE player=$1
   AND other=$3
   AND status='friend')))
   AND NOT EXISTS(SELECT 1 FROM relations
 WHERE status='blocked'
   AND ((player=$1
   AND other IN (sender,target)) OR (other=$1
   AND player IN (sender,target))))
 ORDER BY CASE WHEN $4 IS NOT NULL THEN m.id END ASC,m.id DESC LIMIT 50
