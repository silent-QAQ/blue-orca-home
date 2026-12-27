use super::{Action, Result, busy, conflict, invalid};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) async fn counterparty(
    tx: &Transaction<'_>,
    who: &str,
    action: &Action,
) -> Result<Option<String>> {
    let Some(id) = action.args.get("id").and_then(Value::as_i64) else {
        return Ok(None);
    };
    Ok(tx
        .query_opt(
            "SELECT worker FROM posts WHERE id=$1 AND sender=$2 AND channel='help'
             AND reward>0 AND NOT closed AND worker IS NOT NULL",
            &[&id, &who],
        )
        .await
        .map_err(busy)?
        .map(|row| row.get(0)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Publish {
    text: String,
    amount: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    id: i64,
}

pub(super) async fn apply(tx: &Transaction<'_>, who: &str, action: Action) -> Result<Value> {
    let revision: i64 = tx
        .query_opt("SELECT revision FROM players WHERE id=$1", &[&who])
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NOT_JOINED", "请先进入世界"))?
        .get(0);
    if revision != action.expected_version {
        return Err(conflict("VERSION_CONFLICT", "请重新读取居民状态"));
    }

    let result = if action.kind == "bounty.publish" {
        let post: Publish =
            serde_json::from_value(action.args).map_err(|_| invalid("请填写求助内容和悬赏金额"))?;
        super::budget::charge(tx, who, i64::from(post.amount)).await?;
        let id = super::super::bounty::create(tx, who, &post.text, post.amount).await?;
        super::budget::hold(tx, "bounty", &id.to_string(), who, i64::from(post.amount)).await?;
        json!({"published":true,"id":id})
    } else {
        let op = action
            .kind
            .strip_prefix("bounty.")
            .filter(|op| matches!(*op, "claim" | "withdraw" | "cancel" | "pay"))
            .ok_or_else(|| invalid("未知悬赏操作"))?;
        let change: Change =
            serde_json::from_value(action.args).map_err(|_| invalid("请指定悬赏编号"))?;
        super::super::bounty::change(tx, who, change.id, op).await?;
        if matches!(op, "cancel" | "pay") {
            super::budget::close(tx, "bounty", &change.id.to_string(), op == "pay").await?;
        }
        json!({"id":change.id,"op":op})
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
    result["revision"] = json!(revision);
    Ok(result)
}
