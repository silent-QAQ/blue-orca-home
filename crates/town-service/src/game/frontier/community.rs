use super::super::community::{self as shared, Task};
use super::{
    Action, ApiError, Game, Player, Reply, Result, budget, busy, conflict, invalid, village_market,
    world,
};
use axum::{
    Json,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};

fn denied() -> ApiError {
    ApiError(
        StatusCode::FORBIDDEN,
        "NO_PERMISSION",
        "当前身份无权执行此操作".into(),
    )
}

pub(super) async fn admin(state: State<Game>, h: HeaderMap) -> Reply {
    read(state, h, Path("admin".into())).await
}

pub(super) async fn admin_action(state: State<Game>, h: HeaderMap, input: Json<Action>) -> Reply {
    if !input.kind.starts_with("admin.") {
        return Err(invalid("此入口仅支持管理操作"));
    }
    super::action(state, h, input).await
}

pub(super) async fn read(
    State(game): State<Game>,
    h: HeaderMap,
    Path(section): Path<String>,
) -> Reply {
    let p = game.player(&h).await?;
    let mut db = game.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    let human = p.actor_kind == "human";
    let row = tx
        .query_opt(include_str!("../community.sql"), &[&p.id, &section, &human])
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NOT_JOINED", "请先进入世界或检查居民状态"))?;
    let data: Option<Value> = row.get(0);
    if section != "admin" {
        return Ok(Json(data.ok_or_else(|| invalid("未知社区栏目"))?));
    }
    let data = data.ok_or_else(denied)?;
    let row=tx.query_one("SELECT $1::jsonb || jsonb_build_object(
        'worlds',(SELECT jsonb_agg(t) FROM (SELECT w.id,w.name,w.open_for_registration,
            (SELECT count(*) FROM players WHERE world_id=w.id) residents FROM worlds w ORDER BY id)t),
        'economy',(SELECT jsonb_build_object('starter',starter,'daily_cap',daily_cap,
            'market_fee_bp',market_fee_bp,'tower_rent_coins',tower_rent_coins,'bounty_cap',bounty_cap,
            'graduation',graduation,'single_limit',single_limit,'daily_limit',daily_limit)
            FROM economy CROSS JOIN frontier_budget_config),
        'crops',(SELECT jsonb_agg(p ORDER BY id) FROM prices p),
        'people',(SELECT jsonb_agg(t) FROM (SELECT id,display_name,suspended,world_id FROM players ORDER BY last_seen DESC LIMIT 500)t)
    )", &[&data]).await.map_err(busy)?;
    Ok(Json(row.get(0)))
}

pub(super) fn handles(a: &Action) -> bool {
    a.kind.starts_with("admin.") || a.kind.starts_with("community.")
}

pub(super) async fn counterparty(
    tx: &Transaction<'_>,
    me: &str,
    a: &Action,
) -> Result<Option<String>> {
    if matches!(
        a.kind.as_str(),
        "community.graduate" | "community.teach" | "community.dismiss" | "community.respond"
    ) {
        let sql = if a.kind == "community.respond" {
            "SELECT host FROM meetings WHERE guest=$1 AND id=$2"
        } else {
            "SELECT CASE WHEN student=$1 THEN mentor ELSE student END FROM lessons WHERE $1 IN (student,mentor) AND id=$2"
        };
        return Ok(tx
            .query_opt(sql, &[&me, &a.args["id"].as_i64()])
            .await
            .map_err(busy)?
            .map(|r| r.get(0)));
    }
    Ok(a.args["other"].as_str().map(str::to_owned))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Crop {
    id: i16,
    price: i32,
    seed: i32,
    seconds: i32,
    shelf: i32,
    wet: bool,
    crop_version: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Lot {
    batch: String,
    id: Option<i64>,
}

async fn audit(tx: &Transaction<'_>, me: &str, command: &Value) -> Result<Value> {
    tx.execute(
        "INSERT INTO audit(actor,command) VALUES($1,$2)",
        &[&me, command],
    )
    .await
    .map_err(busy)?;
    Ok(json!({"ok":true}))
}

async fn venue(tx: &Transaction<'_>, who: &str) -> Result<String> {
    let row = tx
        .query_opt(
            "SELECT world_id,x,y FROM players WHERE id=$1 AND inside IS NULL AND NOT suspended",
            &[&who],
        )
        .await
        .map_err(busy)?
        .ok_or_else(denied)?;
    let (x, y) = (row.get(1), row.get(2));
    if let Some(tower) = world::tower(x, y) {
        return Ok(tower.to_owned());
    }
    village_market::nearby(tx, row.get(0), x, y)
        .await?
        .ok_or_else(|| conflict("NOT_AT_VENUE", "请到传送塔或村庄集市办理"))
}

pub(super) async fn apply(tx: &Transaction<'_>, p: &Player, a: Action) -> Result<Value> {
    let (space, op) = a
        .kind
        .split_once('.')
        .ok_or_else(|| invalid("操作格式错误"))?;
    let admin = matches!(
        op,
        "configure" | "suspend" | "world" | "review" | "moderate" | "resolve" | "crop"
    );
    if admin != (space == "admin") {
        return Err(denied());
    }
    let row=tx.query_opt("UPDATE players SET revision=revision+1,last_seen=clock_timestamp()
        WHERE id=$1 AND revision=$2 AND NOT suspended
        RETURNING revision,EXISTS(SELECT FROM admins WHERE player=$1),floor(extract(epoch FROM clock_timestamp()))::bigint",
        &[&p.id,&a.expected_version]).await.map_err(busy)?
        .ok_or_else(||conflict("VERSION_CONFLICT","请更新居民状态"))?;
    if admin && (p.actor_kind != "human" || !row.get::<_, bool>(1)) {
        return Err(denied());
    }
    if !a.args.is_object() || a.args.get("op").is_some() || a.args.to_string().contains("\\u0000") {
        return Err(invalid("社区参数无效"));
    }
    let key = a.key.to_string();
    let mut command = a.args.clone();
    command["op"] = json!(op);
    let mut result = match op {
        "crop" => {
            let c: Crop = serde_json::from_value(a.args).map_err(|_| invalid("作物参数无效"))?;
            let n = tx
                .execute(
                    "UPDATE prices SET price=$2,seed=$3,seconds=$4,shelf=$5,wet=$6
                WHERE id=$1 AND crop_version=$7",
                    &[
                        &c.id,
                        &c.price,
                        &c.seed,
                        &c.seconds,
                        &c.shelf,
                        &c.wet,
                        &c.crop_version,
                    ],
                )
                .await
                .map_err(shared::failure)?;
            if n != 1 {
                return Err(conflict("VERSION_CONFLICT", "请刷新作物配置"));
            }
            audit(tx, &p.id, &command).await?
        }
        "deposit" | "withdraw" | "contribute" => {
            let lot: Lot = serde_json::from_value(a.args).map_err(|_| invalid("批次参数无效"))?;
            if lot.id.is_some() != (op == "contribute") {
                return Err(invalid("仅贡献作物时需要目标编号"));
            }
            let place = venue(tx, &p.id).await?;
            tx.query_one(
                "SELECT frontier_guild_stock($1,$2,$3,$4,$5,$6)",
                &[&p.id, &key, &op, &lot.batch, &lot.id, &place],
            )
            .await
            .map_err(shared::failure)?
            .get(0)
        }
        _ => {
            let task: Task = serde_json::from_value(command.clone())
                .map_err(|_| invalid("社区操作或参数无效"))?;
            match &task {
                Task::Enter { .. }
                | Task::Exit
                | Task::Walk { .. }
                | Task::Floor { .. }
                | Task::VisitPolicy { .. }
                | Task::Furnish { .. }
                | Task::Deposit { .. }
                | Task::Withdraw { .. }
                | Task::Contribute { .. } => return Err(invalid("不支持此操作")),
                Task::Fund { amount } => {
                    venue(tx, &p.id).await?;
                    budget::charge(tx, &p.id, i64::from(*amount)).await?;
                }
                Task::Payout { other, .. } => {
                    if venue(tx, &p.id).await? != venue(tx, other).await? {
                        return Err(conflict("NOT_AT_VENUE", "收款人须在同一交易场所"));
                    }
                }
                Task::Propose { setting, value, .. } => {
                    let allowed = match setting.as_str() {
                        "notice" => true,
                        "open" => (0..=1).contains(value),
                        "market_fee_bp" => (0..=10000).contains(value),
                        "starter" | "graduation" => (0..=1_000_000).contains(value),
                        "daily_cap" => *value > 0,
                        _ => false,
                    };
                    if !allowed {
                        return Err(invalid("议案参数无效"));
                    }
                }
                _ => {}
            }
            let answer = match &task {
                Task::Configure { setting, value } if setting == "bounty_cap" => {
                    let over = tx
                        .query_one(
                            "SELECT EXISTS(SELECT FROM frontier_commissions
                            WHERE status='open' AND fee>$1::int)
                         OR EXISTS(SELECT FROM frontier_commissions
                            WHERE status='running'
                            GROUP BY worker,(finishes_at AT TIME ZONE 'Asia/Shanghai')::date
                            HAVING sum(fee)+bounty_earned(worker,min(finishes_at))>$1::int)",
                            &[value],
                        )
                        .await
                        .map_err(busy)?
                        .get::<_, bool>(0);
                    if over {
                        return Err(conflict("INCOME_RESERVED", "代工委托已占用更高的收入额度"));
                    }
                    shared::write(tx, &p.id, &key, task, row.get(2)).await?
                }
                Task::Configure { setting, value }
                    if matches!(
                        setting.as_str(),
                        "single_limit" | "daily_limit" | "tower_rent_coins"
                    ) =>
                {
                    let sql = match setting.as_str() {
                        "single_limit" => "UPDATE frontier_budget_config SET single_limit=$1::int",
                        "daily_limit" => "UPDATE frontier_budget_config SET daily_limit=$1::int",
                        _ => "UPDATE economy SET tower_rent_coins=$1",
                    };
                    tx.execute(sql, &[value]).await.map_err(shared::failure)?;
                    audit(tx, &p.id, &command).await?
                }
                Task::Configure { setting, .. }
                    if !matches!(
                        setting.as_str(),
                        "starter" | "daily_cap" | "graduation" | "market_fee_bp" | "bounty_cap"
                    ) =>
                {
                    return Err(invalid("未知经济参数"));
                }
                Task::Suspend { other, enable } => {
                    if tx
                        .execute(
                            "UPDATE players SET suspended=$2,revision=revision+1 WHERE id=$1
                        AND NOT EXISTS(SELECT FROM admins WHERE player=$1)",
                            &[other, enable],
                        )
                        .await
                        .map_err(busy)?
                        != 1
                    {
                        return Err(denied());
                    }
                    audit(tx, &p.id, &command).await?
                }
                _ => shared::write(tx, &p.id, &key, task, row.get(2)).await?,
            };
            if matches!(op, "graduate" | "payout")
                && let Some(other) = counterparty(tx, &p.id, &a).await?
                && other != p.id
            {
                tx.execute(
                    "UPDATE players SET revision=revision+1 WHERE id=$1",
                    &[&other],
                )
                .await
                .map_err(busy)?;
            }
            answer
        }
    };
    result["revision"] = json!(row.get::<_, i64>(0));
    Ok(result)
}
