use super::{Game, Pool, Reply, Result, Transaction, bounty::notify, busy, conflict, invalid};
use axum::{
    Json,
    extract::{Query, State},
    http::HeaderMap,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Order {
    List {
        batch: uuid::Uuid,
        price: i64,
        seconds: i32,
        auction: bool,
    },
    Bid {
        id: i64,
        price: i64,
    },
    Buy {
        id: i64,
        price: i64,
    },
    Cancel {
        id: i64,
    },
    Claim {
        id: i64,
    },
}

// Serialize only market writes. Also share the cross-wallet lock with bounty
// payouts. Acquire it before locking any player, including the caller.
pub(super) async fn lock(tx: &Transaction<'_>) -> Result<()> {
    tx.execute("SELECT pg_advisory_xact_lock(63690124)", &[])
        .await
        .map_err(busy)?;
    Ok(())
}

async fn clock(tx: &Transaction<'_>) -> Result<i64> {
    Ok(tx
        .query_one(
            "SELECT floor(extract(epoch FROM clock_timestamp()))::bigint",
            &[],
        )
        .await
        .map_err(busy)?
        .get(0))
}

async fn event(tx: &Transaction<'_>, id: i64, actor: &str, op: &str, value: i64) -> Result<i64> {
    Ok(tx
        .query_one(
            "INSERT INTO market_events(listing,actor,action,amount)
        VALUES($1,$2,$3,$4) RETURNING id",
            &[&id, &actor, &op, &value],
        )
        .await
        .map_err(busy)?
        .get(0))
}

async fn transfer(
    tx: &Transaction<'_>,
    who: &str,
    change: i64,
    event: i64,
    reason: &str,
) -> Result<()> {
    let key = format!("market:{event}:{reason}");
    let count=tx.execute("WITH changed AS (
        UPDATE players SET balance=balance+$2::bigint WHERE id=$1 AND balance+$2>=0 RETURNING id,balance)
        INSERT INTO ledger(player,key,delta,balance,reason)
        SELECT id,$3,$2,balance,$4 FROM changed",&[&who,&change,&key,&reason]).await.map_err(busy)?;
    if count != 1 {
        return Err(conflict("可用鲸币不足"));
    }
    Ok(())
}

fn fee(amount: i64, bp: i32) -> i64 {
    (amount * i64::from(bp) + 5000) / 10000
}

async fn finish(tx: &Transaction<'_>, id: i64, time: i64, cancel: bool) -> Result<()> {
    let row = tx
        .query_opt(
            "SELECT seller,bidder,price,fee_bp,batch,(batch->>'expires')::bigint
        FROM listings WHERE id=$1 AND state='open' FOR UPDATE",
            &[&id],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("订单已关闭"))?;
    let seller: String = row.get(0);
    let buyer: Option<String> = row.get(1);
    let price: i64 = row.get(2);
    let batch: Value = row.get(4);
    let expired = time >= row.get::<_, i64>(5);
    let status = if expired {
        "spoiled"
    } else if buyer.is_some() {
        "sold"
    } else {
        "returned"
    };
    let eid = event(
        tx,
        id,
        &seller,
        if cancel { "cancel" } else { status },
        price,
    )
    .await?;
    if let Some(b) = buyer.as_deref() {
        if expired {
            transfer(tx, b, price, eid, "拍卖过期退款").await?;
            notify(tx, b, &seller, None, "拍品已过期，冻结鲸币已全额退回").await?;
        } else {
            let tax = fee(price, row.get(3));
            transfer(tx, &seller, price - tax, eid, "市场成交净收入").await?;
            if tax > 0 {
                event(tx, id, &seller, "fee", tax).await?;
            }
            notify(tx, b, &seller, None, "成交作物已送达市场，请在过期前领取").await?;
            notify(tx, &seller, b, None, "市场成交，扣除手续费后的鲸币已到账").await?;
        }
    }
    if !expired {
        let owner = buyer.as_deref().unwrap_or(&seller);
        tx.execute(
            "INSERT INTO deliveries(listing,owner,batch) VALUES($1,$2,$3)",
            &[&id, &owner, &batch],
        )
        .await
        .map_err(busy)?;
    }
    tx.execute("UPDATE listings SET state=$2 WHERE id=$1", &[&id, &status])
        .await
        .map_err(busy)?;
    Ok(())
}

pub(super) async fn execute(tx: &Transaction<'_>, me: &str, order: Order) -> Result<Value> {
    let time = clock(tx).await?;
    let id = match order {
        Order::List {
            batch,
            price,
            seconds,
            auction,
        } => {
            if !(1..=1_000_000_000).contains(&price) || !(60..=86400).contains(&seconds) {
                return Err(invalid("价格为 1 至 10 亿鲸币，时长为 60 秒至 24 小时"));
            }
            let end = time + i64::from(seconds);
            let item = take_batch(tx, me, batch, end).await?;
            let row=tx.query_one("INSERT INTO listings(seller,world_id,batch,auction,price,fee_bp,deadline)
                SELECT id,world_id,$2,$3,$4,market_fee_bp,$5 FROM players CROSS JOIN economy WHERE id=$1
                RETURNING id",&[&me,&item,&auction,&price,&end]).await.map_err(busy)?;
            let id = row.get(0);
            event(tx, id, me, "list", price).await?;
            id
        }
        Order::Claim { id } => {
            let row = tx
                .query_opt(
                    "DELETE FROM deliveries WHERE listing=$1 AND owner=$2
                AND (batch->>'expires')::bigint>$3 RETURNING batch",
                    &[&id, &me, &time],
                )
                .await
                .map_err(busy)?
                .ok_or_else(|| conflict("没有可领取的作物"))?;
            let item: Value = row.get(0);
            put_batch(tx, me, item, time).await?;
            event(tx, id, me, "claim", 0).await?;
            id
        }
        Order::Cancel { id } => {
            if tx
                .query_opt(
                    "SELECT id FROM listings WHERE id=$1 AND seller=$2 AND state='open'
                AND bidder IS NULL AND deadline>$3 FOR UPDATE",
                    &[&id, &me, &time],
                )
                .await
                .map_err(busy)?
                .is_none()
            {
                return Err(conflict("只能撤回自己的未出价有效订单"));
            }
            finish(tx, id, time, true).await?;
            id
        }
        Order::Buy { id, price } | Order::Bid { id, price } => {
            let auction = matches!(order, Order::Bid { .. });
            let r = tx
                .query_opt(
                    "SELECT seller,bidder,price FROM listings WHERE id=$1 AND seller<>$2
                AND deadline>$3 AND state='open' AND auction=$4
                AND world_id=(SELECT world_id FROM players WHERE id=$2) FOR UPDATE",
                    &[&id, &me, &time, &auction],
                )
                .await
                .map_err(busy)?
                .ok_or_else(|| conflict("订单不可用"))?;
            let old: Option<String> = r.get(1);
            let current: i64 = r.get(2);
            if price > 1_000_000_000
                || price < current
                || (!auction && price != current)
                || (old.is_some() && price == current)
                || old.as_deref() == Some(me)
            {
                return Err(conflict("价格已变化或你已领先，请刷新市场"));
            }
            let eid = event(tx, id, me, if auction { "bid" } else { "buy" }, price).await?;
            transfer(
                tx,
                me,
                -price,
                eid,
                if auction {
                    "竞价冻结"
                } else {
                    "市场购买"
                },
            )
            .await?;
            if let Some(prev) = old {
                transfer(tx, &prev, current, eid, "竞价解冻").await?;
                notify(tx, &prev, me, None, "已有更高报价，冻结的鲸币已退回").await?;
            }
            tx.execute(
                "UPDATE listings SET bidder=$2,price=$3 WHERE id=$1",
                &[&id, &me, &price],
            )
            .await
            .map_err(busy)?;
            if !auction {
                finish(tx, id, time, false).await?;
            }
            id
        }
    };
    Ok(json!({"id":id}))
}

#[derive(Deserialize)]
pub(super) struct Page {
    before: Option<i64>,
}
pub(super) async fn list(State(g): State<Game>, h: HeaderMap, Query(page): Query<Page>) -> Reply {
    let id = g.player(&h).await?.id;
    let db = g.pool.get().await.map_err(busy)?;
    let r = db
        .query_one(include_str!("market.sql"), &[&id, &page.before])
        .await
        .map_err(busy)?;
    Ok(Json(r.get(0)))
}

async fn settle(pool: &Pool) -> Result<bool> {
    let mut db = pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    lock(&tx).await?;
    let time = clock(&tx).await?;
    let due = tx
        .query_opt(
            "SELECT id FROM listings WHERE state='open' AND deadline<=$1
        ORDER BY deadline,id LIMIT 1 FOR UPDATE",
            &[&time],
        )
        .await
        .map_err(busy)?;
    if let Some(row) = &due {
        finish(&tx, row.get(0), time, false).await?;
    } else {
        tx.execute(
            "DELETE FROM deliveries WHERE listing IN (SELECT listing FROM deliveries
            WHERE (batch->>'expires')::bigint<=$1 LIMIT 100)",
            &[&time],
        )
        .await
        .map_err(busy)?;
    }
    tx.commit().await.map_err(busy)?;
    Ok(due.is_some())
}

pub(super) fn schedule(game: Game) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(3));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            for _ in 0..64 {
                match settle(&game.pool).await {
                    Ok(true) => {
                        let _ = game.updates.send(None);
                        continue;
                    }
                    Ok(false) => break,
                    Err(_) => {
                        eprintln!("market settlement failed; retrying next tick");
                        break;
                    }
                }
            }
        }
    });
}

// Caller already holds the player's row lock for the whole transaction.
pub(super) async fn take_batch(
    tx: &Transaction<'_>,
    me: &str,
    id: uuid::Uuid,
    until: i64,
) -> Result<Value> {
    let r = tx
        .query_one("SELECT farm FROM players WHERE id=$1", &[&me])
        .await
        .map_err(busy)?;
    let mut farm: super::Farm = serde_json::from_value(r.get(0)).map_err(busy)?;
    let idx = farm
        .bag
        .iter()
        .position(|b| b.id == id && b.expires > until)
        .ok_or_else(|| conflict("该作物不在仓库或保鲜期不足"))?;
    let item = farm.bag.remove(idx);
    tx.execute(
        "UPDATE players SET farm=$2 WHERE id=$1",
        &[&me, &json!(farm)],
    )
    .await
    .map_err(busy)?;
    Ok(json!(item))
}
pub(super) async fn put_batch(
    tx: &Transaction<'_>,
    me: &str,
    item: Value,
    time: i64,
) -> Result<()> {
    let r = tx
        .query_one("SELECT farm FROM players WHERE id=$1", &[&me])
        .await
        .map_err(busy)?;
    let mut farm: super::Farm = serde_json::from_value(r.get(0)).map_err(busy)?;
    farm.bag.retain(|v| v.expires > time);
    if farm.bag.len() >= 100 {
        return Err(conflict("仓库已满，清理后可再次领取"));
    }
    farm.bag.push(serde_json::from_value(item).map_err(busy)?);
    tx.execute(
        "UPDATE players SET farm=$2 WHERE id=$1",
        &[&me, &json!(farm)],
    )
    .await
    .map_err(busy)?;
    Ok(())
}
#[cfg(test)]
mod tests {
    #[test]
    fn fee_rounding() {
        for (amount, tax) in [(1, 0), (16, 0), (17, 1), (50, 2), (1000000000, 30000000)] {
            assert_eq!(super::fee(amount, 300), tax);
        }
    }
}
