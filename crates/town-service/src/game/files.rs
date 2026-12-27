use super::{Game, Reply, Result, busy, conflict, invalid};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, State},
    http::HeaderMap,
    response::{IntoResponse, Response},
};
use image::{ImageFormat, ImageReader, Limits};
use rusty_s3::{Bucket, Credentials, S3Action, UrlStyle};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{env, io::Cursor, sync::Arc, time::Duration};
use uuid::Uuid;

pub(super) const MAX: usize = 4 * 1024 * 1024;
pub(super) const SPRITE_MAX: usize = 64 * 1024;
const TTL: Duration = Duration::from_secs(60);

pub(super) struct Storage {
    bucket: Bucket,
    keys: Credentials,
    pub(super) slots: Arc<tokio::sync::Semaphore>,
}

impl Storage {
    pub(super) fn from_env()
    -> std::result::Result<Option<Arc<Self>>, Box<dyn std::error::Error + Send + Sync>> {
        let Ok(endpoint) = env::var("GAME_S3_ENDPOINT") else {
            return Ok(None);
        };
        let url = reqwest::Url::parse(&endpoint)?;
        if !(url.scheme() == "https"
            || url.scheme() == "http" && url.host_str() == Some("127.0.0.1"))
            || url.path() != "/"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("invalid S3 origin".into());
        }
        let name = env::var("GAME_S3_BUCKET")?;
        let access = env::var("GAME_S3_ACCESS")?;
        let secret = env::var("GAME_S3_SECRET")?;
        if name.is_empty() || access.is_empty() || secret.is_empty() {
            return Err("incomplete S3 configuration".into());
        }
        let bucket = Bucket::new(
            url,
            UrlStyle::Path,
            name,
            env::var("GAME_S3_REGION").unwrap_or_else(|_| "us-east-1".into()),
        )?;
        Ok(Some(Arc::new(Self {
            bucket,
            keys: Credentials::new(access, secret),
            slots: Arc::new(tokio::sync::Semaphore::new(6)),
        })))
    }
}

fn avatar(data: Bytes) -> Result<Bytes> {
    let format = image::guess_format(&data).map_err(|_| invalid("无法识别头像"))?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP
    ) {
        return Err(invalid("请使用 PNG、JPEG 或 WebP 头像"));
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    limits.max_alloc = Some(16 * 1024 * 1024);
    let mut reader = ImageReader::with_format(Cursor::new(data), format);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|_| invalid("头像损坏或超过 1024×1024"))?;
    let mut buf = Cursor::new(Vec::new());
    image
        .thumbnail(256, 256)
        .write_to(&mut buf, ImageFormat::Png)
        .map_err(busy)?;
    Ok(buf.into_inner().into())
}

pub(super) fn sprite(data: Bytes) -> Result<Bytes> {
    if data.is_empty() || data.len() > SPRITE_MAX {
        return Err(invalid("角色形象文件不能超过 64 KiB"));
    }
    if image::guess_format(&data).ok() != Some(ImageFormat::Png) {
        return Err(invalid("角色形象必须是 PNG"));
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(32);
    limits.max_image_height = Some(32);
    limits.max_alloc = Some(SPRITE_MAX as u64);
    let decoder = image::codecs::png::PngDecoder::with_limits(Cursor::new(&data), limits)
        .map_err(|_| invalid("角色形象必须是有效的 32×32 PNG"))?;
    if decoder.is_apng().map_err(|_| invalid("PNG 数据异常"))? {
        return Err(invalid("每帧只能使用静态 PNG"));
    }
    let image = image::DynamicImage::from_decoder(decoder)
        .map_err(|_| invalid("角色形象必须是有效的 32×32 PNG"))?;
    if image.width() != 32 || image.height() != 32 {
        return Err(invalid("角色形象必须是 32×32 像素"));
    }
    Ok(data)
}

pub(super) async fn upload(
    State(g): State<Game>,
    h: HeaderMap,
    Path(kind): Path<String>,
    body: Bytes,
) -> Reply {
    let storage = g
        .files
        .as_ref()
        .ok_or_else(|| conflict("暂未开放文件上传"))?;
    let _slot = storage.slots.clone().try_acquire_owned().map_err(busy)?;
    let me = g.player(&h).await?.id;
    if body.is_empty() || body.len() > MAX {
        return Err(invalid("文件大小应在 1 字节至 4 MiB 之间"));
    }
    let data = match kind.as_str() {
        "avatar" => tokio::task::spawn_blocking(move || avatar(body))
            .await
            .map_err(busy)??,
        "sprite" => tokio::task::spawn_blocking(move || sprite(body))
            .await
            .map_err(busy)??,
        "attachment" => body,
        _ => return Err(invalid("文件类型无效")),
    };
    let id = Uuid::new_v4().to_string();
    let digest = format!("{:x}", Sha256::digest(&data));
    {
        let mut db = g.pool.get().await.map_err(busy)?;
        let tx = db.transaction().await.map_err(busy)?;
        tx.query_opt(
            "SELECT id FROM players WHERE id=$1 AND NOT suspended FOR NO KEY UPDATE",
            &[&me],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("请先进入小镇"))?;
        let n=tx.execute("INSERT INTO town_files(id,owner,kind,size,digest)
            SELECT $1,$2,$3,$4,$5 WHERE (SELECT count(*) FROM town_files WHERE owner=$2 AND created_at>now()-interval '1 hour')<30",
            &[&id,&me,&kind,&(data.len() as i32),&digest]).await.map_err(busy)?;
        if n != 1 {
            return Err(conflict("每小时最多上传 30 个文件"));
        }
        tx.commit().await.map_err(busy)?;
    }
    put(&g, storage, &id, data).await?;
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    let p = tx
        .query_opt(
            "SELECT avatar,sprite FROM players WHERE id=$1 AND NOT suspended FOR NO KEY UPDATE",
            &[&me],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("账号不可用"))?;
    let count=tx.execute("UPDATE town_files SET ready=true,discard_at=CASE WHEN kind='attachment' THEN discard_at END
        WHERE id=$1 AND NOT deleting AND discard_at>now()",&[&id]).await.map_err(busy)?;
    if count != 1 {
        return Err(conflict("上传已失效"));
    }
    if kind == "avatar" || kind == "sprite" {
        let prev: Option<String> = p.get(if kind == "avatar" { 0 } else { 1 });
        match kind.as_str() {
            "avatar" => {
                tx.execute("UPDATE players SET avatar=$2 WHERE id=$1", &[&me, &id])
                    .await
                    .map_err(busy)?;
            }
            "sprite" => {
                tx.execute("UPDATE players SET sprite=$2 WHERE id=$1", &[&me, &id])
                    .await
                    .map_err(busy)?;
            }
            _ => unreachable!(),
        }
        tx.execute(
            "UPDATE town_files SET discard_at=now() WHERE id=$1",
            &[&prev],
        )
        .await
        .map_err(busy)?;
    }
    tx.commit().await.map_err(busy)?;
    Ok(Json(json!({"id":id,"kind":kind})))
}

pub(super) async fn put(g: &Game, storage: &Storage, id: &str, data: Bytes) -> Result<()> {
    let key = format!("town/{id}");
    let url = storage
        .bucket
        .put_object(Some(&storage.keys), &key)
        .sign(TTL);
    let res = g.http.put(url).body(data).send().await.map_err(busy)?;
    if !res.status().is_success() {
        return Err(busy(()));
    }
    Ok(())
}

pub(super) async fn download(
    State(g): State<Game>,
    h: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Response> {
    let storage = g.files.as_ref().ok_or_else(|| conflict("暂未开放下载"))?;
    let _slot = storage.slots.clone().try_acquire_owned().map_err(busy)?;
    let me = g.player(&h).await?.id;
    let id = id.to_string();
    let row=g.pool.get().await.map_err(busy)?.query_opt(
        "SELECT f.kind,f.size,f.digest FROM town_files f
         JOIN players v ON v.id=$1 AND NOT v.suspended
         JOIN players a ON a.id=f.owner
         LEFT JOIN posts m ON m.attachment=f.id
         WHERE f.id=$2 AND f.ready AND NOT f.deleting
           AND (a.avatar=f.id OR (a.sprite=f.id AND NOT a.suspended AND a.world_id=v.world_id)
             OR (m.id IS NOT NULL AND NOT m.hidden AND
             (m.channel<>'dm' OR (v.id IN (m.sender,m.target) AND EXISTS (
               SELECT FROM relations WHERE player=v.id AND status='friend'
               AND other=CASE WHEN v.id=m.sender THEN m.target ELSE m.sender END)))))
           AND NOT EXISTS(SELECT FROM relations WHERE status='blocked'
             AND ((player=v.id AND other IN (a.id,m.target)) OR (other=v.id AND player IN (a.id,m.target))))",
        &[&me,&id]).await.map_err(busy)?.ok_or_else(||conflict("文件不存在或不可访问"))?;
    read_object(&g, storage, &id, row).await
}

pub(super) async fn read_object(
    g: &Game,
    storage: &Storage,
    id: &str,
    row: tokio_postgres::Row,
) -> Result<Response> {
    let key = format!("town/{id}");
    let url = storage
        .bucket
        .get_object(Some(&storage.keys), &key)
        .sign(TTL);
    let mut response = g.http.get(url).send().await.map_err(busy)?;
    let size = row.get::<_, i32>(1) as usize;
    if !response.status().is_success() {
        return Err(busy(()));
    }
    let mut result = Vec::with_capacity(size);
    while let Some(chunk) = response.chunk().await.map_err(busy)? {
        if result.len() + chunk.len() > size {
            return Err(busy(()));
        }
        result.extend_from_slice(&chunk);
    }
    if size != result.len() || format!("{:x}", Sha256::digest(&result)) != row.get::<_, String>(2) {
        return Err(busy(()));
    }
    let (mime, disposition) = if matches!(row.get::<_, String>(0).as_str(), "avatar" | "sprite") {
        ("image/png", "inline")
    } else {
        ("application/octet-stream", "attachment")
    };
    Ok((
        [
            ("content-type", mime),
            ("content-disposition", disposition),
            ("cache-control", "private, no-store"),
            ("x-content-type-options", "nosniff"),
        ],
        result,
    )
        .into_response())
}

pub(super) fn schedule(game: Game) {
    let Some(storage) = game.files.clone() else {
        return;
    };
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(60));
        loop {
            timer.tick().await;
            let Ok(db) = game.pool.get().await else {
                continue;
            };
            let Ok(rows) = db
                .query(
                    "UPDATE town_files SET deleting=true WHERE id IN (
                SELECT id FROM town_files WHERE discard_at<=now() ORDER BY discard_at LIMIT 32
                FOR UPDATE SKIP LOCKED) RETURNING id",
                    &[],
                )
                .await
            else {
                continue;
            };
            drop(db);
            for row in rows {
                let id: String = row.get(0);
                let key = format!("town/{id}");
                let url = storage
                    .bucket
                    .delete_object(Some(&storage.keys), &key)
                    .sign(TTL);
                if game
                    .http
                    .delete(url)
                    .send()
                    .await
                    .is_ok_and(|r| r.status().is_success())
                    && let Ok(db) = game.pool.get().await
                {
                    let _ = db
                        .execute("DELETE FROM town_files WHERE deleting AND id=$1", &[&id])
                        .await;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, ImageBuffer, Rgba};

    fn png(width: u32, height: u32) -> Bytes {
        let image = DynamicImage::ImageRgba8(ImageBuffer::from_pixel(
            width,
            height,
            Rgba([24, 82, 96, 255]),
        ));
        let mut output = Cursor::new(Vec::new());
        image.write_to(&mut output, ImageFormat::Png).unwrap();
        output.into_inner().into()
    }

    #[test]
    fn sprites_require_a_small_valid_32_pixel_png_and_keep_original_bytes() {
        let valid = png(32, 32);
        assert_eq!(sprite(valid.clone()).unwrap().as_ref(), valid.as_ref());
        assert!(sprite(png(31, 32)).is_err());
        assert!(sprite(png(32, 33)).is_err());
        assert!(sprite(Bytes::from_static(b"not a png")).is_err());
        assert!(sprite(Bytes::from(vec![0; SPRITE_MAX + 1])).is_err());
    }
}
