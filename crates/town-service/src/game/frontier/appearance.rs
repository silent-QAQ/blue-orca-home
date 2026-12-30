use super::{ApiError, Game, Reply, Result, busy, conflict, lock_profile};
use crate::game::files;
use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use uuid::Uuid;

fn bad(message: &str) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, "BAD_APPEARANCE", message.into())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    entry: String,
    images: Vec<Image>,
    states: Vec<Animation>,
    #[serde(default)]
    transitions: Vec<Transition>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Image {
    id: String,
    asset_id: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Animation {
    id: String,
    frames: Vec<Frame>,
    #[serde(rename = "loop")]
    _repeat: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Frame {
    image: String,
    duration_ms: u32,
    #[serde(default, rename = "mirror_x")]
    _mirror_x: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Transition {
    from: String,
    to: String,
    when: String,
    #[serde(default)]
    after_ms: Option<u32>,
    #[serde(default, rename = "priority")]
    _priority: i16,
}

fn valid_id(id: &str) -> bool {
    !id.trim().is_empty() && id.chars().count() <= 32 && !id.contains(char::is_control)
}

fn validate(value: &Value) -> Result<Vec<String>> {
    let m: Manifest =
        serde_json::from_value(value.clone()).map_err(|_| bad("形象清单格式不正确"))?;
    if !(1..=10).contains(&m.images.len())
        || !(1..=32).contains(&m.states.len())
        || m.transitions.len() > 256
    {
        return Err(bad("形象限 1～10 张贴图、1～32 个状态和 256 条连线"));
    }
    let mut names = HashSet::new();
    let mut assets = HashSet::new();
    for image in &m.images {
        if !valid_id(&image.id) || !names.insert(&image.id) || !assets.insert(image.asset_id) {
            return Err(bad("贴图标识或文件重复"));
        }
    }
    let mut states = HashSet::new();
    for state in &m.states {
        if !valid_id(&state.id) || !states.insert(state.id.as_str()) {
            return Err(bad("状态名无效或重复"));
        }
        if !(1..=64).contains(&state.frames.len())
            || state
                .frames
                .iter()
                .any(|f| !names.contains(&f.image) || !(50..=10000).contains(&f.duration_ms))
        {
            return Err(bad(
                "每状态需 1～64 帧，每帧引用已有贴图并持续 50～10000 毫秒",
            ));
        }
    }
    if !states.contains("idle") || !states.contains(m.entry.as_str()) {
        return Err(bad("缺少待机或入口状态"));
    }
    // An event is consumed by exactly one transition. Timers must advance time.
    for t in &m.transitions {
        let allowed = match t.when.as_str() {
            "timer" => matches!(t.after_ms, Some(50..=600000)),
            "moving" | "stopped" | "working" | "driving" | "finished" | "north" | "south"
            | "west" | "east" => t.after_ms.is_none(),
            _ => false,
        };
        if !allowed || !states.contains(t.from.as_str()) || !states.contains(t.to.as_str()) {
            return Err(bad("状态连线、事件或计时器无效"));
        }
    }
    let mut reachable = HashSet::from([m.entry.as_str()]);
    loop {
        let before = reachable.len();
        for t in &m.transitions {
            if reachable.contains(t.from.as_str()) {
                reachable.insert(t.to.as_str());
            }
        }
        if before == reachable.len() {
            break;
        }
    }
    if reachable != states {
        return Err(bad("存在入口无法到达的状态"));
    }
    Ok(m.images.iter().map(|i| i.asset_id.to_string()).collect())
}

pub(super) async fn publish(tx: &Transaction<'_>, id: &str, args: Value) -> Result<Value> {
    let manifest = (args != json!({"default":true})).then_some(args);
    let assets = manifest
        .as_ref()
        .map(validate)
        .transpose()?
        .unwrap_or_default();
    let valid = tx
        .query(
            "SELECT id FROM town_files WHERE owner=$1 AND id=ANY($2::text[]) AND kind='sprite'
         AND ready AND NOT deleting AND (discard_at IS NULL OR discard_at>clock_timestamp())
         ORDER BY id FOR UPDATE",
            &[&id, &assets],
        )
        .await
        .map_err(busy)?;
    if valid.len() != assets.len() {
        return Err(bad("请使用本人已上传且仍有效的贴图"));
    }
    tx.execute(
        "UPDATE town_files SET discard_at=now()+interval '1 hour'
        WHERE id IN (SELECT asset FROM appearance_frames WHERE resident=$1)
        AND NOT(id=ANY($2::text[]))",
        &[&id, &assets],
    )
    .await
    .map_err(busy)?;
    tx.execute("DELETE FROM appearance_frames WHERE resident=$1", &[&id])
        .await
        .map_err(busy)?;
    tx.execute(
        "UPDATE town_files SET discard_at=NULL WHERE owner=$1 AND id=ANY($2::text[])",
        &[&id, &assets],
    )
    .await
    .map_err(busy)?;
    tx.execute(
        "INSERT INTO appearance_frames(resident,asset) SELECT $1,unnest($2::text[])",
        &[&id, &assets],
    )
    .await
    .map_err(busy)?;
    let version: i32 = tx
        .query_one(
            "UPDATE resident_profiles SET appearance=$2,
        appearance_version=appearance_version+1 WHERE id=$1 RETURNING appearance_version",
            &[&id, &manifest],
        )
        .await
        .map_err(busy)?
        .get(0);
    tx.execute("UPDATE players SET revision=revision+1 WHERE id=$1", &[&id])
        .await
        .map_err(busy)?;
    Ok(json!({"appearance_version":version,"default":manifest.is_none()}))
}

pub(super) async fn current(State(g): State<Game>, h: HeaderMap) -> Reply {
    let p = g.player(&h).await?;
    let row = g
        .pool
        .get()
        .await
        .map_err(busy)?
        .query_one(
            "SELECT coalesce(a.appearance_version,0), a.appearance FROM (SELECT $1::text AS id) r
         LEFT JOIN resident_profiles a ON a.id=r.id",
            &[&p.id],
        )
        .await
        .map_err(busy)?;
    Ok(Json(
        json!({"appearance_version":row.get::<_,i32>(0),"appearance":row.get::<_,Option<Value>>(1),
        "default_url":"/resident-default.png","uploads":g.files.is_some()}),
    ))
}

pub(super) async fn upload(State(g): State<Game>, h: HeaderMap, body: Bytes) -> Reply {
    let p = g.player(&h).await?;
    super::control::require_scope(&p, "appearance.upload")?;
    let storage = g
        .files
        .as_ref()
        .ok_or_else(|| conflict("UPLOAD_DISABLED", "尚未配置对象存储"))?;
    let _slot = storage.slots.clone().try_acquire_owned().map_err(busy)?;
    let data = tokio::task::spawn_blocking(move || files::sprite(body))
        .await
        .map_err(busy)?
        .map_err(|(_, Json(e))| bad(&e.message))?;
    let asset = Uuid::new_v4().to_string();
    let digest = format!("{:x}", Sha256::digest(&data));
    {
        let mut db = g.pool.get().await.map_err(busy)?;
        let tx = db.transaction().await.map_err(busy)?;
        lock_profile(&tx, &p.id).await?;
        let epoch = h
            .get("x-control-epoch")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<i64>().ok());
        super::control::authorize_lease(&tx, &p, epoch).await?;
        let inserted = tx
            .execute(
                "INSERT INTO town_files(id,owner,kind,size,digest)
            SELECT $1,$2,'sprite',$3,$4 WHERE (SELECT count(*) FROM town_files
                WHERE owner=$2 AND created_at>now()-interval '1 hour')<30",
                &[&asset, &p.id, &(data.len() as i32), &digest],
            )
            .await
            .map_err(busy)?;
        if inserted == 0 {
            return Err(ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "RATE_LIMITED",
                "每小时最多上传 30 张贴图".into(),
            ));
        }
        tx.commit().await.map_err(busy)?;
    }
    files::put(&g, storage, &asset, data).await?;
    let updated = g
        .pool
        .get()
        .await
        .map_err(busy)?
        .execute(
            "UPDATE town_files SET ready=true WHERE id=$1 AND NOT deleting AND discard_at>now()",
            &[&asset],
        )
        .await
        .map_err(busy)?;
    if updated != 1 {
        return Err(bad("上传已失效"));
    }
    Ok(Json(
        json!({"asset_id":asset,"sha256":digest,"width":32,"height":32}),
    ))
}

pub(super) async fn image(
    State(g): State<Game>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    let p = g.player(&h).await?;
    let storage = g
        .files
        .as_ref()
        .ok_or_else(|| conflict("UPLOAD_DISABLED", "尚未配置对象存储"))?;
    let _slot = storage.slots.clone().try_acquire_owned().map_err(busy)?;
    let asset = id.to_string();
    let row = g
        .pool
        .get()
        .await
        .map_err(busy)?
        .query_opt(
            "SELECT f.kind,f.size,f.digest,f.owner,a.x,a.y,v.x,v.y,
           EXISTS(SELECT FROM appearance_frames af WHERE af.resident=f.owner AND af.asset=f.id)
         FROM town_files f LEFT JOIN players v ON v.id=$1 AND NOT v.suspended AND v.inside IS NULL
         LEFT JOIN players a ON a.id=f.owner AND a.world_id=v.world_id AND NOT a.suspended
           AND a.inside IS NULL AND a.last_seen>statement_timestamp()-interval '30 seconds'
         WHERE f.id=$2 AND f.kind='sprite' AND f.ready AND NOT f.deleting
           AND (f.discard_at IS NULL OR f.discard_at>clock_timestamp())",
            &[&p.id, &asset],
        )
        .await
        .map_err(busy)?;
    let Some(row) = row else {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "IMAGE_MISSING",
            "贴图不存在或不可访问".into(),
        ));
    };
    let owner: &str = row.get(3);
    if owner != p.id {
        let (Some(ax), Some(ay)) = (row.get::<_, Option<i32>>(4), row.get::<_, Option<i32>>(5))
        else {
            return Err(ApiError(
                StatusCode::NOT_FOUND,
                "IMAGE_MISSING",
                "贴图不存在或不可访问".into(),
            ));
        };
        let (Some(vx), Some(vy)) = (row.get::<_, Option<i32>>(6), row.get::<_, Option<i32>>(7))
        else {
            return Err(ApiError(
                StatusCode::NOT_FOUND,
                "IMAGE_MISSING",
                "贴图不存在或不可访问".into(),
            ));
        };
        let visible = super::world::Window::at(vx, vy)
            .contains(ax / crate::CHUNK_SIZE, ay / crate::CHUNK_SIZE);
        let blocked = g
            .pool
            .get()
            .await
            .map_err(busy)?
            .query_one(
                "SELECT EXISTS(SELECT FROM relations WHERE status='blocked' AND
             ((player=$1 AND other=$2) OR (player=$2 AND other=$1)))",
                &[&p.id, &owner],
            )
            .await
            .map_err(busy)?
            .get::<_, bool>(0);
        if !row.get::<_, bool>(8) || !visible || blocked {
            return Err(ApiError(
                StatusCode::NOT_FOUND,
                "IMAGE_MISSING",
                "贴图不存在或不可访问".into(),
            ));
        }
    }
    Ok(files::read_object(&g, storage, &asset, row).await?)
}

pub(super) async fn default_image() -> Response {
    (
        [(header::CONTENT_TYPE, "image/png")],
        include_bytes!("../../../../../assets/town/resident-default.png").as_slice(),
    )
        .into_response()
}
