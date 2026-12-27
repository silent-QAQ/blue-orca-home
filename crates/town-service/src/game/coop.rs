use super::bounty::notify;
use super::{
    Farm, Game, Reply, Result, Transaction, busy, conflict, design, invalid, own_cell, save, size,
};
use axum::{Json, extract::State, http::HeaderMap};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Serialize, Deserialize)]
pub(super) struct Task {
    pub other: String,
    #[serde(flatten)]
    op: Operation,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Operation {
    Grant { minutes: i32, layer: Option<i16> },
    Collect { id: i64, x: i32, y: i32, ready: i64 },
    Submit { id: i64, cells: Vec<u8> },
    Approve { id: i64 },
    Revoke { id: i64 },
    Decline { id: i64 },
}

fn unavailable() -> super::Failure {
    conflict("委托不存在、已结束或不属于你")
}

pub(super) async fn lock_pair(tx: &Transaction<'_>, me: &str, task: &Task) -> Result<()> {
    if task.other == me || task.other.len() > 96 || task.other.contains('\0') {
        return Err(invalid("请选择其他好友"));
    }
    tx.execute(
        "SELECT pg_advisory_xact_lock(hashtext(least($1::text,$2::text)))",
        &[&me, &task.other],
    )
    .await
    .map_err(busy)?;
    tx.query(
        "SELECT id FROM players WHERE id IN ($1,$2) ORDER BY id FOR NO KEY UPDATE",
        &[&me, &task.other],
    )
    .await
    .map_err(busy)?;
    Ok(())
}

pub(super) async fn list(State(g): State<Game>, h: HeaderMap) -> Reply {
    let me = g.player(&h).await?.id;
    let db = g.pool.get().await.map_err(busy)?;
    let rows = db
        .query(include_str!("assignments.sql"), &[&me])
        .await
        .map_err(busy)?;
    let items: Vec<Value> = rows.into_iter().map(|r| r.get(0)).collect();
    let friends = db
        .query(
            "SELECT p.id,p.display_name FROM players p JOIN relations r ON r.other=p.id
        WHERE r.player=$1 AND r.status='friend' ORDER BY p.display_name,p.id LIMIT 200",
            &[&me],
        )
        .await
        .map_err(busy)?;
    Ok(Json(
        json!({"items":items,"friends":friends.into_iter().map(|r|json!({"id":r.get::<_,String>(0),"name":r.get::<_,String>(1)})).collect::<Vec<_>>()}),
    ))
}

pub(super) async fn perform(
    tx: &Transaction<'_>,
    me: &str,
    task: Task,
    time: i64,
) -> Result<Value> {
    let other = task.other.as_str();
    let friends = tx
        .query_one(
            "SELECT count(*) FROM relations WHERE status='friend' AND
        ((player=$1 AND other=$2) OR (player=$2 AND other=$1))",
            &[&me, &other],
        )
        .await
        .map_err(busy)?
        .get::<_, i64>(0);
    if friends != 2 {
        return Err(conflict("仅限双方仍是好友的居民"));
    }
    let (id, owner, helper) = match &task.op {
        Operation::Grant { minutes, layer } => {
            if !(5..=10080).contains(minutes) {
                return Err(invalid("授权时间应为 5 分钟至 7 天"));
            }
            let base = match layer {
                Some(l) => design(tx, me, *l, None).await?["revision"]
                    .as_i64()
                    .ok_or_else(|| busy(()))? as i32,
                None => 0,
            };
            tx.execute("UPDATE assignments SET state='expired',proposal=NULL WHERE owner=$1 AND expires<=$2 AND state IN ('open','submitted')",&[&me,&time]).await.map_err(busy)?;
            let count:i64=tx.query_one("SELECT count(*) FROM assignments WHERE helper=$1 AND expires>$2 AND state IN ('open','submitted')",&[&other,&time]).await.map_err(busy)?.get(0);
            if count >= 20 {
                return Err(conflict("对方正在处理的委托已满"));
            }
            let end = time + i64::from(*minutes) * 60;
            let r=tx.query_opt("INSERT INTO assignments(owner,helper,layer,base_revision,expires) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING RETURNING id",&[&me,&other,layer,&base,&end]).await.map_err(busy)?.ok_or_else(||conflict("此项已有委托，请先撤销"))?;
            let message = if layer.is_some() {
                "邀请你设计家园，请查看协作面板"
            } else {
                "授权你代收作物，收成归地主"
            };
            notify(tx, other, me, None, message).await?;
            return Ok(json!({"id":r.get::<_,i64>(0),"expires":end}));
        }
        Operation::Approve { id } | Operation::Revoke { id } => (*id, me, other),
        Operation::Submit { id, .. }
        | Operation::Collect { id, .. }
        | Operation::Decline { id } => (*id, other, me),
    };
    let row=tx.query_opt("SELECT layer,base_revision,state,proposal FROM assignments
        WHERE id=$1 AND owner=$2 AND helper=$3 AND expires>$4 AND state IN ('open','submitted') FOR UPDATE",&[&id,&owner,&helper,&time]).await.map_err(busy)?.ok_or_else(unavailable)?;
    let layer: Option<i16> = row.get(0);
    let base: i32 = row.get(1);
    let state: String = row.get(2);
    let (next, message) = match task.op {
        Operation::Collect { x, y, ready, .. } if layer.is_none() => {
            let r=tx.query_one("SELECT o.ox,o.oy,h.x,h.y,o.farm,o.world_id=h.world_id FROM players o, players h WHERE o.id=$1 AND h.id=$2",&[&owner,&helper]).await.map_err(busy)?;
            if !r.get::<_, bool>(5) {
                return Err(conflict("请先进入同一世界"));
            }
            let cell = own_cell((r.get(0), r.get(1)), (r.get(2), r.get(3)), (x, y))?;
            let mut farm: Farm = serde_json::from_value(r.get(4)).map_err(busy)?;
            let crop = farm
                .fields
                .get(&cell)
                .and_then(|f| f.plant.as_ref())
                .filter(|p| p.ready == ready)
                .ok_or_else(|| conflict("作物已变化，请刷新"))?
                .crop;
            farm.harvest(&cell, time)?;
            tx.execute(
                "UPDATE players SET farm=$2 WHERE id=$1",
                &[&owner, &json!(farm)],
            )
            .await
            .map_err(busy)?;
            tx.execute(
                "INSERT INTO delegated_harvest VALUES($1,$2,$3,$4,$5)",
                &[&id, &cell, &ready, &crop, &time],
            )
            .await
            .map_err(busy)?;
            notify(tx, owner, helper, None, "帮你收获了作物，已放入你的仓库").await?;
            return Ok(json!({"id":id,"crop":crop}));
        }
        Operation::Submit { cells, .. } if state == "open" => {
            let l = layer.ok_or_else(unavailable)?;
            if cells.len() != size(l)? || cells.iter().any(|&v| v >= 16) {
                return Err(invalid("蓝图尺寸或颜色无效"));
            }
            if design(tx, owner, l, None).await?["revision"] != base {
                return Err(conflict("屋主已改版，请重新委托"));
            }
            tx.execute(
                "UPDATE assignments SET proposal=$2,state='submitted' WHERE id=$1",
                &[&id, &json!(cells)],
            )
            .await
            .map_err(busy)?;
            notify(tx, owner, helper, None, "提交了家园设计，请预览并验收").await?;
            return Ok(json!({"id":id,"state":"submitted"}));
        }
        Operation::Approve { .. } if state == "submitted" => {
            save(tx, owner, layer.ok_or_else(unavailable)?, base, row.get(3)).await?;
            ("approved", "已采纳你的家园设计")
        }
        Operation::Revoke { .. } => ("revoked", "已撤销委托"),
        Operation::Decline { .. } => ("declined", "已退回委托"),
        _ => return Err(conflict("授权范围或委托状态不允许该操作")),
    };
    tx.execute("UPDATE assignments SET state=$2,proposal=CASE WHEN $2='approved' THEN proposal END WHERE id=$1",&[&id,&next]).await.map_err(busy)?;
    notify(tx, other, me, None, message).await?;
    Ok(json!({"id":id,"state":next}))
}
