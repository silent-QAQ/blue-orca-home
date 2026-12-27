use super::{Action, Result, busy, conflict, invalid, work::Actor};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Transfer {
    batch_id: String,
    quantity: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Grant {
    resident: String,
    item: String,
    quantity: i32,
}

pub(super) async fn observe(tx: &Transaction<'_>, who: &str, village: &str) -> Result<Value> {
    Ok(tx.query_opt("SELECT jsonb_build_object('capacity',CASE f.level-(f.ready_at>statement_timestamp())::int
          WHEN 1 THEN 100 WHEN 2 THEN 250 ELSE 500 END,
        'stock',coalesce((SELECT jsonb_agg(to_jsonb(b) ORDER BY b.expires_at,b.id) FROM (
          SELECT id,item,donor,remaining,expires_at FROM frontier_granary_batches WHERE village=$2
          AND remaining>0 AND (expires_at IS NULL OR expires_at>statement_timestamp())) b),'[]'::jsonb),
        'allowances',coalesce((SELECT jsonb_agg(to_jsonb(g) ORDER BY g.resident,g.item) FROM (
          SELECT resident,item,remaining FROM frontier_granary_grants
          WHERE village=$2 AND remaining>0 AND (resident=$1 OR v.mayor=$1)) g),'[]'::jsonb))
        FROM players p JOIN frontier_villages v ON v.id=$2
        JOIN frontier_village_facilities f ON f.village=v.id AND f.kind='granary' AND p.world_id=f.world_id
        WHERE p.id=$1 AND p.inside IS NULL AND p.x BETWEEN f.x AND f.x+5 AND p.y BETWEEN f.y AND f.y+5
          AND f.opened_at<=statement_timestamp()", &[&who,&village]).await.map_err(busy)?.map_or(Value::Null, |r|r.get(0)))
}

pub(super) async fn apply(tx: &Transaction<'_>, p: &Actor<'_>, a: Action) -> Result<Value> {
    let row=tx.query_opt("SELECT v.id,v.mayor FROM frontier_village_members m JOIN frontier_villages v ON v.id=m.village
        WHERE m.resident=$1 AND v.world_id=$2 FOR UPDATE OF v", &[&p.id,&p.world]).await.map_err(busy)?
        .ok_or_else(||conflict("NO_VILLAGE","请先加入本世界的村庄"))?;
    let village: &str = row.get(0);
    let key = a.key.to_string();
    let kind = a.kind.as_str();
    if kind == "village.granary.grant" {
        let g: Grant =
            serde_json::from_value(a.args).map_err(|_| invalid("请提供居民、物品和领用额度"))?;
        if row.get::<_, &str>(1) != p.id {
            return Err(conflict("NO_PERMISSION", "只有村长可设置领用额度"));
        }
        if !(0..=1_000_000).contains(&g.quantity)
            || g.item.is_empty()
            || g.item.len() > 128
            || g.resident.len() > 128
        {
            return Err(invalid("物品、居民或额度无效"));
        }
        if tx.execute("INSERT INTO frontier_granary_grants(village,resident,item,remaining)
          SELECT $1,$2,$3,$4 WHERE EXISTS(SELECT FROM frontier_village_members WHERE village=$1 AND resident=$2)
          AND EXISTS(SELECT FROM frontier_village_facilities WHERE village=$1 AND kind='granary' AND opened_at<=statement_timestamp())
          ON CONFLICT(village,resident,item) DO UPDATE SET remaining=excluded.remaining",
          &[&village,&g.resident,&g.item,&g.quantity]).await.map_err(busy)?==0 {
            return Err(conflict("GRANT_UNAVAILABLE","谷仓须已开放，且只能授权本村居民"));
        }
        tx.execute(
            "INSERT INTO frontier_granary_log(village,actor,operation,kind,resident,item,quantity)
            VALUES($1,$2,$3,'grant',$4,$5,$6)",
            &[&village, &p.id, &key, &g.resident, &g.item, &g.quantity],
        )
        .await
        .map_err(busy)?;
        return Ok(json!({"resident":g.resident,"item":g.item,"remaining":g.quantity}));
    }
    if !matches!(kind, "village.granary.deposit" | "village.granary.withdraw") {
        return Err(invalid("未知谷仓操作"));
    }
    let t: Transfer =
        serde_json::from_value(a.args).map_err(|_| invalid("请提供物品批次和数量"))?;
    if t.batch_id.is_empty() || t.batch_id.len() > 128 || !(1..=1_000_000).contains(&t.quantity) {
        return Err(invalid("批次或数量无效"));
    }
    let capacity: i32=tx.query_opt("SELECT CASE level-(ready_at>statement_timestamp())::int WHEN 1 THEN 100 WHEN 2 THEN 250 ELSE 500 END
        FROM frontier_village_facilities WHERE village=$1 AND kind='granary' AND world_id=$2
          AND $3 BETWEEN x AND x+5 AND $4 BETWEEN y AND y+5 AND opened_at<=statement_timestamp()",
        &[&village,&p.world,&p.x,&p.y]).await.map_err(busy)?
        .ok_or_else(||conflict("NOT_AT_GRANARY","请进入本村已开放的谷仓"))?.get(0);
    let id = Uuid::new_v4().to_string();
    let (op, stock_id, item, source, target) = if kind == "village.granary.deposit" {
        let count: i64 = tx
            .query_one(
                "SELECT count(*) FROM frontier_granary_batches WHERE village=$1 AND remaining>0
          AND (expires_at IS NULL OR expires_at>statement_timestamp())",
                &[&village],
            )
            .await
            .map_err(busy)?
            .get(0);
        if count >= i64::from(capacity) {
            return Err(conflict("GRANARY_FULL", "谷仓批次已满"));
        }
        let b=tx.query_opt("INSERT INTO frontier_granary_batches(id,village,donor,item,remaining,created_at,expires_at,source_key,cook_level)
            SELECT $1,$2,owner,item,$5,created_at,expires_at,source_key,cook_level FROM inventory_batches
            WHERE id=$3 AND owner=$4 AND quantity>=$5 AND (expires_at IS NULL OR expires_at>statement_timestamp()) RETURNING item",
            &[&id,&village,&t.batch_id,&p.id,&t.quantity]).await.map_err(busy)?.ok_or_else(unavailable)?;
        if tx
            .execute(
                "DELETE FROM inventory_batches WHERE id=$1 AND owner=$2 AND quantity=$3",
                &[&t.batch_id, &p.id, &t.quantity],
            )
            .await
            .map_err(busy)?
            == 0
        {
            tx.execute(
                "UPDATE inventory_batches SET quantity=quantity-$3 WHERE id=$1 AND owner=$2",
                &[&t.batch_id, &p.id, &t.quantity],
            )
            .await
            .map_err(busy)?;
        }
        (
            "deposit",
            id.as_str(),
            b.get::<_, String>(0),
            t.batch_id.as_str(),
            id.as_str(),
        )
    } else {
        let batch=tx.query_opt("UPDATE frontier_granary_batches SET remaining=remaining-$3 WHERE id=$1 AND village=$2 AND remaining>=$3
          AND (expires_at IS NULL OR expires_at>statement_timestamp()) RETURNING item",
          &[&t.batch_id,&village,&t.quantity]).await.map_err(busy)?.ok_or_else(unavailable)?;
        let item: String = batch.get(0);
        if tx.execute("UPDATE frontier_granary_grants SET remaining=remaining-$4 WHERE village=$1 AND resident=$2 AND item=$3 AND remaining>=$4",
          &[&village,&p.id,&item,&t.quantity]).await.map_err(busy)?!=1 {
            return Err(conflict("GRANT_REQUIRED","物品领用额度不足"));
        }
        let count:i64=tx.query_one("SELECT count(*) FROM inventory_batches WHERE owner=$1 AND (expires_at IS NULL OR expires_at>statement_timestamp())",
            &[&p.id]).await.map_err(busy)?.get(0);
        if count >= 100 {
            return Err(conflict("INVENTORY_FULL", "背包批次已满"));
        }
        if tx.execute("INSERT INTO inventory_batches(id,owner,item,quantity,created_at,expires_at,source_key,cook_level)
            SELECT $1,$2,item,$3,created_at,expires_at,source_key,cook_level FROM frontier_granary_batches WHERE id=$4
              AND (expires_at IS NULL OR expires_at>statement_timestamp())", &[&id,&p.id,&t.quantity,&t.batch_id]).await.map_err(busy)?!=1 {
            return Err(unavailable());
        }
        (
            "withdraw",
            t.batch_id.as_str(),
            item,
            t.batch_id.as_str(),
            id.as_str(),
        )
    };
    tx.execute("INSERT INTO frontier_granary_log(village,actor,operation,kind,resident,item,batch,quantity)
        VALUES($1,$2,$3,$4,$2,$5,$6,$7)", &[&village,&p.id,&key,&op,&item,&stock_id,&t.quantity]).await.map_err(busy)?;
    let (batch, delta) = if op == "deposit" {
        (source, -t.quantity)
    } else {
        (target, t.quantity)
    };
    tx.execute(
        "INSERT INTO material_log(owner,operation,batch,item,delta) VALUES($1,$2,$3,$4,$5)",
        &[&p.id, &key, &batch, &item, &delta],
    )
    .await
    .map_err(busy)?;
    Ok(json!({"batch_id":target,"item":item,"quantity":t.quantity}))
}

fn unavailable() -> super::ApiError {
    conflict("BATCH_UNAVAILABLE", "批次不存在、已经过期或数量不足")
}
