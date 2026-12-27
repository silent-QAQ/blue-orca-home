use super::{Action, Result, busy, conflict, invalid, world};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Mount {
    item: String,
}

pub(super) async fn apply(tx: &Transaction<'_>, who: &str, action: Action) -> Result<Value> {
    let resident = tx
        .query_opt(
            "SELECT p.world_id,p.x,p.y,p.revision,w.seed
             FROM players p JOIN worlds w ON w.id=p.world_id
             WHERE p.id=$1 AND p.inside IS NULL FOR UPDATE OF p",
            &[&who],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NOT_JOINED", "请先进入世界"))?;
    if resident.get::<_, i64>(3) != action.expected_version {
        return Err(conflict("VERSION_CONFLICT", "请重新读取居民状态"));
    }
    let world_id: &str = resident.get(0);
    let x: i32 = resident.get(1);
    let y: i32 = resident.get(2);
    let seed: i64 = resident.get(4);

    let result = match action.kind.as_str() {
        "vehicle.mount" => {
            let mount: Mount =
                serde_json::from_value(action.args).map_err(|_| invalid("请指定载具物品"))?;
            if !matches!(mount.item.as_str(), "rune_ferry" | "levitating_cart") {
                return Err(invalid("该物品不是可用载具"));
            }
            if world::natural_water(seed as u64, x, y) {
                return Err(conflict("VEHICLE_ON_WATER", "请先靠岸再装载载具"));
            }
            if tx
                .query_one(
                    "SELECT EXISTS(SELECT FROM frontier_vehicle_state WHERE owner=$1)",
                    &[&who],
                )
                .await
                .map_err(busy)?
                .get::<_, bool>(0)
            {
                return Err(conflict("VEHICLE_EQUIPPED", "请先收回当前载具"));
            }
            let batch = tx
                .query_opt(
                    "SELECT id,quantity FROM inventory_batches WHERE owner=$1 AND item=$2
                     AND (expires_at IS NULL OR expires_at>statement_timestamp())
                     ORDER BY created_at,id LIMIT 1 FOR UPDATE",
                    &[&who, &mount.item],
                )
                .await
                .map_err(busy)?
                .ok_or_else(|| conflict("VEHICLE_MISSING", "背包中没有该载具"))?;
            let batch_id: &str = batch.get(0);
            let quantity: i32 = batch.get(1);
            if quantity == 1 {
                tx.execute(
                    "DELETE FROM inventory_batches WHERE id=$1 AND owner=$2",
                    &[&batch_id, &who],
                )
                .await
                .map_err(busy)?;
            } else if tx
                .execute(
                    "UPDATE inventory_batches SET quantity=quantity-1
                     WHERE id=$1 AND owner=$2 AND quantity=$3",
                    &[&batch_id, &who, &quantity],
                )
                .await
                .map_err(busy)?
                != 1
            {
                return Err(conflict("VEHICLE_BUSY", "载具物品状态已改变，请重试"));
            }
            tx.execute(
                "INSERT INTO frontier_vehicle_state(owner,item) VALUES($1,$2)",
                &[&who, &mount.item],
            )
            .await
            .map_err(busy)?;
            tx.execute(
                "INSERT INTO material_log(owner,operation,batch,item,delta) VALUES($1,$2,$3,$4,-1)",
                &[&who, &action.key.to_string(), &batch_id, &mount.item],
            )
            .await
            .map_err(busy)?;
            json!({"item":mount.item,"equipped":true})
        }
        "vehicle.pack" => {
            let item = tx
                .query_opt(
                    "SELECT item FROM frontier_vehicle_state WHERE owner=$1 FOR UPDATE",
                    &[&who],
                )
                .await
                .map_err(busy)?
                .ok_or_else(|| conflict("VEHICLE_MISSING", "当前没有启用的载具"))?
                .get::<_, String>(0);
            if item == "rune_ferry" && world::natural_water(seed as u64, x, y) {
                return Err(conflict("VEHICLE_ON_WATER", "请先靠岸再收回渡舟"));
            }
            let batch = Uuid::new_v4().to_string();
            if tx
                .execute(
                    "INSERT INTO inventory_batches(id,owner,item,quantity,source_key)
                     SELECT $1,$2,$3,1,$4 WHERE
                       (SELECT count(*) FROM inventory_batches WHERE owner=$2
                         AND (expires_at IS NULL OR expires_at>statement_timestamp()))
                         < 100",
                    &[&batch, &who, &item, &action.key.to_string()],
                )
                .await
                .map_err(busy)?
                != 1
            {
                return Err(conflict("INVENTORY_FULL", "背包已满，无法收回载具"));
            }
            tx.execute("DELETE FROM frontier_vehicle_state WHERE owner=$1", &[&who])
                .await
                .map_err(busy)?;
            tx.execute(
                "INSERT INTO material_log(owner,operation,batch,item,delta) VALUES($1,$2,$3,$4,1)",
                &[&who, &action.key.to_string(), &batch, &item],
            )
            .await
            .map_err(busy)?;
            json!({"item":item,"equipped":false,"batch_id":batch})
        }
        _ => return Err(invalid("未知载具操作")),
    };
    let revision: i64 = tx
        .query_one(
            "UPDATE players SET revision=revision+1 WHERE id=$1 RETURNING revision",
            &[&who],
        )
        .await
        .map_err(busy)?
        .get(0);
    let mut result = result;
    result["world_id"] = json!(world_id);
    result["revision"] = json!(revision);
    Ok(result)
}
