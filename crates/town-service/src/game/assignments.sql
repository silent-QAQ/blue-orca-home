SELECT jsonb_build_object(
    'id',a.id,'owner',a.owner,'helper',a.helper,'owner_name',o.display_name,
    'helper_name',h.display_name,'layer',a.layer,'revision',a.base_revision,
    'expires',a.expires,'state',a.state,'proposal',a.proposal,
    'world',o.world_id,'ox',o.ox,'oy',o.oy,
    'fields',CASE WHEN a.layer IS NULL THEN o.farm->'fields' END,
    'original',CASE WHEN a.layer IS NOT NULL THEN d.cells END,
    'collected',(SELECT count(*) FROM delegated_harvest WHERE assignment=a.id)
)
FROM assignments a JOIN players o ON o.id=a.owner JOIN players h ON h.id=a.helper
JOIN relations r ON r.player=a.owner AND r.other=a.helper AND r.status='friend'
LEFT JOIN designs d ON d.player=a.owner AND d.layer=a.layer AND d.revision=a.base_revision
WHERE (a.owner=$1 OR a.helper=$1) AND a.state IN ('open','submitted')
    AND a.expires>floor(extract(epoch FROM now()))::bigint
ORDER BY a.id DESC LIMIT 26
