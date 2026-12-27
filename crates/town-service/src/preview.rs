use crate::{CHUNK_SIZE, ChunkResponse, ErrorBody, WORLD_SIZE, build_chunk, error, now};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{StatusCode, header},
    response::Html,
    routing::get,
};
use serde_json::json;
use std::sync::Arc;
use tokio::sync::Semaphore;

const SEED: u64 = 42;
const WORLD: &str = "preview";

pub fn preview_router() -> Router {
    Router::new()
        .route("/", get(|| async { Html(include_str!("preview.html")) }))
        .route("/preview.js", get(|| async { ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], include_str!("preview.js")) }))
        .route("/healthz", get(|| async { Json(json!({"ok":true,"service":"town-game-preview","server_time":now()})) }))
        .route("/api/v1/worlds", get(|| async {
            Json(json!([{"id":WORLD,"width":WORLD_SIZE,"height":WORLD_SIZE,"chunk_size":CHUNK_SIZE,"read_only":true,"server_time":now()}]))
        }))
        .route("/api/v1/worlds/{world}/chunks/{x}/{y}", get(load))
        .with_state(Arc::new(Semaphore::new(2)))
}

async fn load(
    State(workers): State<Arc<Semaphore>>,
    Path((world, x, y)): Path<(String, i32, i32)>,
) -> Result<
    ([(header::HeaderName, &'static str); 1], Json<ChunkResponse>),
    (StatusCode, Json<ErrorBody>),
> {
    if world != WORLD {
        return Err(error(
            StatusCode::NOT_FOUND,
            "world_missing",
            "预览世界不存在",
        ));
    }
    let permit = workers.try_acquire_owned().map_err(|_| {
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "preview_busy",
            "地图繁忙，请稍后重试",
        )
    })?;
    let mut chunk = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        build_chunk(world, SEED, x, y)
    })
    .await
    .map_err(|_| {
        error(
            StatusCode::SERVICE_UNAVAILABLE,
            "preview_unavailable",
            "暂时无法生成地图",
        )
    })??;
    // Preview chunks are immutable for this seed and renderer version.
    chunk.server_time = now();
    Ok(([(header::CACHE_CONTROL, "public, max-age=60")], Json(chunk)))
}
