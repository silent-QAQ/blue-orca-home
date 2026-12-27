-- Retire physical rooms without modifying any canvas revisions.
UPDATE players p
SET x=coalesce(h.door_x,p.x), y=coalesce(h.door_y,p.y),
    inside=NULL, floor_no=0, ix=16, iy=16,
    revision=p.revision+1, view_epoch=p.view_epoch+1
FROM players old
LEFT JOIN frontier_homes h ON h.owner=old.inside AND h.world_id=old.world_id
WHERE p.id=old.id AND old.inside IS NOT NULL;

INSERT INTO game_schema VALUES(22);
