use super::{Result, Transaction, busy, conflict, invalid};

pub(super) async fn notify(
    tx: &Transaction<'_>,
    owner: &str,
    actor: &str,
    post: Option<i64>,
    message: &str,
) -> Result<()> {
    if owner != actor {
        tx.execute(
            "INSERT INTO inbox(owner,actor,subject,message) VALUES($1,$2,$3,$4)",
            &[&owner, &actor, &post, &message],
        )
        .await
        .map_err(busy)?;
    }
    Ok(())
}

async fn credit(
    tx: &Transaction<'_>,
    player: &str,
    key: &str,
    amount: i64,
    reason: &str,
) -> Result<()> {
    let count = tx
        .execute(
            "WITH payment AS (
 UPDATE players SET balance=balance+$3::bigint WHERE id=$1 AND balance+$3>=0 RETURNING balance)
 INSERT INTO ledger(player,key,delta,balance,reason,at) SELECT $1::text,$2,$3,balance,$4,statement_timestamp() FROM payment",
            &[&player, &key, &amount, &reason],
        )
        .await
        .map_err(busy)?;
    if count != 1 {
        return Err(conflict("鲸币不足，未发布悬赏"));
    }
    Ok(())
}

pub(super) async fn create(
    tx: &Transaction<'_>,
    player: &str,
    text: &str,
    amount: i32,
) -> Result<i64> {
    if !(1..=1000000).contains(&amount)
        || text.trim().is_empty()
        || text.chars().count() > 1200
        || text.contains('\0')
    {
        return Err(invalid("请填写求助内容和有效的悬赏金额"));
    }
    if amount
        > tx.query_one("SELECT bounty_cap FROM economy", &[])
            .await
            .map_err(busy)?
            .get::<_, i32>(0)
    {
        return Err(conflict("单笔悬赏不能超过每日悬赏收入上限"));
    }
    let id: i64 = tx
        .query_one(
            "INSERT INTO posts(sender,body,channel,reward) VALUES($1,$2,'help',$3) RETURNING id",
            &[&player, &text.trim(), &amount],
        )
        .await
        .map_err(busy)?
        .get(0);
    credit(
        tx,
        player,
        &format!("reserve:{id}"),
        -i64::from(amount),
        "悬赏托管",
    )
    .await?;
    Ok(id)
}

async fn check_cap(tx: &Transaction<'_>, worker: &str, amount: i64) -> Result<()> {
    // Frontier reservations are installed only in the frontier ruleset. Keep
    // legacy databases on the same path without referencing a missing table.
    let reserved: i64 = if tx
        .query_one(
            "SELECT to_regprocedure('frontier_income_reserved(text,timestamp with time zone)') IS NOT NULL",
            &[],
        )
        .await
        .map_err(busy)?
        .get::<_, bool>(0)
    {
        tx.query_one(
            "SELECT frontier_income_reserved($1,clock_timestamp())",
            &[&worker],
        )
        .await
        .map_err(busy)?
        .get(0)
    } else {
        0
    };
    // All settlements hold the cross-wallet advisory lock through commit.
    let available: i64 = tx
        .query_one(
            "SELECT bounty_cap-bounty_earned($1,clock_timestamp()) FROM economy",
            &[&worker],
        )
        .await
        .map_err(busy)?
        .get(0);
    if amount > available - reserved {
        return Err(conflict(
            "承接人当日悬赏与代工收入额度不足，请在北京时间零点后重试",
        ));
    }
    Ok(())
}

pub(super) async fn change(tx: &Transaction<'_>, player: &str, id: i64, op: &str) -> Result<()> {
    let row=tx.query_opt("SELECT sender,reward,worker FROM posts WHERE id=$1 AND channel='help' AND reward>0 AND NOT closed FOR UPDATE",&[&id]).await.map_err(busy)?.ok_or_else(||conflict("悬赏不存在或已关闭"))?;
    let owner: String = row.get(0);
    let amount = i64::from(row.get::<_, i32>(1));
    let worker: Option<String> = row.get(2);
    let key = format!("release:{id}");
    match (op, player == owner, worker.as_deref()) {
        ("claim", false, None) => {
            check_cap(tx, player, amount).await?;
            if tx.query_opt("SELECT 1 FROM relations WHERE status='blocked' AND ((player=$1 AND other=$2) OR (player=$2 AND other=$1))",&[&owner,&player]).await.map_err(busy)?.is_some(){return Err(conflict("无法接取该悬赏"))}
            tx.execute("UPDATE posts SET worker=$2 WHERE id=$1", &[&id, &player])
                .await
                .map_err(busy)?;
            notify(tx, &owner, player, Some(id), "接取了你的悬赏").await?;
        }
        ("withdraw", false, Some(w)) if w == player => {
            tx.execute("UPDATE posts SET worker=NULL WHERE id=$1", &[&id])
                .await
                .map_err(busy)?;
            notify(tx, &owner, player, Some(id), "放弃了悬赏，已重新开放").await?;
        }
        ("cancel", true, None) => {
            credit(tx, &owner, &key, amount, "悬赏退回").await?;
            tx.execute("UPDATE posts SET closed=true WHERE id=$1", &[&id])
                .await
                .map_err(busy)?;
        }
        ("pay", true, Some(w)) => {
            check_cap(tx, w, amount).await?;
            credit(tx, w, &key, amount, "完成悬赏").await?;
            tx.execute(
                "UPDATE posts SET closed=true,settled=true WHERE id=$1",
                &[&id],
            )
            .await
            .map_err(busy)?;
            notify(tx, w, player, Some(id), "已验收，悬赏鲸币到账").await?;
        }
        _ => return Err(conflict("当前身份或悬赏状态不允许此操作")),
    }
    Ok(())
}
