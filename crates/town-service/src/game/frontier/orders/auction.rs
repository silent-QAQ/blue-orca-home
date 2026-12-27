use super::{Actor, Bid, Result, busy, conflict, invalid, missing, require_order_venue, wallet};
use deadpool_postgres::{Client, Transaction};
use serde_json::{Value, json};

pub(super) async fn bid(
    tx: &Transaction<'_>,
    actor: &Actor<'_>,
    key: &str,
    input: Bid,
) -> Result<Value> {
    let venue = input.venue_id.as_str();
    require_order_venue(tx, &actor.world, actor.x, actor.y, true, venue).await?;
    if !(1..=1_000_000_000).contains(&input.amount) {
        return Err(invalid("出价须为 1 至 10 亿的整数"));
    }
    let order = input.order_id.to_string();
    let row = tx
        .query_opt(
            "SELECT seller,status,version,leader,highest_bid,price FROM frontier_market_orders
         WHERE id=$1 AND world_id=$2 AND venue_id=$3 AND kind='auction' FOR UPDATE",
            &[&order, &actor.world, &venue],
        )
        .await
        .map_err(busy)?
        .ok_or_else(missing)?;
    if actor.id == row.get::<_, &str>(0) {
        return Err(invalid("不能竞拍自己的订单"));
    }
    if row.get::<_, &str>(1) != "active" {
        return Err(conflict("ORDER_CLOSED", "拍卖已结束"));
    }
    if row.get::<_, i32>(2) != input.order_version {
        return Err(conflict("VERSION_CONFLICT", "竞价已变化，请刷新订单"));
    }
    let leader: Option<&str> = row.get(3);
    let highest: Option<i32> = row.get(4);
    let minimum = highest.map_or_else(|| row.get::<_, i32>(5), |amount| amount + 1);
    if input.amount < minimum {
        return Err(conflict(
            "BID_TOO_LOW",
            "出价须达到起拍价并超过已有最高出价",
        ));
    }
    // After waiting for both wallet and order locks, sample the database clock
    // once for both the strict deadline check and the bid journal.
    let accepted = tx
        .query_opt(
            "WITH t AS (SELECT clock_timestamp() AS stamp)
         UPDATE frontier_market_orders SET leader=$2,highest_bid=$3,version=version+1
         FROM t WHERE id=$1 AND ends_at>t.stamp RETURNING version,t.stamp::text",
            &[&order, &actor.id, &input.amount],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("EXPIRED", "已过拍卖截止时间"))?;
    let version: i32 = accepted.get(0);
    let stamp: &str = accepted.get(1);
    let prior = i64::from(highest.unwrap_or(0));
    let hold = i64::from(input.amount) - if leader == Some(actor.id) { prior } else { 0 };
    super::super::budget::commit_amount(tx, actor.id, hold, i64::from(input.amount)).await?;
    let balance = wallet(tx, actor.id, key, -hold, hold, "竞价冻结").await?;
    if let Some(previous) = leader.filter(|id| *id != actor.id) {
        super::super::budget::close(tx, "auction", &order, false).await?;
        wallet(
            tx,
            previous,
            &format!("outbid:{order}:{version}"),
            prior,
            -prior,
            "竞价解冻",
        )
        .await?;
    }
    super::super::budget::hold(tx, "auction", &order, actor.id, hold).await?;
    tx.execute(
        "INSERT INTO frontier_market_bids(order_id,version,bidder,request_key,amount,at)
         VALUES($1,$2,$3,$4,$5,$6::text::timestamptz)",
        &[&order, &version, &actor.id, &key, &input.amount, &stamp],
    )
    .await
    .map_err(busy)?;
    Ok(
        json!({"order_id":order,"order_version":version,"highest_bid":input.amount,
        "frozen_delta":hold,"balance":balance}),
    )
}

pub(super) async fn settle_due(db: &mut Client) -> Result<()> {
    // A candidate can be stale (including an in-flight bid accepted before
    // the deadline). Lock wallets in request order and recheck the version.
    let due = db
        .query(
            "SELECT o.id,o.seller,o.leader,o.version,s.village FROM frontier_market_orders o
         JOIN frontier_market_slots s ON s.id=o.slot_id
         WHERE status='active' AND leader IS NOT NULL AND ends_at<=statement_timestamp()
         ORDER BY o.ends_at,o.id LIMIT 64",
            &[],
        )
        .await
        .map_err(busy)?;
    for row in due {
        let (order, seller, winner, version): (&str, &str, &str, i32) =
            (row.get(0), row.get(1), row.get(2), row.get(3));
        let tx = db.transaction().await.map_err(busy)?;
        let locked = tx
            .query(
                "SELECT id FROM players WHERE id=$1 OR id=$2 ORDER BY id FOR UPDATE SKIP LOCKED",
                &[&seller, &winner],
            )
            .await
            .map_err(busy)?;
        if locked.len() != 2 {
            continue;
        }
        if let Some(village) = row.get::<_, Option<&str>>(4) {
            super::super::village_market::lock_village(&tx, village).await?;
        }
        let Some(sale)=tx.query_opt(
            "UPDATE frontier_market_orders SET status='sold',buyer=leader,version=version+1,closed_at=ends_at
             WHERE id=$1 AND version=$2 AND status='active' AND kind='auction' AND leader=$3
               AND ends_at<=clock_timestamp() RETURNING highest_bid,fee_coins",
            &[&order,&version,&winner],
        ).await.map_err(busy)? else {continue};
        let price = i64::from(sale.get::<_, i32>(0));
        let fee = i64::from(sale.get::<_, i32>(1));
        super::super::budget::close(&tx, "auction", order, true).await?;
        // The winning bid already reduced spendable coins. Only retire the hold.
        wallet(
            &tx,
            winner,
            &format!("auction-win:{order}"),
            0,
            -price,
            "竞拍成交",
        )
        .await?;
        wallet(
            &tx,
            seller,
            &format!("market-sale:{order}"),
            price - fee,
            0,
            "拍卖出售",
        )
        .await?;
        tx.commit().await.map_err(busy)?;
    }
    Ok(())
}
