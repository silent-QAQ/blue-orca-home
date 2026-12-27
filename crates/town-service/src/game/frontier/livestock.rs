use super::{Action, CENTER, Game, Reply, Result, busy, conflict, invalid};
use axum::{Json, extract::State, http::HeaderMap};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

pub(super) async fn read(State(g): State<Game>, h: HeaderMap) -> Reply {
    let p = g.player(&h).await?;
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    super::lock_profile(&tx, &p.id).await?;
    let data: Value = tx.query_opt(
        "SELECT jsonb_build_object('revision',p.revision,
          'access',CASE WHEN h.owner IS NOT NULL THEN jsonb_build_object(
            'x',h.door_x-$2,'y',h.door_y+1-$2,'at_site',p.inside IS NULL AND p.world_id=h.world_id
                AND p.x=h.door_x AND p.y=h.door_y+1) END,
          'catalog',(SELECT jsonb_agg(to_jsonb(c) ORDER BY c.kind) FROM frontier_livestock_catalog c),
          'facilities',coalesce((SELECT jsonb_agg((to_jsonb(l)-'owner') || jsonb_build_object('status',
            CASE WHEN round_id IS NULL THEN 'idle' WHEN expires_at<=statement_timestamp() THEN 'expired'
                 WHEN finishes_at<=statement_timestamp() THEN 'ready' ELSE 'running' END) ORDER BY kind)
            FROM frontier_livestock l WHERE l.owner=p.id),'[]'::jsonb))
          FROM players p LEFT JOIN frontier_homes h ON h.owner=p.id WHERE p.id=$1",
        &[&p.id,&CENTER],
    ).await.map_err(busy)?.ok_or_else(||conflict("NOT_JOINED","请先进入世界"))?.get(0);
    tx.commit().await.map_err(busy)?;
    Ok(Json(data))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Facility {
    kind: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Claim {
    kind: String,
    round_id: Uuid,
}

pub(super) async fn apply(tx: &Transaction<'_>, who: &str, a: Action) -> Result<Value> {
    let site = tx.query_opt("SELECT p.revision,h.owner IS NOT NULL,
        coalesce(p.inside IS NULL AND p.world_id=h.world_id AND p.x=h.door_x AND p.y=h.door_y+1,false)
        FROM players p LEFT JOIN frontier_homes h ON h.owner=p.id WHERE p.id=$1", &[&who])
        .await.map_err(busy)?.ok_or_else(||conflict("NOT_JOINED","请先进入世界"))?;
    if site.get::<_, i64>(0) != a.expected_version {
        return Err(conflict("VERSION_CONFLICT", "请重新读取居民状态"));
    }
    if !site.get::<_, bool>(1) {
        return Err(conflict("HOME_REQUIRED", "养殖需要自有家园"));
    }
    if !site.get::<_, bool>(2) {
        return Err(conflict(
            "LIVESTOCK_OUT_OF_REACH",
            "请到自家门外管理养殖设施",
        ));
    }
    let key = a.key.to_string();
    let mut data = match a.kind.as_str() {
        "livestock.build" | "livestock.feed" => {
            let s: Facility =
                serde_json::from_value(a.args).map_err(|_| invalid("请指定养殖设施类型"))?;
            let c=tx.query_opt("SELECT wood,stone,feed,minutes,item,quantity,shelf_hours FROM frontier_livestock_catalog WHERE kind=$1 FOR SHARE", &[&s.kind])
                .await.map_err(busy)?.ok_or_else(||invalid("未知养殖设施"))?;
            if a.kind == "livestock.build" {
                if tx.execute("INSERT INTO frontier_livestock(owner,kind) VALUES($1,$2) ON CONFLICT DO NOTHING", &[&who,&s.kind])
                    .await.map_err(busy)?==0 {
                    return Err(conflict("LIVESTOCK_EXISTS", "每个家园只能修建一座同类设施"));
                }
                super::home::spend(tx, who, &key, "wood", c.get(0)).await?;
                super::home::spend(tx, who, &key, "stone", c.get(1)).await?;
                json!({"kind":s.kind,"status":"idle"})
            } else {
                let level:i32=tx.query_one("SELECT coalesce((SELECT gather_level(worked_ms) FROM gathering_skills WHERE owner=$1 AND profession='husbandry'),0)", &[&who])
                    .await.map_err(busy)?.get(0);
                let duration = c.get::<_, i32>(3) * 600 * (100 - 4 * level);
                let product: &str = c.get(4);
                let r=tx.query_opt("WITH t AS (SELECT statement_timestamp()+$4::int*interval '1 millisecond' AS done)
                    UPDATE frontier_livestock SET round_id=$3,finishes_at=t.done,expires_at=t.done+make_interval(hours=>$5),item=$6,quantity=$7
                    FROM t WHERE owner=$1 AND kind=$2 AND (round_id IS NULL OR expires_at<=statement_timestamp())
                    RETURNING to_jsonb(finishes_at),to_jsonb(expires_at)",
                    &[&who,&s.kind,&key,&duration,&c.get::<_,i32>(6),&product,&c.get::<_,i32>(5)])
                    .await.map_err(busy)?.ok_or_else(||conflict("LIVESTOCK_NOT_READY_FOR_FEED","设施未建成，或上一轮仍在进行或等待领取"))?;
                super::home::spend(tx, who, &key, c.get(2), 1).await?;
                json!({"kind":s.kind,"round_id":key,"status":"running","duration_ms":duration,
                    "finishes_at":r.get::<_,Value>(0),"expires_at":r.get::<_,Value>(1)})
            }
        }
        "livestock.claim" => {
            let s: Claim =
                serde_json::from_value(a.args).map_err(|_| invalid("请指定设施和养殖轮次"))?;
            let round = s.round_id.to_string();
            let batch = Uuid::new_v4().to_string();
            let r=tx.query_opt("INSERT INTO inventory_batches(id,owner,item,quantity,created_at,expires_at,source_key)
                SELECT $4,owner,item,quantity,finishes_at,expires_at,round_id FROM frontier_livestock
                WHERE owner=$1 AND kind=$2 AND round_id=$3 AND finishes_at<=statement_timestamp() AND expires_at>statement_timestamp()
                AND (SELECT count(*) FROM inventory_batches WHERE owner=$1 AND (expires_at IS NULL OR expires_at>statement_timestamp()))<frontier_inventory_limit($1)
                RETURNING item,quantity", &[&who,&s.kind,&round,&batch]).await.map_err(busy)?
                .ok_or_else(||conflict("LIVESTOCK_CLAIM_BLOCKED","该轮产物不可领取或背包已满"))?;
            let item: &str = r.get(0);
            let quantity: i32 = r.get(1);
            tx.execute("UPDATE frontier_livestock SET round_id=NULL,item=NULL,quantity=NULL,finishes_at=NULL,expires_at=NULL WHERE owner=$1 AND kind=$2",
                &[&who,&s.kind]).await.map_err(busy)?;
            tx.execute(
                "INSERT INTO material_log(owner,operation,batch,item,delta) VALUES($1,$2,$3,$4,$5)",
                &[&who, &key, &batch, &item, &quantity],
            )
            .await
            .map_err(busy)?;
            tx.execute("INSERT INTO gathering_skills(owner,profession,worked_ms) VALUES($1,'husbandry',120000)
                ON CONFLICT(owner,profession) DO UPDATE SET worked_ms=gathering_skills.worked_ms+excluded.worked_ms", &[&who]).await.map_err(busy)?;
            json!({"kind":s.kind,"round_id":round,"batch_id":batch,"item":item,"quantity":quantity})
        }
        _ => return Err(invalid("未知养殖操作")),
    };
    data["revision"] = json!(
        tx.query_one(
            "UPDATE players SET revision=revision+1 WHERE id=$1 RETURNING revision",
            &[&who]
        )
        .await
        .map_err(busy)?
        .get::<_, i64>(0)
    );
    Ok(data)
}
