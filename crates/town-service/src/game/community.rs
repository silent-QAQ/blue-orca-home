use super::{Game, Reply, Result, Transaction, busy, conflict, exchange, invalid};
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Task {
    Found {
        name: String,
    },
    Apply {
        id: i64,
    },
    Admit {
        other: String,
        accept: bool,
    },
    Officer {
        other: String,
        enable: bool,
    },
    Leave,
    Deposit {
        batch: Uuid,
    },
    Withdraw {
        batch: Uuid,
    },
    Fund {
        amount: i32,
    },
    Payout {
        amount: i32,
        other: String,
    },
    Goal {
        crop: i16,
        count: i32,
    },
    Contribute {
        batch: Uuid,
        id: i64,
    },
    Invite {
        title: String,
        starts: i64,
        other: String,
    },
    Respond {
        id: i64,
        accept: bool,
    },
    Publish {
        category: String,
        text: String,
    },
    Comment {
        id: i64,
        text: String,
    },
    Like {
        id: i64,
    },
    Bookmark {
        id: i64,
    },
    Flag {
        id: i64,
    },
    Rate {
        id: i64,
        stars: i16,
    },
    RequestMentor {
        other: String,
    },
    Teach {
        id: i64,
        accept: bool,
    },
    Graduate {
        id: i64,
    },
    Dismiss {
        id: i64,
    },
    Propose {
        text: String,
        setting: String,
        value: i32,
        seconds: i32,
    },
    Discuss {
        id: i64,
        text: String,
    },
    Vote {
        id: i64,
        yes: bool,
    },
    Review {
        id: i64,
        accept: bool,
    },
    Configure {
        setting: String,
        value: i32,
    },
    Suspend {
        other: String,
        enable: bool,
    },
    Moderate {
        id: i64,
        hide: bool,
    },
    Resolve {
        id: i64,
        hide: bool,
    },
    World {
        name: String,
        world: String,
        enable: bool,
    },
    Enter {
        other: String,
    },
    Exit,
    VisitPolicy {
        policy: String,
    },
    Walk {
        dx: i32,
        dy: i32,
    },
    Floor {
        layer: i16,
    },
    Furnish {
        layer: i16,
        x: i32,
        y: i32,
        kind: String,
    },
}

pub(super) fn failure(e: tokio_postgres::Error) -> super::Failure {
    match e.code().map(|c| c.code()) {
        Some("P0001" | "23505" | "23503") => {
            conflict("操作条件不满足，请检查权限、余额、时间和当前状态")
        }
        Some("23514" | "22003" | "22P02" | "22023") => invalid("参数或输入范围无效"),
        _ => {
            eprintln!("community query failed: {:?}", e.code());
            busy(())
        }
    }
}

pub(super) async fn write(
    tx: &Transaction<'_>,
    me: &str,
    key: &str,
    task: Task,
    time: i64,
) -> Result<Value> {
    match &task {
        Task::VisitPolicy { policy }
            if !matches!(policy.as_str(), "private" | "friends" | "public") =>
        {
            return Err(invalid("访客权限只能是 private、friends 或 public"));
        }
        Task::Walk { dx, dy } if dx.unsigned_abs().saturating_add(dy.unsigned_abs()) != 1 => {
            return Err(invalid("室内每次只能移动一格"));
        }
        Task::Floor { layer } if !(-1..=2).contains(layer) => {
            return Err(invalid("家园楼层只能是 -1 至 2"));
        }
        Task::Furnish { layer, x, y, kind }
            if !(-1..=2).contains(layer)
                || !(0..=31).contains(x)
                || !(0..=31).contains(y)
                || (!kind.is_empty()
                    && !matches!(kind.as_str(), "床" | "桌" | "椅" | "柜" | "盆栽")) =>
        {
            return Err(invalid("家具位置、楼层或类型无效"));
        }
        Task::Furnish { x: 16, y: 16, .. } => {
            return Err(invalid("家园中心位置不可摆放家具"));
        }
        _ => {}
    }
    let mut args = json!(task);
    if let Task::Configure { setting, value } = &task
        && setting == "bounty_cap"
    {
        let updated = tx
            .execute(
                "WITH changed AS (
            UPDATE economy SET bounty_cap=$2 WHERE EXISTS(SELECT FROM admins WHERE player=$1)
            AND NOT EXISTS(SELECT FROM posts WHERE NOT closed AND channel='help' AND reward>$2)
            RETURNING bounty_cap)
            INSERT INTO audit(actor,command) SELECT $1::text,$3 FROM changed",
                &[&me, value, &args],
            )
            .await
            .map_err(failure)?;
        if updated != 1 {
            return Err(conflict("需要管理员权限，且上限不能低于未结悬赏金额"));
        }
        return Ok(json!({"ok":true}));
    }
    if args.to_string().contains("\\u0000") {
        return Err(invalid("内容无效"));
    }
    if let Task::Deposit { batch } | Task::Contribute { batch, .. } = task {
        args["item"] = exchange::take_batch(tx, me, batch, time).await?;
    }
    let v: Value = tx
        .query_one(
            "SELECT town_action($1,$2,$3,$4)",
            &[&me, &key, &args, &time],
        )
        .await
        .map_err(failure)?
        .get(0);
    if matches!(task, Task::Withdraw { .. }) {
        exchange::put_batch(tx, me, v["item"].clone(), time).await?;
    }
    Ok(v)
}

pub(super) async fn learn(tx: &Transaction<'_>, me: &str, skill: &str) -> Result<()> {
    tx.execute("UPDATE lessons SET harvested=harvested OR $2='harvest',sold=sold OR ($2='sell' AND harvested) WHERE student=$1 AND state='active'",&[&me,&skill]).await.map_err(failure)?;
    Ok(())
}

pub(super) async fn read(
    State(g): State<Game>,
    h: HeaderMap,
    Path(section): Path<String>,
) -> Reply {
    let player = g.player(&h).await?;
    let db = g.pool.get().await.map_err(busy)?;
    let row = db
        .query_opt(
            include_str!("community.sql"),
            &[&player.id, &section, &(player.actor_kind == "human")],
        )
        .await
        .map_err(failure)?
        .ok_or_else(|| conflict(super::MISSING))?;
    let v: Option<Value> = row.get(0);
    Ok(Json(v.ok_or_else(|| invalid("栏目不可用"))?))
}

pub(super) fn schedule(game: Game) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(5));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            if let Ok(db) = game.pool.get().await {
                let changed = match db.query_one("SELECT town_tick()", &[]).await {
                    Ok(row) => row.get::<_, bool>(0),
                    Err(e) => {
                        eprintln!("community tick failed: {:?}", e.code());
                        false
                    }
                };
                let sent = match db.query_one("SELECT town_daily_brief()", &[]).await {
                    Ok(r) => r.get::<_, i32>(0),
                    Err(e) => {
                        eprintln!("daily delivery failed: {:?}", e.code());
                        0
                    }
                };
                if changed || sent > 0 {
                    let _ = game.updates.send(None);
                }
            }
        }
    });
}
