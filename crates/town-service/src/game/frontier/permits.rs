use super::{CENTER, Result, busy, conflict, invalid, work::Actor};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Clone, Copy)]
pub(super) struct Plot {
    pub lo: (i32, i32),
    pub hi: (i32, i32),
    pub door_x: i32,
}

pub(super) async fn jurisdiction(
    tx: &Transaction<'_>,
    world: &str,
    p: Plot,
) -> Result<Option<String>> {
    let rows = tx
        .query(
            "SELECT id, $2>=x-half AND $4<x+half AND $3>=y-half AND $5+2<y+half AS contained
         FROM frontier_villages WHERE world_id=$1 AND (
           ($2<x+half AND $4>=x-half AND $3<y+half AND $5>=y-half)
           OR ($6>=x-half AND $6<x+half AND $5+1<y+half AND $5+2>=y-half))",
            &[&world, &p.lo.0, &p.lo.1, &p.hi.0, &p.hi.1, &p.door_x],
        )
        .await
        .map_err(busy)?;
    match rows.as_slice() {
        [] => Ok(None),
        [r] if r.get::<_, bool>(1) => Ok(Some(r.get(0))),
        _ => Err(conflict(
            "VILLAGE_BOUNDARY",
            "住宅及出口必须完整位于同一村界内或村界外",
        )),
    }
}

pub(super) async fn authorize(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    purpose: &str,
    p: Plot,
    id: Option<Uuid>,
) -> Result<()> {
    let village = jurisdiction(tx, &actor.world, p).await?;
    match (village,id) {
        (None,None) => Ok(()),
        (Some(v),Some(id)) if tx.execute(
            "UPDATE frontier_build_permits SET used=true WHERE id=$1 AND village=$2 AND applicant=$3
             AND purpose=$4 AND x1=$5 AND y1=$6 AND x2=$7 AND y2=$8 AND door_x=$9
             AND approved AND NOT used AND expires_at>clock_timestamp()",
            &[&id.to_string(),&v,&actor.id,&purpose,&p.lo.0,&p.lo.1,&p.hi.0,&p.hi.1,&p.door_x],
        ).await.map_err(busy)? == 1 => Ok(()),
        _ => Err(conflict("PERMIT_REQUIRED","请提供与申请人、宅地、出口和用途一致的有效许可")),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    purpose: String,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    door_x: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    id: Uuid,
    approve: bool,
}

pub(super) async fn request(
    tx: &Transaction<'_>,
    who: &str,
    world: &str,
    x: i32,
    y: i32,
    args: Value,
) -> Result<Value> {
    let r: Request = serde_json::from_value(args).map_err(|_| invalid("请指定宅地矩形与出口"))?;
    let coord = super::work::coord;
    let p = Plot {
        lo: (coord(r.x1)?, coord(r.y1)?),
        hi: (coord(r.x2)?, coord(r.y2)?),
        door_x: coord(r.door_x)?,
    };
    let size = p.hi.0 - p.lo.0 + 1;
    if p.hi.1 - p.lo.1 + 1 != size
        || !(p.lo.0..=p.hi.0).contains(&p.door_x)
        || p.hi.1 + 2 >= crate::WORLD_SIZE
        || match r.purpose.as_str() {
            "build" => size != 6 || p.door_x != p.lo.0 + 3,
            "expand" => !(8..=36).contains(&size) || size % 2 != 0,
            _ => true,
        }
    {
        return Err(invalid("宅地尺寸或出口不合法"));
    }
    if (x - x.clamp(p.lo.0, p.hi.0)).abs() + (y - y.clamp(p.lo.1, p.hi.1)).abs() > 1 {
        return Err(conflict("NOT_AT_SITE", "请到申请宅地附近"));
    }
    super::world::lock_area(tx, world, p.lo, (p.hi.0, p.hi.1 + 2)).await?;
    let v = jurisdiction(tx, world, p)
        .await?
        .ok_or_else(|| conflict("NO_VILLAGE", "该地块无需村庄许可"))?;
    let id = Uuid::new_v4().to_string();
    if tx.execute(
        "INSERT INTO frontier_build_permits(id,village,applicant,purpose,x1,y1,x2,y2,door_x)
         SELECT $1,$2,$3,$4,$5,$6,$7,$8,$9 WHERE NOT EXISTS (
           SELECT FROM frontier_build_permits WHERE applicant=$3 AND NOT used AND expires_at>clock_timestamp())",
        &[&id,&v,&who,&r.purpose,&p.lo.0,&p.lo.1,&p.hi.0,&p.hi.1,&p.door_x],
    ).await.map_err(busy)? == 0 {
        return Err(conflict("PERMIT_PENDING","已有未使用的申请"));
    }
    Ok(json!({"id":id,"village":v}))
}

pub(super) async fn review(tx: &Transaction<'_>, who: &str, args: Value) -> Result<Value> {
    let r: Review = serde_json::from_value(args).map_err(|_| invalid("审批参数无效"))?;
    let id = r.id.to_string();
    if tx
        .execute(
            "UPDATE frontier_build_permits p SET approved=$3,
         expires_at=CASE WHEN $3 THEN p.expires_at ELSE clock_timestamp() END
         FROM frontier_villages v WHERE p.id=$1 AND p.village=v.id AND v.mayor=$2
           AND NOT p.used AND p.expires_at>clock_timestamp()",
            &[&id, &who, &r.approve],
        )
        .await
        .map_err(busy)?
        == 0
    {
        return Err(conflict("NO_PERMIT", "没有可审批的申请"));
    }
    Ok(json!({"id":id,"approved":r.approve}))
}

pub(super) async fn list(tx: &Transaction<'_>, who: &str) -> Result<Value> {
    let r = tx
        .query_one(
            "SELECT coalesce(jsonb_agg(t),'[]'::jsonb) FROM (
         SELECT p.id,p.village,p.applicant,p.purpose,p.x1-$2 AS x1,p.y1-$2 AS y1,
                p.x2-$2 AS x2,p.y2-$2 AS y2,p.door_x-$2 AS door_x,p.approved,p.expires_at
         FROM frontier_build_permits p JOIN frontier_villages v ON v.id=p.village
         WHERE (p.applicant=$1 OR v.mayor=$1) AND NOT p.used AND p.expires_at>clock_timestamp()
         ORDER BY p.expires_at,p.id LIMIT 64) t",
            &[&who, &CENTER],
        )
        .await
        .map_err(busy)?;
    Ok(r.get(0))
}
