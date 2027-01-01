use super::{
    CHUNK_SIZE, CROP_CATALOG, ErrorBody, WORLD_SIZE, build_chunk, decoration_at, error, tile_at,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    routing::{get, post},
};
use deadpool_postgres::{Manager, Pool, Transaction};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::BTreeMap, env, sync::Arc, time::Duration};
use tokio::sync::{Semaphore, broadcast};
use tokio_postgres::NoTls;
use uuid::Uuid;
mod assets;
mod bounty;
mod community;
mod coop;
mod exchange;
mod files;
mod frontier;
mod social;

type Failure = (StatusCode, Json<ErrorBody>);
type Result<T> = std::result::Result<T, Failure>;
type Reply = Result<Json<Value>>;
fn invalid(msg: &'static str) -> Failure {
    error(StatusCode::BAD_REQUEST, "invalid_action", msg)
}
fn conflict(msg: &'static str) -> Failure {
    error(StatusCode::CONFLICT, "conflict", msg)
}
fn denied() -> Failure {
    error(StatusCode::UNAUTHORIZED, "invalid_token", "请重新登录")
}
fn busy<T>(_: T) -> Failure {
    error(
        StatusCode::SERVICE_UNAVAILABLE,
        "game_busy",
        "服务暂不可用，请稍后重试",
    )
}
#[derive(Clone)]
struct Game {
    frontier_mode: bool,
    files: Option<Arc<files::Storage>>,
    pool: Pool,
    http: reqwest::Client,
    account: String,
    workers: Arc<Semaphore>,
    updates: broadcast::Sender<Option<(String, String)>>,
}
#[derive(Deserialize)]
struct Identity {
    #[serde(default = "crate::all_scopes")]
    scopes: Vec<String>,
    resident_id: Option<String>,
    verified: bool,
    display_name: String,
    actor_kind: String,
    client_id: String,
    #[serde(default)]
    active_agent_client_id: Option<String>,
    expires_at: u64,
    server_time: u64,
}
struct Player {
    scopes: Vec<String>,
    id: String,
    name: String,
    actor_kind: String,
    client_id: String,
    active_agent_client_id: Option<String>,
}
impl Game {
    async fn identify(&self, token: &str) -> Result<Player> {
        if token.is_empty() || token.len() > 256 || !token.is_ascii() {
            return Err(denied());
        }
        let res = self
            .http
            .get(&self.account)
            .bearer_auth(token)
            .send()
            .await
            .map_err(busy)?;
        if res.status() == StatusCode::UNAUTHORIZED {
            return Err(denied());
        }
        if !res.status().is_success() {
            return Err(busy(()));
        }
        let info: Identity = res.json().await.map_err(busy)?;
        // Legacy handlers have no action-level scopes. Never accept a restricted
        // credential there as if it were a full-access credential.
        if info.actor_kind == "agent"
            && (!info.scopes.iter().any(|s| s == "observe")
                || (!self.frontier_mode
                    && crate::all_scopes().iter().any(|s| !info.scopes.contains(s))))
        {
            return Err(denied());
        }
        if !matches!(info.actor_kind.as_str(), "human" | "agent")
            || info.client_id.is_empty()
            || info.expires_at <= info.server_time
        {
            return Err(denied());
        }
        let id = info
            .resident_id
            .filter(|id| !id.is_empty() && info.verified)
            .ok_or_else(denied)?;
        Ok(Player {
            scopes: info.scopes,
            id,
            name: info.display_name,
            actor_kind: info.actor_kind,
            client_id: info.client_id,
            active_agent_client_id: info.active_agent_client_id,
        })
    }
    async fn player(&self, h: &HeaderMap) -> Result<Player> {
        self.identify(
            h.get(header::AUTHORIZATION)
                .and_then(|s| s.to_str().ok())
                .and_then(|s| s.strip_prefix("Bearer "))
                .ok_or_else(denied)?,
        )
        .await
    }
}
pub async fn game_router() -> std::result::Result<Router, Box<dyn std::error::Error + Send + Sync>>
{
    let origin = reqwest::Url::parse(&env::var("GAME_ACCOUNT_ORIGIN")?)?;
    if !(origin.scheme() == "https"
        || origin.scheme() == "http" && origin.host_str() == Some("127.0.0.1"))
        || origin.path() != "/"
        || origin.password().is_some()
        || !origin.username().is_empty()
        || origin.query().is_some()
        || origin.fragment().is_some()
    {
        return Err("expected account HTTPS origin or local tunnel".into());
    }
    let cfg = env::var("GAME_DATABASE_URL")?.parse::<tokio_postgres::Config>()?;
    if cfg
        .get_hosts()
        .iter()
        .any(|h| matches!(h,tokio_postgres::config::Host::Tcp(t) if t!="127.0.0.1"&&t!="::1"))
    {
        return Err("game database must be local".into());
    }
    let pool = Pool::builder(Manager::new(cfg, NoTls))
        .max_size(12)
        .build()?;
    let mut conn = pool.get().await?;
    let tx = conn.transaction().await?;
    if tx.query_one("SELECT to_regclass('town_account_schema') IS NOT NULL OR to_regclass('accounts') IS NOT NULL",&[]).await?.get::<_,bool>(0){return Err("refusing to install game tables into account database".into())}
    tx.batch_execute("SELECT pg_advisory_xact_lock(63690123);CREATE TABLE IF NOT EXISTS game_schema(version integer PRIMARY KEY)").await?;
    if tx
        .query_opt("SELECT version FROM game_schema WHERE version=1", &[])
        .await?
        .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_001.sql"))
            .await?;
    }
    if tx
        .query_opt("SELECT version FROM game_schema WHERE version=2", &[])
        .await?
        .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_002.sql"))
            .await?;
    }
    if tx
        .query_opt("SELECT version FROM game_schema WHERE version=3", &[])
        .await?
        .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_003.sql"))
            .await?;
    }
    if tx
        .query_opt("SELECT version FROM game_schema WHERE version=4", &[])
        .await?
        .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_004.sql"))
            .await?;
    }
    if tx
        .query_opt("SELECT version FROM game_schema WHERE version=5", &[])
        .await?
        .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_005.sql"))
            .await?;
    }
    if tx
        .query_opt("SELECT version FROM game_schema WHERE version=6", &[])
        .await?
        .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_006.sql"))
            .await?;
    }
    if tx
        .query_opt("SELECT version FROM game_schema WHERE version=7", &[])
        .await?
        .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_007.sql"))
            .await?;
    }
    if tx
        .query_opt("SELECT version FROM game_schema WHERE version=8", &[])
        .await?
        .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_008.sql"))
            .await?;
    }
    if tx
        .query_opt("SELECT version FROM game_schema WHERE version=9", &[])
        .await?
        .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_009.sql"))
            .await?;
    }
    if tx
        .query_opt("SELECT version FROM game_schema WHERE version=10", &[])
        .await?
        .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_010.sql"))
            .await?;
    }
    let installed = tx
        .query_opt("SELECT version FROM game_schema WHERE version=11", &[])
        .await?
        .is_some();
    let frontier_mode = match env::var("GAME_RULESET").as_deref() {
        Ok("frontier") => true,
        Ok("legacy") if installed => {
            return Err("frontier database cannot run legacy routes".into());
        }
        Ok("legacy") => false,
        Err(env::VarError::NotPresent) => installed,
        _ => return Err("GAME_RULESET must be legacy or frontier".into()),
    };
    if frontier_mode && !installed {
        tx.batch_execute(include_str!("../migrations/game_011.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=12", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_012.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=13", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_013.sql"))
            .await?;
        let catalogue: Value =
            serde_json::from_str(include_str!("../../../docs/town-spec/crops.v4.2.json"))?;
        let count = tx
            .execute(
                "UPDATE prices p SET crop_name=c.name,seed=c.seed_coins,seconds=c.grow_minutes*60,
            price=c.sell_coins,shelf=c.shelf_hours*3600,wet=c.wet
            FROM jsonb_to_recordset($1) c(id smallint,name text,seed_coins int,grow_minutes int,
                sell_coins int,shelf_hours int,wet bool) WHERE p.id=c.id",
                &[&catalogue["crops"]],
            )
            .await?;
        if count != 15 {
            return Err("incomplete frontier crop catalogue".into());
        }
        tx.batch_execute("ALTER TABLE prices ALTER COLUMN crop_name SET NOT NULL")
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=14", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_014.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=15", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_015.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=16", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_016.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=17", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_017.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=18", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_018.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=19", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_019.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=20", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_020.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=21", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_021.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=22", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_022.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=23", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_023.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=24", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_024.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=25", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_025.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=26", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_026.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=27", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_027.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=28", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_028.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=29", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_029.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=30", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_030.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=31", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_031.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=32", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_032.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=33", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_033.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=34", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_034.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=35", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_035.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=36", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_036.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=37", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_037.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=38", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_038.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=39", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_039.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=40", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_040.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=41", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_041.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=42", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_042.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=43", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_043.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=44", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_044.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=45", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_045.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=46", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_046.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=47", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_047.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=48", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_048.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=49", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_049.sql"))
            .await?;
    }
    if frontier_mode
        && tx
            .query_opt("SELECT version FROM game_schema WHERE version=50", &[])
            .await?
            .is_none()
    {
        tx.batch_execute(include_str!("../migrations/game_050.sql"))
            .await?;
    }
    if frontier_mode {
        for (version, migration) in [
            (51_i32, include_str!("../migrations/game_051.sql")),
            (52_i32, include_str!("../migrations/game_052.sql")),
            (53_i32, include_str!("../migrations/game_053.sql")),
            (54_i32, include_str!("../migrations/game_054.sql")),
            (55_i32, include_str!("../migrations/game_055.sql")),
            (56_i32, include_str!("../migrations/game_056.sql")),
        ] {
            if tx
                .query_opt(
                    "SELECT version FROM game_schema WHERE version=$1",
                    &[&version],
                )
                .await?
                .is_none()
            {
                tx.batch_execute(migration).await?;
            }
        }
    }
    tx.commit().await?;
    let game = Game {
        frontier_mode,
        files: files::Storage::from_env()?,
        pool,
        http: reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()?,
        account: origin.join("api/v1/me")?.into(),
        workers: Arc::new(Semaphore::new(3)),
        updates: broadcast::channel(32).0,
    };
    files::schedule(game.clone());
    if frontier_mode {
        frontier::schedule(game.clone());
        return Ok(frontier::routes().with_state(game));
    }
    exchange::schedule(game.clone());
    community::schedule(game.clone());
    Ok(Router::new()
        .route("/api/v1/community/{section}", get(community::read))
        .route("/api/v1/market", get(exchange::list))
        .merge(assets::routes("/"))
        .route("/healthz", get(health))
        .route("/api/v1/worlds", get(worlds))
        .route("/api/v1/worlds/{world}/chunks/{x}/{y}", get(chunk))
        .route("/api/v1/game/join", post(join))
        .route("/api/v1/game/state", get(state))
        .route("/api/v1/game/action", post(action))
        .route("/api/v1/game/home/{layer}", get(home))
        .route("/api/v1/social", get(social::feed))
        .route("/api/v1/coop", get(coop::list))
        .route("/api/v1/live", get(social::live))
        .layer(DefaultBodyLimit::max(16384))
        .route(
            "/api/v1/files/{id}",
            get(files::download)
                .post(files::upload)
                .layer(DefaultBodyLimit::max(files::MAX)),
        )
        .with_state(game))
}
async fn health(State(g): State<Game>) -> Reply {
    g.pool
        .get()
        .await
        .map_err(busy)?
        .simple_query("SELECT 1")
        .await
        .map_err(busy)?;
    Ok(Json(
        json!({"ok":true,"service":"town-game","server_time":super::now()}),
    ))
}
async fn worlds(State(g): State<Game>) -> Reply {
    let rows = g
        .pool
        .get()
        .await
        .map_err(busy)?
        .query(
            "SELECT id,name,open_for_registration FROM worlds ORDER BY id",
            &[],
        )
        .await
        .map_err(busy)?;
    Ok(Json(json!(rows.iter().map(|r|json!({"id":r.get::<_,String>(0),"name":r.get::<_,String>(1),"open":r.get::<_,bool>(2),"width":WORLD_SIZE,"height":WORLD_SIZE,"chunk_size":CHUNK_SIZE})).collect::<Vec<_>>())))
}
async fn join(State(g): State<Game>, h: HeaderMap, _body: axum::body::Bytes) -> Reply {
    let p = g.player(&h).await?;
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    tx.execute("SELECT pg_advisory_xact_lock(hashtext($1))", &[&p.id])
        .await
        .map_err(busy)?;
    if tx
        .query_opt(
            "UPDATE players SET display_name=$2,last_seen=now() WHERE id=$1 RETURNING id",
            &[&p.id, &p.name],
        )
        .await
        .map_err(busy)?
        .is_none()
    {
        let row=tx.query_opt("UPDATE worlds SET next_plot=next_plot+1 WHERE id=(SELECT id FROM worlds WHERE open_for_registration AND next_plot<250000 ORDER BY next_plot,id LIMIT 1 FOR UPDATE) RETURNING id,next_plot-1,(SELECT starter FROM economy)",&[]).await.map_err(busy)?.ok_or_else(||conflict("暂无开放的空地"))?;
        let slot: i32 = row.get(1);
        let w: String = row.get(0);
        let coins = i64::from(row.get::<_, i32>(2));
        // Allocate rings around the central crossroads, 16x16 lots with four cells between lots.
        let (ox, oy) = plot(slot);
        tx.execute("INSERT INTO players(id,display_name,world_id,ox,oy,x,y,balance) VALUES($1,$2,$3,$4,$5,$4+8,$5+8,$6)",&[&p.id,&p.name,&w,&ox,&oy,&coins]).await.map_err(busy)?;
        tx.execute("INSERT INTO ledger(player,key,delta,balance,reason) VALUES($1,'welcome',$2,$2,'安家补贴')",&[&p.id,&coins]).await.map_err(busy)?;
    }
    tx.commit().await.map_err(busy)?;
    drop(db);
    snapshot(&g, &p.id).await
}
fn plot(n: i32) -> (i32, i32) {
    let k = (n as f64).sqrt() as i32;
    let a = n - k * k;
    let (u, v) = if a <= k { (k, a) } else { (2 * k - a, k) };
    let center = |i: i32| (if i % 2 == 0 { 250 + i / 2 } else { 249 - i / 2 }) * 20 + 2;
    (center(u), center(v))
}
async fn state(State(g): State<Game>, h: HeaderMap) -> Reply {
    snapshot(&g, &g.player(&h).await?.id).await
}
const MISSING: &str = "请先进入小镇";
async fn snapshot(g: &Game, id: &str) -> Reply {
    let db = g.pool.get().await.map_err(busy)?;
    let r = db
        .query_opt(include_str!("game/snapshot.sql"), &[&id])
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict(MISSING))?;
    let mut data: Value = r.get(0);
    data["uploads"] = json!(g.files.is_some());
    let mut farm: Farm = serde_json::from_value(data["farm"].take()).map_err(busy)?;
    farm.bag
        .retain(|b| b.expires > data["now"].as_i64().unwrap_or_default());
    data["farm"] = json!(farm);
    let day = (data["now"].as_i64().ok_or_else(|| busy(()))? + 28800) / 86400;
    if data["farm"]["day"] != day {
        data["farm"]["income"] = json!(0);
    }

    let prices = db
        .query("SELECT to_jsonb(p) FROM prices p ORDER BY id", &[])
        .await
        .map_err(busy)?;
    data["crops"] = Value::Array(
        prices
            .into_iter()
            .map(|row| {
                let mut c: Value = row.get(0);
                let i = c["id"].as_u64().unwrap_or_default() as usize;
                c["name"] = json!(CROP_CATALOG.get(i));
                c["multiplier"] = json!(bonus(day, i));
                c
            })
            .collect(),
    );
    db.execute(
        "UPDATE players SET last_seen=now() WHERE id=$1 AND last_seen<now()-interval '10 seconds'",
        &[&id],
    )
    .await
    .map_err(busy)?;
    Ok(Json(data))
}
fn bonus(day: i64, crop: usize) -> i64 {
    let mut order = std::array::from_fn::<_, 15, _>(|i| i);
    order.sort_by_cached_key(|i| super::hash_token(&format!("blue-bay:{day}:{i}")));
    if order[..3].contains(&crop) { 2 } else { 1 }
}
async fn chunk(
    State(g): State<Game>,
    Path((w, cx, cy)): Path<(String, i32, i32)>,
) -> Result<Json<super::ChunkResponse>> {
    let permit = g.workers.try_acquire_owned().map_err(busy)?;
    let db = g.pool.get().await.map_err(busy)?;
    let seed: i64 = db
        .query_opt("SELECT seed FROM worlds WHERE id=$1", &[&w])
        .await
        .map_err(busy)?
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "world_missing", "世界不存在"))?
        .get(0);
    drop(db);
    let mut c = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        build_chunk(w, seed as u64, cx, cy)
    })
    .await
    .map_err(busy)??;
    let x = cx * CHUNK_SIZE;
    let y = cy * CHUNK_SIZE;
    let rows=g.pool.get().await.map_err(busy)?.query("SELECT ox,oy FROM players WHERE world_id=$1 AND ox BETWEEN $2 AND $3 AND oy BETWEEN $4 AND $5",&[&c.world_id,&(x-17),&(x+CHUNK_SIZE+1),&(y-17),&(y+CHUNK_SIZE+1)]).await.map_err(busy)?;
    for r in rows {
        let ox: i32 = r.get(0);
        let oy: i32 = r.get(1);
        for j in (oy - 2).max(y)..(oy + 18).min(y + c.height) {
            for i in (ox - 2).max(x)..(ox + 18).min(x + c.width) {
                c.tiles[((j - y) * c.width + i - x) as usize] = lot_tile(i - ox, j - oy);
            }
        }
        c.decorations
            .retain(|d| !(in_lot(d.x - ox) && in_lot(d.y - oy)));
    }
    let overlays=g.pool.get().await.map_err(busy)?.query(
        "SELECT x,y,tile FROM terrain_overlays WHERE world_id=$1 AND x BETWEEN $2 AND $3 AND y BETWEEN $4 AND $5",
        &[&c.world_id,&x,&(x+c.width-1),&y,&(y+c.height-1)]
    ).await.map_err(busy)?;
    for overlay in overlays {
        let i = overlay.get::<_, i32>(0) - x;
        let j = overlay.get::<_, i32>(1) - y;
        c.tiles[(j * c.width + i) as usize] = overlay.get::<_, i16>(2) as u8;
    }
    Ok(Json(c))
}
fn in_lot(d: i32) -> bool {
    (-2..18).contains(&d)
}
fn lot_tile(x: i32, y: i32) -> u8 {
    if (0..16).contains(&x) && (0..16).contains(&y) {
        0
    } else {
        5
    }
}
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Farm {
    fields: BTreeMap<String, Field>,
    bag: Vec<Batch>,
    day: i64,
    income: i64,
}
#[derive(Serialize, Deserialize)]
struct Field {
    wet: bool,
    plant: Option<Plant>,
}
#[derive(Serialize, Deserialize)]
struct Plant {
    crop: i16,
    ready: i64,
    shelf: i64,
}
#[derive(Serialize, Deserialize)]
struct Batch {
    id: Uuid,
    crop: i16,
    expires: i64,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, tag = "type", rename_all = "snake_case")]
enum Action {
    Community {
        task: community::Task,
    },
    Market {
        order: exchange::Order,
    },
    Cooperate {
        task: coop::Task,
    },
    Landscape {
        x: i32,
        y: i32,
        tile: i16,
    },
    Offer {
        text: String,
        amount: i32,
    },
    Bounty {
        id: i64,
        op: String,
    },
    Acknowledge {
        through: i64,
    },
    Step {
        dx: i32,
        dy: i32,
    },
    Till {
        x: i32,
        y: i32,
        wet: bool,
    },
    Sow {
        x: i32,
        y: i32,
        crop: i16,
    },
    Harvest {
        x: i32,
        y: i32,
    },
    Sell {
        batch: Uuid,
    },
    Design {
        layer: i16,
        revision: i32,
        cells: Vec<u8>,
    },
    Restore {
        layer: i16,
        revision: i32,
        source: i32,
    },
    Say {
        channel: String,
        target: Option<String>,
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        attachment: Option<Uuid>,
    },
    Bio {
        text: String,
    },
    #[serde(rename = "reset_sprite")]
    ResetSprite,
    Relation {
        other: String,
        op: String,
    },
    Close {
        id: i64,
    },
    Report {
        id: i64,
    },
    Read {
        other: String,
        through: i64,
    },
}
#[derive(Deserialize)]
struct Command {
    key: Uuid,
    #[serde(flatten)]
    action: Action,
}
fn check_step(pos: (i32, i32), delta: (i32, i32), last: i64, ms: i64) -> Result<(i32, i32)> {
    let (dx, dy) = delta;
    if dx.unsigned_abs().saturating_add(dy.unsigned_abs()) != 1 {
        return Err(invalid("每次只能上下左右移动一格"));
    }
    let (x, y) = (pos.0 + dx, pos.1 + dy);
    if !(0..WORLD_SIZE).contains(&x) || !(0..WORLD_SIZE).contains(&y) {
        return Err(invalid("已到世界边界"));
    }
    if ms - last < (1000.0 / super::MAX_SPEED_CELLS_PER_SECOND).ceil() as i64 {
        return Err(error(
            StatusCode::TOO_MANY_REQUESTS,
            "speed_limit",
            "请稍等再走下一步",
        ));
    }
    Ok((x, y))
}
impl Farm {
    fn harvest(&mut self, cell: &str, time: i64) -> Result<()> {
        self.bag.retain(|item| item.expires > time);
        let field = self.fields.get_mut(cell).ok_or_else(|| invalid("未开垦"))?;
        let plant = field.plant.as_ref().ok_or_else(|| invalid("未播种"))?;
        if plant.ready > time {
            return Err(invalid("尚未成熟"));
        }
        if self.bag.len() >= 100 {
            return Err(conflict("仓库已满"));
        }
        self.bag.push(Batch {
            id: Uuid::new_v4(),
            crop: plant.crop,
            expires: time + plant.shelf,
        });
        field.plant = None;
        Ok(())
    }
}

fn own_cell((ox, oy): (i32, i32), (px, py): (i32, i32), (x, y): (i32, i32)) -> Result<String> {
    if !(ox..ox + 16).contains(&x) || !(oy..oy + 16).contains(&y) {
        return Err(invalid("只能在自己的地皮上操作"));
    }
    if px.abs_diff(x) + py.abs_diff(y) > 1 {
        return Err(invalid("请走到地块旁边"));
    }
    Ok(format!("{x},{y}"))
}
fn walkable(seed: u64, x: i32, y: i32) -> bool {
    let tile = tile_at(seed, x, y);
    !matches!(tile, 3 | 4) && !matches!(decoration_at(seed, x, y, tile), Some(0..=9 | 25..=31))
}
async fn action(State(g): State<Game>, h: HeaderMap, Json(cmd): Json<Command>) -> Reply {
    let p = g.player(&h).await?;
    let key = cmd.key.to_string();
    let request = serde_json::to_value(&cmd.action).map_err(busy)?;
    let digest = super::hash_token(&request.to_string());
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    if matches!(
        &cmd.action,
        Action::Market { .. }
            | Action::Community { .. }
            | Action::Relation { .. }
            | Action::Offer { .. }
    ) {
        exchange::lock(&tx).await?;
    }
    // Lock both residents in a stable order before the normal caller row lock.
    // An invitation, a relationship change and a harvest cannot overtake each other.
    if let Action::Cooperate { task } = &cmd.action {
        coop::lock_pair(&tx, &p.id, task).await?;
    }
    if let Action::Relation { other, .. }
    | Action::Say {
        target: Some(other),
        ..
    } = &cmd.action
    {
        tx.execute(
            "SELECT pg_advisory_xact_lock(hashtext(least($1::text,$2::text)))",
            &[&p.id, other],
        )
        .await
        .map_err(busy)?;
    }
    // Serialize settlements before acquiring player locks: two owners may be paying each other.
    if matches!(cmd.action, Action::Bounty { .. }) {
        tx.execute("SELECT pg_advisory_xact_lock(63690124)", &[])
            .await
            .map_err(busy)?;
    }
    let row = tx
        .query_opt(
            "SELECT x,y,ox,oy,world_id,last_move,farm,balance,seed,inside,suspended FROM players
         JOIN worlds ON world_id=worlds.id WHERE players.id=$1 FOR NO KEY UPDATE OF players",
            &[&p.id],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict(MISSING))?;
    if row.get::<_, bool>(10) {
        return Err(conflict("当前居民已暂停操作"));
    }
    if let Some(r) = tx
        .query_opt(
            "SELECT request,result FROM receipts WHERE player=$1 AND key=$2",
            &[&p.id, &key],
        )
        .await
        .map_err(busy)?
    {
        if r.get::<_, Value>(0) != json!(digest) {
            return Err(conflict("请求编号已用于其他操作"));
        }
        return Ok(Json(r.get(1)));
    }
    let ms: i64 = tx
        .query_one(
            "SELECT floor(extract(epoch from clock_timestamp())*1000)::bigint",
            &[],
        )
        .await
        .map_err(busy)?
        .get(0);
    let time = ms / 1000;
    let day = (time + 28800) / 86400;
    let (px, py, ox, oy): (i32, i32, i32, i32) = (row.get(0), row.get(1), row.get(2), row.get(3));
    let w: String = row.get(4);

    let balance: i64 = row.get(7);
    if row.get::<_, Option<String>>(9).is_some()
        && matches!(
            &cmd.action,
            Action::Step { .. }
                | Action::Till { .. }
                | Action::Sow { .. }
                | Action::Harvest { .. }
                | Action::Landscape { .. }
                | Action::Cooperate { .. }
        )
    {
        return Err(conflict("请先离开室内"));
    }
    if matches!(&cmd.action, Action::Offer { .. })
        || matches!(&cmd.action,Action::Bounty{op,..} if op=="claim")
    {
        let active:i64=tx.query_one("SELECT count(*) FROM posts WHERE channel='help' AND reward>0 AND NOT closed AND (sender=$1 OR worker=$1)",&[&p.id]).await.map_err(busy)?.get(0);
        if active >= 20 {
            return Err(conflict("请先处理进行中的悬赏，最多同时参与 20 项"));
        }
    }
    let mut result = json!({"ok":true});
    let recipients = match &cmd.action {
        Action::Community { .. } => Some((p.id.clone(), p.id.clone())),
        Action::Cooperate { task } => Some((p.id.clone(), task.other.clone())),
        Action::Say {
            channel,
            target: Some(other),
            ..
        } if channel == "dm" => Some((p.id.clone(), other.clone())),
        Action::Relation { other, .. } | Action::Read { other, .. } => {
            Some((p.id.clone(), other.clone()))
        }
        Action::Market {
            order: exchange::Order::Claim { .. },
        }
        | Action::Report { .. } => Some((p.id.clone(), p.id.clone())),
        _ => None,
    };
    let mut notify = false;
    if matches!(cmd.action,Action::Say{..}|Action::Offer{..}) && tx.query_one(
        "SELECT count(*) FROM posts WHERE sender=$1 AND created_at>now()-interval '1 minute'",&[&p.id]
    ).await.map_err(busy)?.get::<_,i64>(0)>=30 {
        return Err(error(StatusCode::TOO_MANY_REQUESTS,"slow_down","发言过于频繁，请稍后再试"));
    }
    match cmd.action {
        Action::ResetSprite => {
            // The caller's player row is already locked for this transaction.
            tx.execute(
                "UPDATE town_files SET discard_at=now()
                 WHERE id=(SELECT sprite FROM players WHERE id=$1) AND owner=$1 AND kind='sprite'",
                &[&p.id],
            )
            .await
            .map_err(busy)?;
            tx.execute("UPDATE players SET sprite=NULL WHERE id=$1", &[&p.id])
                .await
                .map_err(busy)?;
            notify = true;
        }
        Action::Community { task } => {
            if p.actor_kind != "human"
                && matches!(
                    &task,
                    community::Task::Configure { .. }
                        | community::Task::Suspend { .. }
                        | community::Task::World { .. }
                        | community::Task::Review { .. }
                        | community::Task::Moderate { .. }
                        | community::Task::Resolve { .. }
                )
            {
                return Err(denied());
            }
            result = community::write(&tx, &p.id, &key, task, time).await?;
            notify = true;
        }
        Action::Market { order } => {
            result = exchange::execute(&tx, &p.id, order).await?;
            notify = true;
        }
        Action::Cooperate { task } => {
            result = coop::perform(&tx, &p.id, task, time).await?;
            notify = true;
        }
        Action::Landscape { x, y, tile } => {
            let k = own_cell((ox, oy), (px, py), (x, y))?;
            let farm: Farm = serde_json::from_value(row.get(6)).map_err(busy)?;
            if farm.fields.contains_key(&k) {
                return Err(conflict("不能覆盖已有农田"));
            }
            let source = tx
                .query_opt(
                    "SELECT tile FROM terrain_overlays WHERE world_id=$1 AND x=$2 AND y=$3",
                    &[&w, &x, &y],
                )
                .await
                .map_err(busy)?
                .map(|r| r.get::<_, i16>(0))
                .unwrap_or(0);
            let price = i64::from(
                tx.query_opt(
                    "SELECT price FROM terrain_cost WHERE source=$1 AND dest=$2",
                    &[&source, &tile],
                )
                .await
                .map_err(busy)?
                .ok_or_else(|| invalid("该改造不可用"))?
                .get::<_, i32>(0),
            );
            if balance < price {
                return Err(conflict("鲸币不足"));
            }
            if tile == 0 {
                tx.execute(
                    "DELETE FROM terrain_overlays WHERE world_id=$1 AND x=$2 AND y=$3",
                    &[&w, &x, &y],
                )
                .await
                .map_err(busy)?;
            } else {
                tx.execute("INSERT INTO terrain_overlays VALUES($1,$2,$3,$4) ON CONFLICT(world_id,x,y) DO UPDATE SET tile=excluded.tile",&[&w,&x,&y,&tile]).await.map_err(busy)?;
            }
            tx.execute(
                "UPDATE players SET balance=$2 WHERE id=$1",
                &[&p.id, &(balance - price)],
            )
            .await
            .map_err(busy)?;
            tx.execute("INSERT INTO ledger(player,key,delta,balance,reason) VALUES($1,$2,$3,$4,'地形改造')",&[&p.id,&key,&(-price),&(balance-price)]).await.map_err(busy)?;
            result = json!({"coins":balance-price,"delta":-price,"tile":tile});
        }
        Action::Offer { text, amount } => {
            bounty::create(&tx, &p.id, &text, amount).await?;
            notify = true;
        }
        Action::Bounty { id, op } => {
            bounty::change(&tx, &p.id, id, &op).await?;
            notify = true;
        }
        Action::Acknowledge { through } => {
            tx.execute(
                "UPDATE inbox SET seen=true WHERE owner=$1 AND id<=$2 AND NOT seen",
                &[&p.id, &through],
            )
            .await
            .map_err(busy)?;
        }
        Action::Step { dx, dy } => {
            let (x, y) = check_step((px, py), (dx, dy), row.get(5), ms)?;
            let lot = tx
                .query_opt(
                    "SELECT ox,oy FROM players WHERE world_id=$1 AND ox=$2 AND oy=$3",
                    &[&w, &(x / 20 * 20 + 2), &(y / 20 * 20 + 2)],
                )
                .await
                .map_err(busy)?;
            if lot.is_none() && !walkable(row.get::<_, i64>(8) as u64, x, y) {
                return Err(invalid("水面、树木或岩石挡住了去路"));
            }
            tx.execute(
                "UPDATE players SET x=$2,y=$3,last_move=$4,last_seen=now() WHERE id=$1",
                &[&p.id, &x, &y, &ms],
            )
            .await
            .map_err(busy)?;
            result = json!({"x":x,"y":y});
        }
        Action::Design {
            layer,
            revision,
            cells,
        } => {
            save(&tx, &p.id, layer, revision, json!(cells)).await?;
        }
        Action::Restore {
            layer,
            revision,
            source,
        } => {
            let cells = design(&tx, &p.id, layer, Some(source)).await?;
            save(&tx, &p.id, layer, revision, cells["cells"].clone()).await?;
        }
        a @ (Action::Till { .. }
        | Action::Sow { .. }
        | Action::Harvest { .. }
        | Action::Sell { .. }) => {
            let e = tx
                .query_one("SELECT dry,wet,daily_cap FROM economy", &[])
                .await
                .map_err(busy)?;
            let mut farm: Farm = serde_json::from_value(row.get(6)).map_err(busy)?;
            farm.bag.retain(|b| b.expires > time);
            if farm.day != day {
                farm.day = day;
                farm.income = 0;
            }
            let cell = |x, y| own_cell((ox, oy), (px, py), (x, y));
            let (delta, reason) = match a {
                Action::Till { x, y, wet } => {
                    let k = cell(x, y)?;
                    if tx
                        .query_opt(
                            "SELECT tile FROM terrain_overlays WHERE world_id=$1 AND x=$2 AND y=$3",
                            &[&w, &x, &y],
                        )
                        .await
                        .map_err(busy)?
                        .is_some()
                    {
                        return Err(conflict("请先将地形恢复成草地"));
                    }
                    if farm.fields.len() >= 8 || farm.fields.contains_key(&k) {
                        return Err(conflict("田地已开垦或已达八格上限"));
                    }
                    farm.fields.insert(k, Field { wet, plant: None });
                    (-i64::from(e.get::<_, i32>(usize::from(wet))), "开垦")
                }
                Action::Sow { x, y, crop } => {
                    let field = farm
                        .fields
                        .get_mut(&cell(x, y)?)
                        .ok_or_else(|| invalid("请先开垦"))?;
                    let c = tx
                        .query_opt(
                            "SELECT seed,seconds,shelf,wet FROM prices WHERE id=$1",
                            &[&crop],
                        )
                        .await
                        .map_err(busy)?
                        .ok_or_else(|| invalid("作物不存在"))?;
                    if field.plant.is_some() || field.wet != c.get::<_, bool>(3) {
                        return Err(invalid("请检查田地类型和空位"));
                    }
                    field.plant = Some(Plant {
                        crop,
                        ready: (ms + 999) / 1000 + i64::from(c.get::<_, i32>(1)),
                        shelf: i64::from(c.get::<_, i32>(2)),
                    });
                    (-i64::from(c.get::<_, i32>(0)), "播种")
                }
                Action::Harvest { x, y } => {
                    farm.harvest(&cell(x, y)?, time)?;
                    community::learn(&tx, &p.id, "harvest").await?;
                    (0, "收获")
                }
                Action::Sell { batch } => {
                    let idx = farm
                        .bag
                        .iter()
                        .position(|b| b.id == batch)
                        .ok_or_else(|| invalid("作物已过期或已出售"))?;
                    let crop = farm.bag.remove(idx).crop;
                    let price = tx
                        .query_one("SELECT price FROM prices WHERE id=$1", &[&crop])
                        .await
                        .map_err(busy)?
                        .get::<_, i32>(0);
                    let income = i64::from(price) * bonus(day, crop as usize);
                    farm.income += income;
                    if farm.income > i64::from(e.get::<_, i32>(2)) {
                        return Err(conflict("今日收购额度不足"));
                    }
                    community::learn(&tx, &p.id, "sell").await?;
                    (income, "收购")
                }
                _ => return Err(invalid("操作无效")),
            };
            if balance + delta < 0 {
                return Err(conflict("鲸币不足"));
            }
            tx.execute(
                "UPDATE players SET balance=$2,farm=$3 WHERE id=$1",
                &[&p.id, &(balance + delta), &json!(farm)],
            )
            .await
            .map_err(busy)?;
            if delta != 0 {
                tx.execute(
                    "INSERT INTO ledger(player,key,delta,balance,reason) VALUES($1,$2,$3,$4,$5)",
                    &[&p.id, &key, &delta, &(balance + delta), &reason],
                )
                .await
                .map_err(busy)?;
            }
            result = json!({"delta":delta,"coins":balance+delta});
        }
        a => {
            social::write(&tx, &p.id, a).await?;
            notify = true;
        }
    }

    tx.execute(
        "INSERT INTO receipts VALUES($1,$2,$3,$4)",
        &[&p.id, &key, &json!(digest), &result],
    )
    .await
    .map_err(busy)?;
    tx.commit().await.map_err(busy)?;
    if notify {
        let _ = g.updates.send(recipients);
    }
    Ok(Json(result))
}
fn size(layer: i16) -> Result<usize> {
    match layer {
        -1..=2 => Ok(1024),
        3 => Ok(256),
        _ => Err(invalid("楼层无效")),
    }
}
async fn design(tx: &Transaction<'_>, id: &str, layer: i16, rev: Option<i32>) -> Result<Value> {
    let n = size(layer)?;
    if rev == Some(0) {
        return Ok(json!({"revision":0,"cells":vec![0u8;n]}));
    }
    let row = tx
        .query_opt(
            "SELECT revision,cells FROM designs WHERE player=$1 AND layer=$2
         AND ($3::int IS NULL OR revision=$3) ORDER BY revision DESC LIMIT 1",
            &[&id, &layer, &rev],
        )
        .await
        .map_err(busy)?;
    match row {
        Some(r) => Ok(json!({"revision":r.get::<_,i32>(0),"cells":r.get::<_,Value>(1)})),
        None if rev.is_some() => Err(invalid("版本不存在")),
        None => Ok(json!({"revision":0,"cells":vec![0u8;n]})),
    }
}
#[derive(Deserialize)]
struct Selection {
    revision: Option<i32>,
}
async fn home(
    State(g): State<Game>,
    h: HeaderMap,
    Path(layer): Path<i16>,
    Query(q): Query<Selection>,
) -> Reply {
    let p = g.player(&h).await?;
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    let selection = design(&tx, &p.id, layer, q.revision).await?;
    tx.commit().await.map_err(busy)?;
    Ok(Json(selection))
}
async fn save(tx: &Transaction<'_>, id: &str, layer: i16, rev: i32, data: Value) -> Result<()> {
    let expected = size(layer)?;
    if !data.as_array().is_some_and(|v| {
        v.len() == expected && v.iter().all(|n| n.as_u64().is_some_and(|i| i < 16))
    }) {
        return Err(invalid("蓝图无效"));
    }
    if rev == i32::MAX || design(tx, id, layer, None).await?["revision"] != rev {
        return Err(conflict("设计已更新，请重新加载"));
    }
    tx.execute(
        "INSERT INTO designs VALUES($1,$2,$3,$4)",
        &[&id, &layer, &(rev + 1), &data],
    )
    .await
    .map_err(busy)?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn movement() {
        assert_eq!(check_step((119, 7), (1, 0), 1000, 1667).unwrap(), (120, 7));
        for d in [(0, 0), (1, 1), (i32::MIN, 0), (2, 0), (-1, 0)] {
            assert!(check_step((0, 0), d, 0, 1000).is_err())
        }
        assert!(check_step((5, 5), (1, 0), 1000, 1666).is_err());
    }
    #[test]
    fn lots() {
        let lots: std::collections::HashSet<_> = (0..250000).map(plot).collect();
        assert_eq!(lots.len(), 250000);
        assert!(
            lots.iter()
                .all(|&(x, y)| x >= 2 && y >= 2 && x <= 9982 && y <= 9982)
        );
    }
    #[test]
    fn specials() {
        for d in 0..30 {
            assert_eq!((0..15).filter(|&i| bonus(d, i) == 2).count(), 3)
        }
    }
    #[test]
    fn edge() {
        let c = build_chunk("bay".into(), 42, 83, 83).unwrap();
        assert_eq!((c.width, c.height, c.tiles.len()), (40, 40, 1600));
        assert!(build_chunk("bay".into(), 42, 84, 0).is_err());
    }
}
