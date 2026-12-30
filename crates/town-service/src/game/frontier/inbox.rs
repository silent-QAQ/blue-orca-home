//! Personal notifications and incremental refresh. Cursors never grant access.
use super::{Game, Reply, Result, busy, conflict, invalid};
use axum::{
    Json,
    extract::{Query, State},
    http::HeaderMap,
};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
pub(super) struct Page {
    before: Option<i64>,
    limit: Option<i64>,
}

pub(super) async fn messages(
    State(game): State<Game>,
    headers: HeaderMap,
    Query(page): Query<Page>,
) -> Reply {
    history(game, headers, page, true).await
}

pub(super) async fn ledger(
    State(game): State<Game>,
    headers: HeaderMap,
    Query(page): Query<Page>,
) -> Reply {
    history(game, headers, page, false).await
}

async fn history(game: Game, headers: HeaderMap, page: Page, messages: bool) -> Reply {
    let player = game.player(&headers).await?;
    let limit = page.limit.unwrap_or(50);
    let before = page.before.unwrap_or(i64::MAX);
    if !(1..=100).contains(&limit) || before < 1 {
        return Err(invalid("分页大小应为 1 到 100，游标须为正整数"));
    }
    let db = game.pool.get().await.map_err(busy)?;
    let query = if messages {
        "SELECT jsonb_build_object('id',i.id,'actor',i.actor,'name',p.display_name,
             'message',i.message,'at',i.at,'seen',i.seen,'subject',i.subject)
         FROM inbox i JOIN players p ON p.id=i.actor
         WHERE i.owner=$1 AND i.id<$2 ORDER BY i.id DESC LIMIT $3"
    } else {
        "SELECT jsonb_build_object('id',id,'delta',delta,'balance',balance,
             'frozen_delta',frozen_delta,'reason',reason,'at',at)
         FROM ledger WHERE player=$1 AND id<$2 ORDER BY id DESC LIMIT $3"
    };
    let rows = db
        .query(query, &[&player.id, &before, &(limit + 1)])
        .await
        .map_err(busy)?;
    let mut items: Vec<Value> = rows.into_iter().map(|r| r.get(0)).collect();
    let more = items.len() > limit as usize;
    items.truncate(limit as usize);
    let next = more.then(|| items[limit as usize - 1]["id"].clone());
    let unread: i64 = if messages {
        db.query_one(
            "SELECT count(*) FROM inbox WHERE owner=$1 AND NOT seen",
            &[&player.id],
        )
        .await
        .map_err(busy)?
        .get(0)
    } else {
        0
    };
    Ok(Json(
        json!({"items":items,"next_before":next,"unread":unread}),
    ))
}

pub(super) async fn read(tx: &Transaction<'_>, owner: &str, args: Value) -> Result<Value> {
    #[derive(Deserialize)]
    struct Read {
        ids: Vec<i64>,
    }
    let req: Read = serde_json::from_value(args).map_err(|_| invalid("请选择通知编号"))?;
    if !(1..=100).contains(&req.ids.len()) || req.ids.iter().any(|id| *id <= 0) {
        return Err(invalid("一次可标记 1 到 100 条通知"));
    }
    let count = tx
        .execute(
            "UPDATE inbox SET seen=true WHERE owner=$1 AND id=ANY($2::bigint[]) AND NOT seen",
            &[&owner, &req.ids],
        )
        .await
        .map_err(busy)?;
    Ok(json!({"updated":count}))
}

#[derive(Deserialize)]
pub(super) struct Cursor {
    after: Option<i64>,
}

pub(super) async fn events(
    State(game): State<Game>,
    headers: HeaderMap,
    Query(cursor): Query<Cursor>,
) -> Reply {
    let player = game.player(&headers).await?;
    let db = game.pool.get().await.map_err(busy)?;
    // Read both the head and its page at the same PostgreSQL snapshot.
    let row = db
        .query_opt(
            "WITH bound AS (
                 SELECT coalesce(h.cursor_id,0) AS last_id
                 FROM players p LEFT JOIN frontier_event_heads h ON h.owner=p.id WHERE p.id=$1
             ), page AS (
                 SELECT e.cursor_id,e.kind,e.subject,e.at
                 FROM frontier_events e CROSS JOIN bound b
                 WHERE e.owner=$1 AND e.cursor_id>$2::bigint
                   AND $2 BETWEEN greatest(0,b.last_id-1024) AND b.last_id
                 ORDER BY e.cursor_id LIMIT 100
             )
             SELECT last_id,coalesce((SELECT jsonb_agg(to_jsonb(page) ORDER BY cursor_id) FROM page),'[]')
             FROM bound",
            &[&player.id, &cursor.after],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NOT_JOINED", "请先进入世界"))?;
    let head: i64 = row.get(0);
    let items: Value = row.get(1);
    let reset = cursor
        .after
        .is_none_or(|n| n < (head - 1024).max(0) || n > head);
    let next = items
        .as_array()
        .and_then(|a| a.last())
        .and_then(|item| item["cursor_id"].as_i64())
        .unwrap_or(head);
    Ok(Json(
        json!({"items":items,"cursor":next,"has_more":next<head,"reset":reset}),
    ))
}
