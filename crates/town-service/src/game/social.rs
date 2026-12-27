use super::bounty::notify;
use super::{Action, Game, MISSING, Reply, Result, busy, conflict, invalid};
use axum::{
    Json,
    extract::{Query, State, WebSocketUpgrade, ws::Message},
    http::HeaderMap,
};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Deserialize)]
pub(super) struct Filter {
    channel: Option<String>,
    other: Option<String>,
    after: Option<i64>,
}

pub(super) async fn feed(State(g): State<Game>, h: HeaderMap, Query(q): Query<Filter>) -> Reply {
    let p = g.player(&h).await?;

    let db = g.pool.get().await.map_err(busy)?;
    let channel = q.channel.as_deref().unwrap_or("hall");
    let target = match channel {
        "hall" | "help" => None,
        "board" => Some(q.other.unwrap_or_else(|| p.id.clone())),
        "dm" => Some(q.other.ok_or_else(|| invalid("请选择私聊对象"))?),
        _ => return Err(invalid("频道无效")),
    };
    if db
        .query_opt("SELECT id FROM players WHERE id=$1", &[&p.id])
        .await
        .map_err(busy)?
        .is_none()
    {
        return Err(conflict(MISSING));
    }
    // Open at the first unread message. A long offline interval must not skip older messages.
    let mut cursor = q.after;
    if channel == "dm" && cursor.is_none() {
        cursor=db.query_one("SELECT min(id)-1 FROM posts WHERE sender=$1 AND target=$2 AND channel='dm' AND NOT hidden AND NOT seen",&[&target,&p.id]).await.map_err(busy)?.get(0);
    }
    let members = db
        .query(include_str!("members.sql"), &[&p.id])
        .await
        .map_err(busy)?;
    // Scope private messages to this exact pair, even when the caller supplies a cursor.
    let rows = db
        .query(
            include_str!("feed.sql"),
            &[&p.id, &channel, &target, &cursor],
        )
        .await
        .map_err(busy)?;
    let mut items: Vec<Value> = rows.into_iter().map(|r| r.get(0)).collect();
    if cursor.is_none() {
        items.reverse()
    }
    if channel == "help" && q.after.is_none() {
        let active = db
            .query(
                "SELECT jsonb_build_object('id',m.id,'sender',sender,'name',a.display_name,
           'text',body,'at',floor(extract(epoch from m.created_at)),'closed',closed,'reward',reward,
           'worker',worker,'settled',settled,'worker_name',w.display_name)
           FROM posts m JOIN players a ON a.id=m.sender LEFT JOIN players w ON w.id=m.worker
           WHERE channel='help' AND NOT closed AND reward>0 AND (sender=$1 OR worker=$1)
           ORDER BY m.id",
                &[&p.id],
            )
            .await
            .map_err(busy)?;
        for row in active {
            let offer: Value = row.get(0);
            if !items.iter().any(|item| item["id"] == offer["id"]) {
                items.push(offer);
            }
        }
    }
    Ok(Json(
        json!({"items":items,"members":members.into_iter().map(|r|r.get::<_,Value>(0)).collect::<Vec<_>>()}),
    ))
}

pub(super) async fn live(ws: WebSocketUpgrade, State(g): State<Game>) -> axum::response::Response {
    ws.max_message_size(512)
        .max_frame_size(512)
        .on_upgrade(move |socket| stream(socket, g))
}

async fn stream(mut socket: axum::extract::ws::WebSocket, g: Game) {
    // Browser WebSockets cannot set Authorization. Keep the token out of URLs.
    let Ok(Some(Ok(Message::Text(token)))) =
        tokio::time::timeout(Duration::from_secs(6), socket.recv()).await
    else {
        return;
    };
    let Ok(me) = g.identify(&token).await else {
        return;
    };
    let mut rx = g.updates.subscribe();
    let mut tick = tokio::time::interval(Duration::from_secs(20));
    tick.tick().await;
    if socket.send(Message::Text("ready".into())).await.is_err() {
        return;
    }
    loop {
        let message = tokio::select! {
            incoming=socket.recv()=>match incoming {
                Some(Ok(Message::Pong(_)|Message::Ping(_)))=>continue,
                _=>break,
            },
            _=tick.tick()=>{
                if g.identify(&token).await.is_err(){break}
                Message::Ping(Default::default())
            },
            update=rx.recv()=>{
                if let Ok(Some((a,b)))=update && a!=me.id && b!=me.id {continue}
                Message::Text("refresh".into())
            }
        };
        if !matches!(
            tokio::time::timeout(Duration::from_secs(5), socket.send(message)).await,
            Ok(Ok(()))
        ) {
            break;
        }
    }
}

async fn peer(
    tx: &Transaction<'_>,
    id: &str,
    other: &str,
) -> Result<(Option<String>, Option<String>)> {
    if id == other {
        return Err(invalid("请选择其他居民"));
    }
    let row = tx
        .query_opt(
            "SELECT (SELECT status FROM relations WHERE player=$1 AND other=$2),
                (SELECT status FROM relations WHERE player=$2 AND other=$1)
         FROM players WHERE id=$2",
            &[&id, &other],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| invalid("居民不存在"))?;
    Ok((row.get(0), row.get(1)))
}

async fn relation(tx: &Transaction<'_>, id: &str, other: &str, op: &str) -> Result<()> {
    let (mine, theirs) = peer(tx, id, other).await?;
    match (op, mine.as_deref(), theirs.as_deref()) {
        ("request", None, None) => {
            notify(tx, other, id, None, "申请添加你为好友").await?;
            tx.execute(
                "INSERT INTO relations VALUES($1,$2,'requested')",
                &[&id, &other],
            )
            .await
            .map_err(busy)?;
        }
        ("accept", None, Some("requested")) => {
            notify(tx, other, id, None, "同意了好友申请").await?;
            tx.execute("UPDATE relations SET status='friend' WHERE player=$2 AND other=$1 AND status='requested'",&[&id,&other]).await.map_err(busy)?;
            tx.execute(
                "INSERT INTO relations VALUES($1,$2,'friend')",
                &[&id, &other],
            )
            .await
            .map_err(busy)?;
        }
        ("block" | "remove", _, _) => {
            tx.execute("DELETE FROM relations WHERE ((player=$1 AND other=$2) OR (player=$2 AND other=$1)) AND status<>'blocked'",&[&id,&other]).await.map_err(busy)?;
            if op == "block" {
                tx.execute(
                    "INSERT INTO relations VALUES($1,$2,'blocked') ON CONFLICT DO NOTHING",
                    &[&id, &other],
                )
                .await
                .map_err(busy)?;
            }
        }
        ("unblock", Some("blocked"), _) => {
            tx.execute(
                "DELETE FROM relations WHERE player=$1 AND other=$2",
                &[&id, &other],
            )
            .await
            .map_err(busy)?;
        }
        _ => return Err(conflict("当前关系不允许此操作")),
    }
    Ok(())
}

async fn say(
    tx: &Transaction<'_>,
    id: &str,
    channel: &str,
    target: Option<&str>,
    body: &str,
    attachment: Option<uuid::Uuid>,
) -> Result<()> {
    if body.is_empty() || body.contains('\0') || body.chars().count() > 1200 {
        return Err(invalid("消息需为 1 至 1200 字"));
    }
    match (channel, target) {
        ("hall" | "help", None) => {}
        ("board", Some(t)) if t == id => {}
        ("dm" | "board", Some(t)) => {
            let (a, b) = peer(tx, id, t).await?;
            if a.as_deref() == Some("blocked")
                || b.as_deref() == Some("blocked")
                || channel == "dm" && a.as_deref() != Some("friend")
            {
                return Err(conflict("无法向该居民发送消息"));
            }
        }
        _ => return Err(invalid("请检查频道与收件人")),
    }
    let post: i64 = tx
        .query_one(
            "INSERT INTO posts(sender,channel,target,body) VALUES($1,$2,$3,$4) RETURNING id",
            &[&id, &channel, &target, &body],
        )
        .await
        .map_err(busy)?
        .get(0);
    if let ("board", Some(owner)) = (channel, target) {
        notify(tx, owner, id, Some(post), "在你的留言板留言").await?;
    }
    if let Some(file) = attachment {
        let count=tx.execute("WITH linked AS (
            UPDATE town_files SET discard_at=NULL
            WHERE id=$1 AND owner=$2 AND kind='attachment' AND ready AND NOT deleting AND discard_at>now()
            RETURNING id)
            UPDATE posts SET attachment=linked.id FROM linked WHERE posts.id=$3",
            &[&file.to_string(),&id,&post]).await.map_err(busy)?;
        if count != 1 {
            return Err(conflict("附件不可用或已发送"));
        }
    }
    Ok(())
}

pub(super) async fn write(tx: &Transaction<'_>, id: &str, action: Action) -> Result<()> {
    match action {
        Action::Bio { text } => {
            if text.contains('\0') || text.chars().count() > 500 {
                return Err(invalid("简介最多 500 字"));
            }
            tx.execute(
                "UPDATE players SET bio=$2 WHERE id=$1",
                &[&id, &text.trim()],
            )
            .await
            .map_err(busy)?;
        }
        Action::Relation { other, op } => relation(tx, id, &other, &op).await?,
        Action::Say {
            channel,
            target,
            text,
            attachment,
        } => say(tx, id, &channel, target.as_deref(), text.trim(), attachment).await?,
        Action::Close { id: post } => {
            let changed=tx.execute(
                "UPDATE posts SET closed=true WHERE id=$1 AND sender=$2 AND channel='help' AND reward=0 AND NOT closed",
                &[&post,&id]
            ).await.map_err(busy)?;
            if changed == 0 {
                return Err(conflict("只能关闭自己的待解决求助"));
            }
        }
        Action::Report { id: post } => {
            let changed=tx.execute(
                "INSERT INTO reports(player,post) SELECT $1::text,id FROM posts
                 WHERE id=$2 AND sender<>$1 AND (channel<>'dm' OR target=$1) ON CONFLICT DO NOTHING",
                &[&id,&post]
            ).await.map_err(busy)?;
            if changed == 0 {
                return Err(conflict("无法举报此消息或已经举报"));
            }
        }
        Action::Read { other, through } => {
            tx.execute("UPDATE posts SET seen=true WHERE sender=$1 AND target=$2 AND channel='dm' AND id<=$3 AND NOT seen",&[&other,&id,&through]).await.map_err(busy)?;
        }
        _ => return Err(invalid(MISSING)),
    }
    Ok(())
}

pub(super) async fn apply_frontier(
    tx: &Transaction<'_>,
    id: &str,
    kind: &str,
    args: Value,
) -> Result<Value> {
    let action_type = match kind {
        "social.say" => "say",
        "social.bio" => "bio",
        "social.relation" => "relation",
        "social.close" => "close",
        "social.report" => "report",
        "social.read" => "read",
        _ => return Err(invalid("未知社交操作")),
    };
    let mut payload = args
        .as_object()
        .cloned()
        .ok_or_else(|| invalid("社交操作参数无效"))?;
    payload.insert("type".into(), json!(action_type));
    let action: Action =
        serde_json::from_value(Value::Object(payload)).map_err(|_| invalid("社交操作参数无效"))?;
    write(tx, id, action).await?;
    Ok(json!({"type":kind}))
}
