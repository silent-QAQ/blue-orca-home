use super::{Action, Result, busy, conflict, invalid};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Eat {
    batch_id: String,
}

pub(super) async fn apply(tx: &Transaction<'_>, who: &str, a: Action) -> Result<Value> {
    let r = tx
        .query_opt(
            "SELECT revision FROM players WHERE id=$1 AND inside IS NULL",
            &[&who],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NOT_JOINED", "请先进入世界"))?;
    if r.get::<_, i64>(0) != a.expected_version {
        return Err(conflict("VERSION_CONFLICT", "请重新读取居民状态"));
    }
    let e: Eat = serde_json::from_value(a.args).map_err(|_| invalid("请提供熟食批次"))?;
    if e.batch_id.is_empty() || e.batch_id.len() > 128 {
        return Err(invalid("熟食批次无效"));
    }
    let food=tx.query_opt("SELECT item,quantity,cook_level FROM inventory_batches WHERE id=$1 AND owner=$2
        AND item IN ('bread','fisher_meal','pumpkin_soup') AND cook_level IS NOT NULL AND expires_at>statement_timestamp() FOR UPDATE",
        &[&e.batch_id,&who]).await.map_err(busy)?.ok_or_else(||conflict("FOOD_UNAVAILABLE","没有可食用的该批熟食"))?;
    let item: &str = food.get(0);
    let seconds = 1800 + 90 * food.get::<_, i32>(2);
    if food.get::<_, i32>(1) == 1 {
        tx.execute("DELETE FROM inventory_batches WHERE id=$1", &[&e.batch_id])
            .await
            .map_err(busy)?;
    } else {
        tx.execute(
            "UPDATE inventory_batches SET quantity=quantity-1 WHERE id=$1",
            &[&e.batch_id],
        )
        .await
        .map_err(busy)?;
    }
    tx.execute(
        "INSERT INTO material_log(owner,operation,batch,item,delta) VALUES($1,$2,$3,$4,-1)",
        &[&who, &a.key.to_string(), &e.batch_id, &item],
    )
    .await
    .map_err(busy)?;
    let expires:Value=tx.query_one("INSERT INTO frontier_food_effects(resident,item,expires_at)
        VALUES($1,$2,statement_timestamp()+make_interval(secs=>$3::int)) ON CONFLICT(resident) DO UPDATE
        SET item=excluded.item,expires_at=excluded.expires_at RETURNING to_jsonb(expires_at)", &[&who,&item,&seconds]).await.map_err(busy)?.get(0);
    let revision: i64 = tx
        .query_one(
            "UPDATE players SET revision=revision+1 WHERE id=$1 RETURNING revision",
            &[&who],
        )
        .await
        .map_err(busy)?
        .get(0);
    Ok(json!({"item":item,"duration_seconds":seconds,"expires_at":expires,"revision":revision}))
}

pub(super) async fn bonus(
    tx: &Transaction<'_>,
    who: &str,
    food: &str,
    percent: i32,
) -> Result<i32> {
    let active:bool=tx.query_one("SELECT EXISTS(SELECT FROM frontier_food_effects WHERE resident=$1 AND item=$2 AND expires_at>statement_timestamp())",
        &[&who,&food]).await.map_err(busy)?.get(0);
    Ok(if active { percent } else { 0 })
}
