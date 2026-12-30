//! Durable, resident-scoped activity snapshot for headless clients.
use super::{Game, Reply, busy, conflict};
use axum::{
    Json,
    extract::{State, WebSocketUpgrade, ws::Message},
    http::HeaderMap,
    response::Response,
};
use serde_json::Value;
use std::time::Duration;

pub(super) async fn read(State(game): State<Game>, headers: HeaderMap) -> Reply {
    let player = game.player(&headers).await?;
    let mut connection = game.pool.get().await.map_err(busy)?;
    let tx = connection.transaction().await.map_err(busy)?;
    super::lock_profile(&tx, &player.id).await?;
    super::work::finish(&tx, &player.id).await?;
    let row = tx
        .query_opt(
            r#"
            WITH resident AS (
                SELECT p.id,p.revision,w.seed,p.world_id FROM players p
                JOIN worlds w ON w.id=p.world_id
                WHERE p.id=$1 AND p.inside IS NULL
            ), tasks AS (
                SELECT 'gathering'::text AS kind,n.work_id AS id,'running'::text AS status,
                       n.finish_at AS wake_at,NULL::text AS venue_id,NULL::text AS item,
                       jsonb_build_object('x',n.x-5000,'y',n.y-5000,'item',n.item) AS details,
                       NULL::jsonb AS next_action
                FROM gather_nodes n WHERE n.worker=$1
                UNION ALL
                SELECT 'farm_work',f.job,'running',f.finish_at,NULL,NULL,
                       jsonb_build_object('x',f.x-5000,'y',f.y-5000,'ditch',f.ditch),
                       NULL::jsonb
                FROM farm_cells f WHERE f.owner=$1 AND f.job IS NOT NULL
                UNION ALL
                SELECT 'crop',f.x::text||':'||f.y::text,
                       CASE
                         WHEN (f.plant->>'units')::bigint >= (f.plant->>'grow_ms')::bigint*100
                           THEN 'ready'
                         WHEN (f.plant->>'needs_water')::boolean<>f.wet
                           THEN CASE WHEN f.wet THEN 'flooded' ELSE 'needs_water' END
                         ELSE 'growing'
                       END,
                       CASE WHEN (f.plant->>'needs_water')::boolean=f.wet
                         THEN statement_timestamp() +
                           greatest(1,ceil(greatest(0,
                             (f.plant->>'grow_ms')::numeric*100
                             - (f.plant->>'units')::numeric
                             - greatest(0,extract(epoch FROM statement_timestamp()
                                 - to_timestamp((f.plant->>'last_ms')::double precision/1000))*1000)
                               *(100+2*(f.plant->>'level')::numeric)
                           ) / greatest(1,(100+2*(f.plant->>'level')::numeric)*1.1))::bigint)
                           * interval '1 millisecond'
                       END,
                       NULL,NULL,jsonb_build_object(
                         'x',f.x-5000,'y',f.y-5000,'crop',(f.plant->>'crop')::integer,
                         'wet',f.wet,'needs_water',(f.plant->>'needs_water')::boolean,
                         '_plant',f.plant),
                       CASE WHEN (f.plant->>'units')::bigint >=
                                      (f.plant->>'grow_ms')::bigint*100
                         THEN jsonb_build_object('type','farm.harvest',
                             'args',jsonb_build_object('x',f.x-5000,'y',f.y-5000))
                       END
                FROM farm_cells f WHERE f.owner=$1 AND f.plant IS NOT NULL
                UNION ALL
                SELECT 'fishing',j.work_id,'running',j.finish_at,NULL,'fish',
                       jsonb_build_object('x',j.x-5000,'y',j.y-5000,'weather',j.weather),
                       NULL::jsonb
                FROM frontier_fishing_jobs j WHERE j.worker=$1
                UNION ALL
                SELECT 'processing',j.id,
                       CASE WHEN j.settled THEN 'ready' ELSE 'running' END,
                       j.finishes_at,j.venue_id,j.item,
                       jsonb_build_object('expires_at',j.expires_at),
                       CASE WHEN j.settled THEN jsonb_build_object(
                           'type','processing.claim','args',jsonb_build_object(
                               'venue_id',j.venue_id,'job_id',j.id)) END
                FROM frontier_processing_jobs j
                WHERE j.owner=$1 AND j.world_id=(SELECT world_id FROM resident) AND j.claimed_at IS NULL
                  AND (j.expires_at IS NULL OR j.expires_at>statement_timestamp())
                UNION ALL
                SELECT 'production',j.id,
                       CASE WHEN j.settled THEN 'ready' ELSE 'running' END,
                       j.finishes_at,j.venue_id,j.output_item,
                       jsonb_build_object('quantity',j.quantity,'plan_id',j.plan_id,
                                          'expires_at',j.expires_at),
                       CASE WHEN j.settled THEN jsonb_build_object(
                           'type','production.claim','args',jsonb_build_object(
                               'venue_id',j.venue_id,'job_id',j.id)) END
                FROM frontier_production_jobs j
                WHERE j.owner=$1 AND j.world_id=(SELECT world_id FROM resident) AND j.claimed_at IS NULL
                  AND (j.expires_at IS NULL OR j.expires_at>statement_timestamp())
                UNION ALL
                SELECT CASE WHEN c.worker=$1 THEN 'commission_work' ELSE 'commission' END,
                       c.id,c.status,
                       CASE WHEN c.status='running' THEN c.finishes_at
                            WHEN c.status='open' THEN c.close_at
                            WHEN c.status='done' THEN c.deadline END,
                       c.venue_id,c.recipe,
                       jsonb_build_object('role',CASE WHEN c.worker=$1 THEN 'worker' ELSE 'owner' END,
                                          'runs',c.runs,'fee',c.fee,'deadline',c.deadline,
                                          'lots',CASE WHEN c.status='done' THEN (c.runs+9)/10
                                                      WHEN c.status='refunded' THEN refund.lots END,
                                          'expires_at',CASE WHEN c.status='done'
                                              THEN c.finishes_at+make_interval(hours=>c.shelf_hours)
                                              WHEN c.status='refunded' THEN refund.expiry END),
                       CASE WHEN c.status IN ('done','refunded') AND c.owner=$1 THEN jsonb_build_object(
                           'type','commission.claim','args',jsonb_build_object('id',c.id)) END
                FROM frontier_commissions c
                LEFT JOIN LATERAL (
                    SELECT count(*) AS lots,min(m.expires_at) AS expiry
                    FROM frontier_commission_materials m
                    WHERE c.status='refunded' AND m.commission=c.id
                      AND (m.expires_at IS NULL OR m.expires_at>statement_timestamp())
                ) refund ON true
                WHERE c.world_id=(SELECT world_id FROM resident) AND (
                    (c.owner=$1 AND c.claimed_at IS NULL AND (
                        c.status IN ('open','running')
                        OR (c.status='done' AND (c.shelf_hours IS NULL OR
                            c.finishes_at+make_interval(hours=>c.shelf_hours)>statement_timestamp()))
                        OR (c.status='refunded' AND refund.lots>0)))
                    OR (c.worker=$1 AND c.status='running'))
                UNION ALL
                -- Only personal entitlements. Read the actual lots again at the venue.
                SELECT 'market_pickup',o.id,'ready',NULL,o.venue_id,o.item,
                       jsonb_build_object('expires_at',min(l.expires_at),'outcome',o.status,
                                          'quantity',sum(l.quantity-l.claimed-l.spoiled)),NULL::jsonb
                FROM frontier_market_orders o JOIN frontier_market_lots l ON l.order_id=o.id
                WHERE o.world_id=(SELECT world_id FROM resident) AND o.status<>'active'
                  AND coalesce(o.buyer,o.seller)=$1 AND l.quantity>l.claimed+l.spoiled
                  AND (l.expires_at IS NULL OR l.expires_at>statement_timestamp())
                GROUP BY o.id,o.venue_id,o.item,o.status
                UNION ALL
                SELECT 'livestock',l.round_id,
                       CASE WHEN l.expires_at<=statement_timestamp() THEN 'expired'
                            WHEN l.finishes_at<=statement_timestamp() THEN 'ready'
                            ELSE 'running' END,
                       l.finishes_at,NULL,l.item,
                       jsonb_build_object('kind',l.kind,'quantity',l.quantity,
                                          'expires_at',l.expires_at),
                       CASE WHEN l.finishes_at<=statement_timestamp()
                                  AND l.expires_at>statement_timestamp()
                            THEN jsonb_build_object('type','livestock.claim',
                                'args',jsonb_build_object('kind',l.kind,'round_id',l.round_id))
                       END
                FROM frontier_livestock l WHERE l.owner=$1 AND l.round_id IS NOT NULL
                  AND l.expires_at>statement_timestamp()
                UNION ALL
                SELECT 'home_construction',j.id,'running',to_timestamp(j.due_ms/1000.0),
                       NULL,NULL,jsonb_build_object('role',CASE WHEN j.owner=$1 THEN 'owner' ELSE 'helper' END,
                                                    'level',j.level,'remaining',j.remaining),
                       NULL::jsonb
                FROM home_projects j
                WHERE j.completed_ms IS NULL AND (j.owner=$1 OR EXISTS(
                    SELECT 1 FROM home_helpers h WHERE h.project=j.id
                      AND h.worker=$1 AND h.left_ms IS NULL))
                UNION ALL
                SELECT 'public_construction',p.id,'running',to_timestamp(p.due_ms/1000.0),
                       NULL,NULL,jsonb_build_object('kind',p.kind,'level',p.level,
                                                    'remaining',p.remaining),
                       NULL::jsonb
                FROM frontier_public_projects p
                WHERE p.remaining>0 AND EXISTS(
                    SELECT 1 FROM frontier_public_helpers h WHERE h.project=p.id
                      AND h.worker=$1 AND h.left_ms IS NULL)
            )
            SELECT r.revision,
                   to_char(statement_timestamp() AT TIME ZONE 'UTC',
                       'YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') AS server_time,
                   coalesce((SELECT jsonb_agg(jsonb_build_object(
                       'kind',t.kind,'id',t.id,'status',t.status,'wake_at',t.wake_at,
                       'venue_id',t.venue_id,'item',t.item,'details',t.details,
                       'next_action',t.next_action)
                       ORDER BY t.wake_at NULLS LAST,t.kind,t.id)
                       FROM tasks t),'[]'::jsonb) AS tasks,
                   coalesce((SELECT to_jsonb(min(t.wake_at))
                             FROM tasks t WHERE t.status IN ('running','open','growing')),
                            'null'::jsonb) AS next_wake_at,
                   floor(extract(epoch FROM statement_timestamp())*1000)::bigint AS now_ms,
                   r.seed
            FROM resident r
            "#,
            &[&player.id],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NOT_JOINED", "请先进入世界"))?;
    let server_time: String = row.get(1);
    let mut tasks: Value = row.get(2);
    let now_ms: i64 = row.get(4);
    let seed: i64 = row.get(5);
    let mut crop_ready = false;
    if let Some(items) = tasks.as_array_mut() {
        for task in items {
            if task["kind"] != "crop" {
                continue;
            }
            let (wet, plant, x, y) = {
                let details = task["details"]
                    .as_object_mut()
                    .ok_or_else(|| busy("crop task details"))?;
                (
                    details
                        .get("wet")
                        .and_then(Value::as_bool)
                        .ok_or_else(|| busy("crop task water state"))?,
                    details
                        .remove("_plant")
                        .ok_or_else(|| busy("crop task plant state"))?,
                    details
                        .get("x")
                        .and_then(Value::as_i64)
                        .ok_or_else(|| busy("crop task x"))?,
                    details
                        .get("y")
                        .and_then(Value::as_i64)
                        .ok_or_else(|| busy("crop task y"))?,
                )
            };
            let projection = super::farm::task_projection(plant, seed, wet, now_ms)?;
            let status = projection["status"]
                .as_str()
                .ok_or_else(|| busy("crop task projected status"))?;
            task["status"] = Value::String(status.to_owned());
            if status == "ready" {
                crop_ready = true;
                task["wake_at"] = Value::String(server_time.clone());
                task["next_action"] = serde_json::json!({
                    "type":"farm.harvest",
                    "args":{"x":x,"y":y}
                });
            }
        }
    }
    let next_wake_at = if crop_ready {
        Value::String(server_time.clone())
    } else {
        row.get(3)
    };
    let response = serde_json::json!({
        "revision": row.get::<_, i64>(0),
        "server_time": server_time,
        "tasks": tasks,
        "next_wake_at": next_wake_at,
    });
    tx.commit().await.map_err(busy)?;
    Ok(Json(response))
}

pub(super) async fn live(ws: WebSocketUpgrade, State(game): State<Game>) -> Response {
    ws.max_message_size(512)
        .max_frame_size(512)
        .on_upgrade(move |socket| stream(socket, game))
}

async fn event_head(game: &Game, owner: &str) -> Option<i64> {
    let db = game.pool.get().await.ok()?;
    db.query_one(
        "SELECT coalesce((SELECT cursor_id FROM frontier_event_heads WHERE owner=$1),0)",
        &[&owner],
    )
    .await
    .ok()
    .map(|row| row.get(0))
}

async fn stream(mut socket: axum::extract::ws::WebSocket, game: Game) {
    let Ok(Some(Ok(Message::Text(token)))) =
        tokio::time::timeout(Duration::from_secs(6), socket.recv()).await
    else {
        return;
    };
    let Ok(player) = game.identify(&token).await else {
        return;
    };
    let mut updates = game.updates.subscribe();
    let mut head = event_head(&game, &player.id).await;
    let mut verify = tokio::time::interval(Duration::from_secs(20));
    verify.tick().await;
    if socket.send(Message::Text("ready".into())).await.is_err() {
        return;
    }
    loop {
        let outgoing = tokio::select! {
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Pong(_) | Message::Ping(_))) => continue,
                _ => break,
            },
            _ = verify.tick() => {
                if game.identify(&token).await.is_err() {
                    break;
                }
                // Scheduled settlements and other server processes bypass the local broadcaster.
                let current = event_head(&game, &player.id).await;
                if current.is_some() && current != head {
                    head = current;
                    Message::Text("refresh".into())
                } else {
                    Message::Ping(Default::default())
                }
            }
            update = updates.recv() => match update {
                Ok(Some((source, recipient))) if source != player.id && recipient != player.id => {
                    continue;
                }
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    Message::Text("refresh".into())
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        };
        if !matches!(
            tokio::time::timeout(Duration::from_secs(5), socket.send(outgoing)).await,
            Ok(Ok(()))
        ) {
            break;
        }
    }
}
