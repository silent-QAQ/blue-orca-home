use super::{Result, busy, conflict};
use deadpool_postgres::Transaction;

pub(super) async fn require_human_for_deferred(tx: &Transaction<'_>, resident: &str) -> Result<()> {
    if tx
        .query_one(
            "SELECT coalesce(current_setting('town.agent_budget_resident',true)=$1,false)",
            &[&resident],
        )
        .await
        .map_err(busy)?
        .get::<_, bool>(0)
    {
        return Err(conflict(
            "HUMAN_APPROVAL_REQUIRED",
            "延后扣款须由真人本人确认",
        ));
    }
    Ok(())
}

pub(super) async fn charge(tx: &Transaction<'_>, resident: &str, amount: i64) -> Result<()> {
    commit_amount(tx, resident, amount, amount).await
}

pub(super) async fn commit_amount(
    tx: &Transaction<'_>,
    resident: &str,
    amount: i64,
    total: i64,
) -> Result<()> {
    if amount <= 0 {
        return Ok(());
    }
    let config = tx
        .query_one(
            "SELECT b.daily_limit,b.single_limit,c.agent_daily_limit,c.agent_single_limit,
                    c.agent_min_balance,p.balance,h.total,h.agent_total
             FROM frontier_budget_config b CROSS JOIN players p
             LEFT JOIN resident_control c ON c.resident=p.id AND c.mode='agent'
               AND p.id=current_setting('town.agent_budget_resident',true)
             CROSS JOIN LATERAL frontier_budget_carry(p.id,
                 (transaction_timestamp() AT TIME ZONE 'Asia/Shanghai')::date) h
             WHERE b.singleton AND p.id=$1",
            &[&resident],
        )
        .await
        .map_err(busy)?;
    let daily_limit: i64 = config.get(0);
    let single_limit: i64 = config.get(1);
    if total > single_limit {
        return Err(conflict("SINGLE_SPEND_LIMIT", "单笔支出超过居民预算上限"));
    }
    let agent_daily: Option<i64> = config.get(2);
    if let Some(daily) = agent_daily {
        if total > config.get::<_, i64>(3) {
            return Err(conflict(
                "AGENT_SINGLE_SPEND_LIMIT",
                "单笔支出超过 Agent 授权额度",
            ));
        }
        if amount > daily.saturating_sub(config.get(7)) {
            return Err(agent_daily_limit());
        }
        if amount > config.get::<_, i64>(5) - config.get::<_, i64>(4) {
            return Err(conflict("AGENT_MIN_BALANCE", "扣款后将低于授权保留余额"));
        }
    }
    let daily_limit = daily_limit.saturating_sub(config.get(6));
    if amount > daily_limit {
        return Err(daily_limit_error());
    }
    let agent_daily = agent_daily.map(|limit| limit.saturating_sub(config.get(7)));
    let agent_delta = if agent_daily.is_some() { amount } else { 0 };
    let row = tx
        .query_opt(
            "INSERT INTO frontier_daily_budget(resident,budget_day,spent,agent_spent)
             VALUES($1,(transaction_timestamp() AT TIME ZONE 'Asia/Shanghai')::date,$2,$4)
             ON CONFLICT(resident,budget_day) DO UPDATE
               SET spent=frontier_daily_budget.spent+EXCLUDED.spent,
                   agent_spent=frontier_daily_budget.agent_spent+EXCLUDED.agent_spent
               WHERE frontier_daily_budget.spent<=$3-EXCLUDED.spent
                 AND ($5::bigint IS NULL OR frontier_daily_budget.agent_spent<=$5-EXCLUDED.agent_spent)
             RETURNING spent",
            &[&resident, &amount, &daily_limit,&agent_delta,&agent_daily],
        )
        .await
        .map_err(busy)?;
    if row.is_none() {
        if let Some(limit) = agent_daily {
            let already: i64 = tx
                .query_one(
                    "SELECT agent_spent FROM frontier_daily_budget WHERE resident=$1
                 AND budget_day=(transaction_timestamp() AT TIME ZONE 'Asia/Shanghai')::date",
                    &[&resident],
                )
                .await
                .map_err(busy)?
                .get(0);
            if already > limit - amount {
                return Err(agent_daily_limit());
            }
        }
        return Err(daily_limit_error());
    }
    Ok(())
}

fn daily_limit_error() -> super::ApiError {
    conflict("DAILY_SPEND_LIMIT", "今日支出预算不足")
}

fn agent_daily_limit() -> super::ApiError {
    conflict("AGENT_DAILY_SPEND_LIMIT", "今日 Agent 授权支出额度不足")
}

// Call after the ordinary charge, while the wallet and commitment are still locked.
pub(super) async fn hold(
    tx: &Transaction<'_>,
    kind: &str,
    reference: &str,
    resident: &str,
    amount: i64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO frontier_budget_holds(kind,reference,resident,budget_day,amount,agent)
         VALUES($1,$2,$3,(transaction_timestamp() AT TIME ZONE 'Asia/Shanghai')::date,$4,
                coalesce(current_setting('town.agent_budget_resident',true)=$3,false))
         ON CONFLICT(kind,reference,resident,budget_day,agent) DO UPDATE
         SET amount=frontier_budget_holds.amount+excluded.amount",
        &[&kind, &reference, &resident, &amount],
    )
    .await
    .map_err(busy)?;
    Ok(())
}

pub(super) async fn close(
    tx: &Transaction<'_>,
    kind: &str,
    reference: &str,
    paid: bool,
) -> Result<()> {
    tx.execute(
        "WITH released AS (
            DELETE FROM frontier_budget_holds WHERE kind=$1 AND reference=$2
            RETURNING resident,budget_day,amount,agent
         ), today AS (SELECT (transaction_timestamp() AT TIME ZONE 'Asia/Shanghai')::date AS day)
         INSERT INTO frontier_daily_budget(resident,budget_day,spent,agent_spent)
         SELECT resident,day,sum(amount),coalesce(sum(amount) FILTER (WHERE agent),0)
         FROM released CROSS JOIN today WHERE $3 AND budget_day<day GROUP BY resident,day
         ON CONFLICT(resident,budget_day) DO UPDATE SET
           spent=frontier_daily_budget.spent+excluded.spent,
           agent_spent=frontier_daily_budget.agent_spent+excluded.agent_spent",
        &[&kind, &reference, &paid],
    )
    .await
    .map_err(busy)?;
    Ok(())
}
