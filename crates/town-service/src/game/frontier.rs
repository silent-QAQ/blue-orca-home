//! Opt-in 4.2 rules. The legacy grid and its background workers are not mounted here.
use super::{Failure, Game, Player, busy, health};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use deadpool_postgres::Transaction;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

mod appearance;
mod bounty;
mod budget;
mod canvas;
mod commission;
mod community;
mod construction;
mod control;
mod farm;
mod fishing;
mod food;
mod granary;
mod home;
mod inbox;
mod livestock;
mod market;
mod meeting;
mod orders;
mod permits;
mod processing;
mod production;
mod public_works;
mod rental;
mod tasks;
mod trip;
mod vehicle;
mod village;
mod village_facilities;
mod village_market;
mod village_travel;
mod web;
mod work;
mod world;

pub(super) fn schedule(game: Game) {
    super::community::schedule(game.clone());
    orders::schedule(game.clone());
    rental::schedule(game.clone());
    village::schedule(game.clone());
    trip::schedule(game.clone());
    work::schedule(game);
}

const CENTER: i32 = crate::WORLD_SIZE / 2;
const TOWERS: [(&str, &str, i32, i32); 5] = [
    ("tower_center", "星枢塔", 0, 0),
    ("tower_nw", "西北霜塔", -2500, -2500),
    ("tower_ne", "东北风塔", 2500, -2500),
    ("tower_sw", "西南森塔", -2500, 2500),
    ("tower_se", "东南潮塔", 2500, 2500),
];

pub(super) fn routes() -> Router<Game> {
    Router::new()
        .merge(web::routes())
        .route("/api/v2/community/{section}", get(community::read))
        .route("/api/v2/admin", get(community::admin))
        .route("/api/v2/admin/action", post(community::admin_action))
        .route("/healthz", get(health))
        .route("/api/v2/worlds", get(worlds))
        .route("/api/v2/worlds/{world}/chunks/{cx}/{cy}", get(world::chunk))
        .route("/api/v2/game/travel", get(world::travel))
        .route("/api/v2/game/catalog", get(farm::catalogue))
        .route("/api/v2/game/tasks", get(tasks::read))
        .route("/api/v2/game/control", get(control::read))
        .route("/api/v2/game/live", get(tasks::live))
        .route("/api/v2/game/processing", get(processing::read))
        .route("/api/v2/game/production", get(production::read))
        .route(
            "/api/v2/game/production/preview/{plan_id}/{runs}",
            get(production::preview),
        )
        .route("/api/v2/game/commissions", get(commission::read))
        .route("/api/v2/social/help", get(commission::help))
        .route("/api/v2/game/livestock", get(livestock::read))
        .route("/api/v2/game/home/expansion", get(construction::preview))
        .route("/api/v2/game/home/canvas/{layer}", get(canvas::read))
        .route("/api/v2/game/home/rentals", get(rental::read))
        .route("/api/v2/game/village", get(village::read))
        .route("/api/v2/social", get(super::social::feed))
        .route("/api/v2/social/live", get(super::social::live))
        .route("/api/v2/game/market", get(market::current))
        .route("/api/v2/game/market/venues/{venue_id}", get(market::venue))
        .route("/api/v2/game/join", post(join))
        .route("/api/v2/game/state", get(state))
        .route("/api/v2/game/receipts/{key}", get(receipt))
        .route("/api/v2/game/inbox", get(inbox::messages))
        .route("/api/v2/game/ledger", get(inbox::ledger))
        .route("/api/v2/game/events", get(inbox::events))
        .route("/api/v2/game/action", post(action))
        .route("/api/v2/game/appearance", get(appearance::current))
        .route(
            "/api/v2/game/appearance/images/{id}",
            get(appearance::image),
        )
        .route("/api/v2/game/appearance/images", post(appearance::upload))
        .route("/resident-default.png", get(appearance::default_image))
        .layer(DefaultBodyLimit::max(256 * 1024))
        .route("/api/v1/{*path}", axum::routing::any(upgrade))
}

struct ApiError(StatusCode, &'static str, String);
type Result<T> = std::result::Result<T, ApiError>;
type Reply = Result<Json<Value>>;

impl From<Failure> for ApiError {
    fn from((status, Json(body)): Failure) -> Self {
        let code = match status {
            StatusCode::UNAUTHORIZED => "AUTH_REQUIRED",
            StatusCode::SERVICE_UNAVAILABLE => "TEMPORARY",
            _ => body.code,
        };
        Self(status, code, body.message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.0,
            Json(json!({"ok":false,"error":{"code":self.1,"message":self.2}})),
        )
            .into_response()
    }
}

fn conflict(code: &'static str, message: &str) -> ApiError {
    ApiError(StatusCode::CONFLICT, code, message.into())
}

fn invalid(message: &str) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, "INVALID_ARGUMENT", message.into())
}

async fn upgrade() -> ApiError {
    ApiError(
        StatusCode::UPGRADE_REQUIRED,
        "UPGRADE_REQUIRED",
        "请使用支持开荒世界的客户端".into(),
    )
}

async fn worlds(State(g): State<Game>, h: HeaderMap) -> Reply {
    g.player(&h).await?;
    let rows = g
        .pool
        .get()
        .await
        .map_err(busy)?
        .query(
            "SELECT id,name FROM worlds WHERE open_for_registration ORDER BY id",
            &[],
        )
        .await
        .map_err(busy)?;
    let towers = world::destinations();
    let items: Vec<_> = rows
        .iter()
        .map(|r| {
            json!({
                "id":r.get::<_,String>(0), "name":r.get::<_,String>(1), "towers":towers,
                "width":crate::WORLD_SIZE,"height":crate::WORLD_SIZE,"chunk_size":crate::CHUNK_SIZE
            })
        })
        .collect();
    Ok(Json(
        json!({"worlds":items,"custom_appearance":g.files.is_some()}),
    ))
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Join {
    key: Uuid,
    world_id: String,
    tower_id: String,
    appearance_version: Value,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Action {
    key: Uuid,
    #[serde(rename = "type")]
    kind: String,
    expected_version: i64,
    args: Value,
}

// Lock the identity before checking the receipt, even when no player exists yet.
// World allocation, appearance publication and retries all serialize on this row.
async fn lock_identity(tx: &Transaction<'_>, id: &str) -> Result<i32> {
    tx.execute(
        "INSERT INTO resident_profiles(id) VALUES($1) ON CONFLICT DO NOTHING",
        &[&id],
    )
    .await
    .map_err(busy)?;
    let profile = tx
        .query_one(
            "SELECT appearance_version FROM resident_profiles WHERE id=$1 FOR UPDATE",
            &[&id],
        )
        .await
        .map_err(busy)?;
    Ok(profile.get(0))
}

async fn lock_players(tx: &Transaction<'_>, id: &str, other: Option<&str>) -> Result<()> {
    // Take row locks in the same order even when two residents buy from each other.
    let rows = tx
        .query(
            "SELECT id,suspended FROM players WHERE id=$1 OR id=$2 ORDER BY id FOR UPDATE",
            &[&id, &other],
        )
        .await
        .map_err(busy)?;
    if rows
        .iter()
        .any(|r| r.get::<_, &str>(0) == id && r.get::<_, bool>(1))
    {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "NO_PERMISSION",
            "居民已暂停操作".into(),
        ));
    }
    Ok(())
}

async fn lock_profile(tx: &Transaction<'_>, id: &str) -> Result<i32> {
    let version = lock_identity(tx, id).await?;
    lock_players(tx, id, None).await?;
    Ok(version)
}

async fn lookup(
    tx: &Transaction<'_>,
    id: &str,
    key: Uuid,
    digest: Option<&Value>,
) -> Result<Option<Value>> {
    let Some(row) = tx
        .query_opt(
            "SELECT request,result FROM receipts WHERE player=$1 AND key=$2",
            &[&id, &key.to_string()],
        )
        .await
        .map_err(busy)?
    else {
        return Ok(None);
    };
    if digest.is_some_and(|d| d != &row.get::<_, Value>(0)) {
        return Err(conflict("KEY_REUSED", "请求编号已用于不同的操作"));
    }
    Ok(Some(row.get(1)))
}

async fn receipt(State(g): State<Game>, h: HeaderMap, Path(key): Path<Uuid>) -> Reply {
    let p = g.player(&h).await?;
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    lock_profile(&tx, &p.id).await?;
    lookup(&tx, &p.id, key, None)
        .await?
        .map(Json)
        .ok_or_else(|| {
            ApiError(
                StatusCode::NOT_FOUND,
                "RECEIPT_UNKNOWN",
                "暂无已提交的回执".into(),
            )
        })
}

enum Intent {
    Join(Join),
    Action(Action),
}

async fn join(State(g): State<Game>, h: HeaderMap, Json(input): Json<Join>) -> Reply {
    execute(&g, g.player(&h).await?, Intent::Join(input)).await
}

async fn action(State(g): State<Game>, h: HeaderMap, Json(input): Json<Action>) -> Reply {
    execute(&g, g.player(&h).await?, Intent::Action(input)).await
}

async fn execute(g: &Game, p: Player, mut intent: Intent) -> Reply {
    if let Intent::Action(a) = &intent {
        control::require_scope(&p, &a.kind)?;
    } else {
        control::require_scope(&p, "game.join")?;
    }
    let (key, body) = match &intent {
        Intent::Join(j) => (j.key, json!({"join":j})),
        Intent::Action(a) => (a.key, json!({"action":a})),
    };
    let digest = json!(crate::hash_token(&body.to_string()));
    let control_epoch = match &mut intent {
        Intent::Action(a) if !a.kind.starts_with("control.") => a
            .args
            .as_object_mut()
            .and_then(|args| args.remove("control_epoch"))
            .and_then(|epoch| epoch.as_i64()),
        _ => None,
    };
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    let version = lock_identity(&tx, &p.id).await?;
    let saved = lookup(&tx, &p.id, key, Some(&digest)).await;
    if let (Intent::Action(a), Ok(None)) = (&intent, &saved)
        && (a.kind.starts_with("bounty.")
            || a.kind.starts_with("commission.")
            || community::handles(a))
    {
        tx.execute("SELECT pg_advisory_xact_lock(63690124)", &[])
            .await
            .map_err(busy)?;
    }
    let counterparty = match (&intent, &saved) {
        (Intent::Action(a), Ok(None)) if community::handles(a) => {
            community::counterparty(&tx, &p.id, a).await?
        }
        (Intent::Action(a), Ok(None)) if matches!(a.kind.as_str(), "market.buy" | "market.bid") => {
            orders::counterparty(&tx, &p.id, a).await?
        }
        (Intent::Action(a), Ok(None)) if a.kind.starts_with("rental.") => {
            rental::counterparty(&tx, &p.id, a).await?
        }
        (Intent::Action(a), Ok(None)) if a.kind == "bounty.pay" => {
            bounty::counterparty(&tx, &p.id, a).await?
        }
        (Intent::Action(a), Ok(None))
            if a.kind == "social.relation"
                || a.kind == "social.say" && a.args["channel"] == "dm" =>
        {
            a.args
                .get(if a.kind == "social.relation" {
                    "other"
                } else {
                    "target"
                })
                .and_then(Value::as_str)
                .map(str::to_owned)
        }
        _ => None,
    };
    if let (Intent::Action(a), Ok(None)) = (&intent, &saved)
        && matches!(a.kind.as_str(), "village.commit" | "village.upgrade.commit")
    {
        village::lock_commit(&tx, &p.id, a).await?;
    } else {
        lock_players(&tx, &p.id, counterparty.as_deref()).await?;
    }
    if let Some(saved) = saved? {
        return Ok(Json(saved));
    }
    if let Intent::Action(a) = &intent {
        control::authorize(&tx, &p, a, control_epoch).await?;
    }
    work::finish(&tx, &p.id).await?;
    let public_update = matches!(&intent, Intent::Action(a)
        if a.kind == "social.say" && a.args["channel"] != "dm"
        || matches!(a.kind.as_str(), "social.bio" | "social.close" | "bounty.publish"
            | "bounty.claim" | "bounty.pay" | "community.publish" | "community.comment"
            | "community.propose" | "community.discuss" | "community.vote"));
    let lesson = match &intent {
        Intent::Action(a) if a.kind == "farm.harvest" => Some("harvest"),
        Intent::Action(a) if a.kind == "market.sell" => Some("sell"),
        _ => None,
    };
    if let Intent::Action(a) = &intent
        && (a.kind.starts_with("move.")
            || matches!(
                a.kind.as_str(),
                "control.grant"
                    | "control.take"
                    | "control.pause"
                    | "control.revoke"
                    | "work.gather"
                    | "work.fish"
                    | "work.stop"
                    | "farm.till"
                    | "farm.ditch"
                    | "home.assist"
                    | "village.project.assist"
            ))
    {
        if a.kind == "work.stop" {
            tx.execute(
                "UPDATE field_trips SET status='paused',reason='MANUAL' WHERE owner=$1 AND status='running'",
                &[&p.id],
            )
            .await
            .map_err(busy)?;
        } else {
            trip::interrupt(&tx, &p.id).await?;
        }
    }
    let result = match intent {
        Intent::Action(a) if a.kind.starts_with("trip.") && p.actor_kind == "human" => {
            trip::apply(&tx, &p.id, a).await?
        }
        Intent::Action(a) if community::handles(&a) => community::apply(&tx, &p, a).await?,
        Intent::Action(a) if a.kind == "inbox.read" => inbox::read(&tx, &p.id, a.args).await?,
        Intent::Join(j) => enter(&tx, &p, j, version).await?,
        Intent::Action(a) if a.kind.starts_with("control.") => control::apply(&tx, &p, a).await?,
        Intent::Action(a) if a.kind == "appearance.publish" => {
            if a.expected_version != i64::from(version) {
                return Err(conflict("VERSION_CONFLICT", "请重新读取形象版本"));
            }
            appearance::publish(&tx, &p.id, a.args).await?
        }
        Intent::Action(a) if matches!(a.kind.as_str(), "home.save" | "home.restore") => {
            canvas::write(&tx, &p.id, a).await?
        }
        Intent::Action(a) if a.kind == "food.eat" => food::apply(&tx, &p.id, a).await?,
        Intent::Action(a) if a.kind.starts_with("social.") => {
            super::social::apply_frontier(&tx, &p.id, &a.kind, a.args).await?
        }
        Intent::Action(a) if a.kind.starts_with("bounty.") => bounty::apply(&tx, &p.id, a).await?,
        Intent::Action(a) if a.kind.starts_with("livestock.") => {
            livestock::apply(&tx, &p.id, a).await?
        }
        Intent::Action(a) if a.kind.starts_with("commission.") => {
            commission::apply(&tx, &p.id, a).await?
        }
        Intent::Action(a) if a.kind.starts_with("processing.") => {
            processing::apply(&tx, &p.id, a).await?
        }
        Intent::Action(a) if a.kind.starts_with("production.") => {
            production::apply(&tx, &p.id, a).await?
        }
        Intent::Action(a) if a.kind.starts_with("vehicle.") => {
            vehicle::apply(&tx, &p.id, a).await?
        }
        Intent::Action(a) if a.kind.starts_with("rental.") => rental::apply(&tx, &p.id, a).await?,
        Intent::Action(a)
            if a.kind.starts_with("village.")
                && !a.kind.starts_with("village.market.")
                && a.kind != "village.project.assist"
                && !a.kind.starts_with("village.facility.")
                && !a.kind.starts_with("village.granary.") =>
        {
            village::apply(&tx, &p.id, a).await?
        }
        Intent::Action(a) if matches!(a.kind.as_str(), "move.step" | "move.teleport") => {
            world::apply(&tx, &p.id, a).await?
        }
        Intent::Action(a)
            if matches!(
                a.kind.as_str(),
                "work.gather"
                    | "work.fish"
                    | "work.stop"
                    | "home.build"
                    | "home.expand"
                    | "home.assist"
                    | "village.project.assist"
                    | "home.leave"
                    | "market.sell"
                    | "market.rent"
                    | "market.renew"
                    | "market.list"
                    | "market.buy"
                    | "market.bid"
                    | "market.cancel"
                    | "market.claim"
            ) || a.kind.starts_with("farm.")
                || a.kind.starts_with("village.market.")
                || a.kind.starts_with("village.facility.")
                || a.kind.starts_with("village.granary.") =>
        {
            work::apply(&tx, &p.id, a).await?
        }
        _ => return Err(invalid("未知操作")),
    };
    if let Some(skill) = lesson {
        super::community::learn(&tx, &p.id, skill).await?;
    }
    let now: String = tx.query_one("SELECT to_char(clock_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",&[])
        .await.map_err(busy)?.get(0);
    let response = json!({"ok":true,"server_time":now,"key":key,"result":result});
    tx.execute(
        "INSERT INTO receipts(player,key,request,result) VALUES($1,$2,$3,$4)",
        &[&p.id, &key.to_string(), &digest, &response],
    )
    .await
    .map_err(busy)?;
    tx.commit().await.map_err(busy)?;
    let audience = (!public_update).then(|| (p.id.clone(), counterparty.unwrap_or(p.id)));
    let _ = g.updates.send(audience);
    Ok(Json(response))
}

async fn enter(tx: &Transaction<'_>, p: &Player, j: Join, version: i32) -> Result<Value> {
    if let Some(row) = tx.query_opt(
        "UPDATE players SET last_seen=now(),display_name=$2 WHERE id=$1 RETURNING world_id,birth_tower",
        &[&p.id,&p.name]).await.map_err(busy)? {
        return Ok(json!({"resident_id":p.id,"world_id":row.get::<_,String>(0),
            "tower_id":row.get::<_,String>(1),"created":false}));
    }
    let (_, _, x, y) = TOWERS
        .iter()
        .find(|t| t.0 == j.tower_id)
        .ok_or_else(|| invalid("出生塔不存在"))?;
    if !(version == 0 && j.appearance_version == "default")
        && j.appearance_version.as_i64() != Some(i64::from(version))
    {
        return Err(conflict("VERSION_CONFLICT", "请确认当前形象版本"));
    }
    let row=tx.query_opt(
        "SELECT starter FROM economy,worlds WHERE worlds.id=$1 AND open_for_registration FOR SHARE OF worlds,economy",
        &[&j.world_id]).await.map_err(busy)?
        .ok_or_else(||conflict("WORLD_CLOSED","世界不存在或未开放注册"))?;
    let coins = i64::from(row.get::<_, i32>(0));
    let deeds: i32 = tx
        .query_one(
            "INSERT INTO players(id,display_name,world_id,birth_tower,x,y,balance)
         VALUES($1,$2,$3,$4,$5,$6,$7) RETURNING deeds",
            &[
                &p.id,
                &p.name,
                &j.world_id,
                &j.tower_id,
                &(x + CENTER),
                &(y + CENTER),
                &coins,
            ],
        )
        .await
        .map_err(busy)?
        .get(0);
    tx.execute(
        "INSERT INTO ledger(player,key,delta,balance,reason) VALUES($1,'welcome',$2,$2,'开荒补贴')",
        &[&p.id, &coins],
    )
    .await
    .map_err(busy)?;
    Ok(
        json!({"created":true,"resident_id":p.id,"world_id":j.world_id,"tower_id":j.tower_id,
        "x":x,"y":y,"starter_coins":coins,"deeds":deeds,"appearance_version":version}),
    )
}

async fn state(State(g): State<Game>, h: HeaderMap) -> Reply {
    let p = g.player(&h).await?;
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    lock_profile(&tx, &p.id).await?;
    work::finish(&tx, &p.id).await?;
    let row = tx
        .query_opt(include_str!("frontier/state.sql"), &[&p.id, &CENTER])
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NOT_JOINED", "请先选择形象与出生塔"))?;
    let mut data: Value = row.get(0);
    world::describe(&mut data, row.get(1), row.get(2), row.get(3), row.get(4));
    farm::describe(&mut data, row.get(3), row.get(5))?;
    construction::describe(&tx, &p.id, &mut data).await?;
    public_works::describe(&tx, &p.id, &mut data).await?;
    market::describe(&tx, &p.id, &mut data, row.get(6)).await?;
    data["trip"] = tx
        .query_one(
            "SELECT (SELECT to_jsonb(t)-'owner'-'job' FROM field_trips t WHERE owner=$1)",
            &[&p.id],
        )
        .await
        .map_err(busy)?
        .get::<_, Option<Value>>(0)
        .unwrap_or(Value::Null);
    canvas::describe(&mut data);
    if let Some(actions) = data["allowed_actions"].as_array_mut() {
        actions.retain(|a| {
            a.as_str()
                .is_some_and(|kind| control::require_scope(&p, kind).is_ok())
        });
    }
    tx.commit().await.map_err(busy)?;
    Ok(Json(data))
}
