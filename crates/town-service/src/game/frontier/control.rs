use super::{Action, ApiError, Game, Player, Result, busy, conflict, invalid};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Grant {
    daily_limit: i64,
    single_limit: i64,
    min_balance: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Suggestion {
    goal: String,
    control_epoch: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Renewal {
    control_epoch: i64,
    reason: Option<String>,
    suggestion_id: Option<i64>,
    decision: Option<String>,
}

pub(super) async fn read(State(game): State<Game>, headers: HeaderMap) -> Result<Json<Value>> {
    let player = game.player(&headers).await?;
    let row = game
        .pool
        .get()
        .await
        .map_err(busy)?
        .query_opt(
            "SELECT coalesce(c.mode,'manual'),coalesce(c.epoch,1),c.client_id,
                    to_char(c.lease_until AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'),
                    jsonb_build_object(
                        'daily_limit',least(c.agent_daily_limit,b.daily_limit),
                        'single_limit',least(c.agent_single_limit,b.single_limit),
                        'min_balance',c.agent_min_balance,
                        'used_today',coalesce(d.agent_spent,0),
                        'carryover_held',h.total,
                        'agent_carryover_held',h.agent_total,
                        'remaining_today',greatest(0,least(
                            greatest(0,c.agent_daily_limit-h.agent_total)-coalesce(d.agent_spent,0),
                            greatest(0,b.daily_limit-h.total)-coalesce(d.spent,0))),
                        'available_to_commit',CASE WHEN c.lease_until>statement_timestamp()
                          THEN greatest(0,least(p.balance-c.agent_min_balance,
                            greatest(0,c.agent_daily_limit-h.agent_total)-coalesce(d.agent_spent,0),
                            greatest(0,b.daily_limit-h.total)-coalesce(d.spent,0))) ELSE 0 END),
                    coalesce(c.lease_until>statement_timestamp(),false),
                    jsonb_build_object('daily_limit',c.agent_daily_limit,
                        'single_limit',c.agent_single_limit,'min_balance',c.agent_min_balance),
                    CASE WHEN c.lease_until>statement_timestamp() AND c.suggestion_id IS NOT NULL
                        THEN jsonb_build_object('id',c.suggestion_id,'goal',c.suggestion_goal,
                            'decision',c.suggestion_decision) END,
                    CASE WHEN c.lease_until>statement_timestamp() THEN c.agent_reason ELSE '' END
             FROM players p CROSS JOIN frontier_budget_config b
             LEFT JOIN resident_control c ON c.resident=p.id
             LEFT JOIN frontier_daily_budget d ON d.resident=p.id
               AND d.budget_day=(statement_timestamp() AT TIME ZONE 'Asia/Shanghai')::date
             CROSS JOIN LATERAL frontier_budget_carry(p.id,
               (statement_timestamp() AT TIME ZONE 'Asia/Shanghai')::date) h
             WHERE p.id=$1",
            &[&player.id],
        )
        .await
        .map_err(busy)?;
    let state = row.map_or_else(
        || json!({"mode":"manual","epoch":1,"client_id":null,"lease_until":null,"lease_active":false,"suggestion":null,"reason":""}),
        |row| {
            json!({
                "mode": row.get::<_, String>(0),
                "epoch": row.get::<_, i64>(1),
                "client_id": row.get::<_, Option<String>>(2),
                "lease_until": row.get::<_, Option<String>>(3),
                "lease_active": row.get::<_, bool>(5),
                "suggestion": row.get::<_, Option<Value>>(7),
                "reason": row.get::<_, String>(8),
                "configured_budget": if row.get::<_, &str>(0) == "agent" {
                    row.get::<_, Value>(6)
                } else {Value::Null},
                "budget": if row.get::<_, &str>(0) == "agent" {
                    row.get::<_, Value>(4)
                } else {Value::Null},
            })
        },
    );
    Ok(Json(json!({
        "resident_id": player.id,
        "actor_kind": player.actor_kind,
        "scopes": player.scopes,
        "client_id": player.client_id,
        "agent_session_ready": player.actor_kind == "human" && player.active_agent_client_id.is_some(),
        "control": state,
    })))
}

pub(super) fn require_scope(player: &Player, kind: &str) -> Result<()> {
    if player.actor_kind == "human" {
        return Ok(());
    }
    let required = match kind {
        "control.renew" => "observe",
        "home.save" | "home.restore" | "appearance.publish" | "appearance.upload" => "creative",
        "community.found"
        | "community.apply"
        | "community.leave"
        | "community.admit"
        | "community.officer"
        | "community.goal"
        | "community.fund"
        | "community.payout"
        | "community.deposit"
        | "community.withdraw"
        | "community.contribute" => "organization",
        _ => match kind.split('.').next() {
            Some("social" | "community" | "inbox") => "social",
            Some("market" | "commission" | "bounty") => "market",
            Some("home" | "rental") => "housing",
            Some("village") => "organization",
            Some(
                "move" | "farm" | "work" | "food" | "vehicle" | "livestock" | "processing"
                | "production",
            ) => "work",
            _ => {
                return Err(ApiError(
                    StatusCode::FORBIDDEN,
                    "NO_PERMISSION",
                    "仅限本人操作".into(),
                ));
            }
        },
    };
    if player.scopes.iter().any(|s| s == required) {
        Ok(())
    } else {
        Err(ApiError(
            StatusCode::FORBIDDEN,
            "SCOPE_REQUIRED",
            format!("密钥缺少 {required} 权限"),
        ))
    }
}

pub(super) async fn authorize(
    tx: &Transaction<'_>,
    player: &Player,
    action: &Action,
    control_epoch: Option<i64>,
) -> Result<()> {
    if action.kind.starts_with("control.") {
        let permitted = match action.kind.as_str() {
            "control.renew" => player.actor_kind == "agent",
            "control.grant" | "control.pause" | "control.take" | "control.revoke"
            | "control.suggest" => player.actor_kind == "human",
            _ => return Err(invalid("未知控制操作")),
        };
        if !permitted {
            return Err(ApiError(
                StatusCode::FORBIDDEN,
                "NO_PERMISSION",
                "当前身份不能执行此控制操作".into(),
            ));
        }
        return Ok(());
    }

    authorize_lease(tx, player, control_epoch).await
}

pub(super) async fn authorize_lease(
    tx: &Transaction<'_>,
    player: &Player,
    control_epoch: Option<i64>,
) -> Result<()> {
    let Some(row) = tx
        .query_opt(
            "SELECT mode,epoch,client_id,lease_until>clock_timestamp()
             FROM resident_control WHERE resident=$1",
            &[&player.id],
        )
        .await
        .map_err(busy)?
    else {
        return if player.actor_kind == "human" {
            Ok(())
        } else {
            Err(control_lost())
        };
    };
    let mode: String = row.get(0);
    let epoch: i64 = row.get(1);
    let active_client: Option<String> = row.get(2);
    let lease_valid: Option<bool> = row.get(3);
    if player.actor_kind == "human" && mode == "manual" {
        return Ok(());
    }
    if player.actor_kind == "agent"
        && mode == "agent"
        && active_client.as_deref() == Some(player.client_id.as_str())
        && lease_valid == Some(true)
        && control_epoch == Some(epoch)
    {
        tx.query_one(
            "SELECT set_config('town.agent_budget_resident',$1,true)",
            &[&player.id],
        )
        .await
        .map_err(busy)?;
        return Ok(());
    }
    Err(control_lost())
}

pub(super) async fn apply(tx: &Transaction<'_>, player: &Player, action: Action) -> Result<Value> {
    if matches!(
        action.kind.as_str(),
        "control.pause" | "control.revoke" | "control.take"
    ) && tx
        .query_opt(
            "SELECT resident FROM resident_control WHERE resident=$1 AND mode='agent'",
            &[&player.id],
        )
        .await
        .map_err(busy)?
        .is_some()
    {
        // execute() settled completed work before dispatching this transition.
        super::work::cancel(tx, &player.id).await?;
        tx.execute(
            "UPDATE players SET revision=revision+1 WHERE id=$1",
            &[&player.id],
        )
        .await
        .map_err(busy)?;
    }
    match action.kind.as_str() {
        "control.grant" => {
            if action.args.get("client_id").is_some() {
                return Err(invalid("授权目标由账号服务自动选择，不接受手填客户端编号"));
            }
            let grant: Grant =
                serde_json::from_value(action.args).map_err(|_| invalid("授权预算参数无效"))?;
            if grant.single_limit < 0
                || grant.daily_limit < grant.single_limit
                || grant.min_balance < 0
            {
                return Err(invalid("预算和保留余额不能为负，单笔额度不能超过日额度"));
            }
            let client_id = player
                .active_agent_client_id
                .as_deref()
                .filter(|id| !id.trim().is_empty() && id.len() <= 128)
                .ok_or_else(|| {
                    conflict("AGENT_SESSION_REQUIRED", "账号当前没有有效的 Agent 会话")
                })?;
            if client_id == player.client_id {
                return Err(invalid("不能把当前真人会话设为 Agent"));
            }
            let row = tx
                .query_one(
                    "INSERT INTO resident_control(resident,mode,epoch,client_id,lease_until,updated_at,
                     agent_daily_limit,agent_single_limit,agent_min_balance)
                     VALUES($1,'agent',1,$2,clock_timestamp()+interval '90 seconds',clock_timestamp(),$3,$4,$5)
                     ON CONFLICT(resident) DO UPDATE SET
                       mode='agent',epoch=resident_control.epoch+1,client_id=EXCLUDED.client_id,
                       lease_until=EXCLUDED.lease_until,updated_at=clock_timestamp(),
                       agent_daily_limit=EXCLUDED.agent_daily_limit,
                       agent_single_limit=EXCLUDED.agent_single_limit,
                       agent_min_balance=EXCLUDED.agent_min_balance
                     RETURNING epoch,to_char(lease_until AT TIME ZONE 'UTC',
                       'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
                    &[&player.id, &client_id,&grant.daily_limit,&grant.single_limit,&grant.min_balance],
                )
                .await
                .map_err(busy)?;
            Ok(json!({
                "mode":"agent",
                "control_epoch":row.get::<_,i64>(0),
                "client_id":client_id,
                "lease_until":row.get::<_,String>(1),
            }))
        }
        "control.suggest" => {
            let request: Suggestion =
                serde_json::from_value(action.args).map_err(|_| invalid("请指定建议目标"))?;
            if !matches!(
                request.goal.as_str(),
                "auto" | "home" | "farm" | "earn" | "rest"
            ) {
                return Err(invalid("建议目标应为 auto、home、farm、earn 或 rest"));
            }
            let client = player
                .active_agent_client_id
                .as_deref()
                .ok_or_else(control_lost)?;
            let row = tx.query_opt(
                "UPDATE resident_control SET suggestion_id=nextval('frontier_suggestion_ids'),
                    suggestion_goal=$3,suggestion_decision='pending',agent_reason='',updated_at=clock_timestamp()
                 WHERE resident=$1 AND mode='agent' AND client_id=$2 AND lease_until>clock_timestamp()
                    AND ($4::bigint IS NULL OR epoch=$4)
                 RETURNING epoch,suggestion_id",
                &[&player.id, &client, &request.goal, &request.control_epoch],
            ).await.map_err(busy)?.ok_or_else(control_lost)?;
            Ok(json!({"mode":"agent","control_epoch":row.get::<_,i64>(0),
                "suggestion":{"id":row.get::<_,i64>(1),"goal":request.goal,"decision":"pending"}}))
        }
        "control.renew" => {
            let input: Renewal = serde_json::from_value(action.args)
                .map_err(|_| invalid("续租需要控制版本和有效的回复参数"))?;
            let epoch = input.control_epoch;
            let reason = input.reason.as_deref().map(str::trim);
            if reason.is_some_and(|text| {
                text.chars().count() > 160 || text.chars().any(char::is_control)
            }) {
                return Err(invalid("决策说明最多 160 字，不能包含控制字符"));
            }
            match (input.suggestion_id, input.decision.as_deref()) {
                (None, None) => {}
                (Some(id), Some("accepted" | "deferred" | "declined")) if id > 0 => {}
                _ => return Err(invalid("请同时提供建议编号和接受、延后或拒绝的决定")),
            }
            // A newer human suggestion can arrive between observation and
            // renewal. Keep the lease alive without acknowledging the wrong goal.
            let row = tx
                .query_opt(
                    "UPDATE resident_control SET lease_until=clock_timestamp()+interval '90 seconds',
                         agent_reason=CASE WHEN $4::bigint IS NULL OR suggestion_id=$4
                            THEN coalesce($5::text,agent_reason) ELSE agent_reason END,
                         suggestion_decision=CASE WHEN suggestion_id=$4 THEN $6::text
                            ELSE suggestion_decision END,
                         updated_at=clock_timestamp()
                     WHERE resident=$1 AND mode='agent' AND epoch=$2 AND client_id=$3
                       AND lease_until>clock_timestamp()
                     RETURNING to_char(lease_until AT TIME ZONE 'UTC',
                       'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'),
                       coalesce(suggestion_id=$4,false)",
                    &[&player.id, &epoch, &player.client_id, &input.suggestion_id, &reason, &input.decision],
                )
                .await
                .map_err(busy)?
                .ok_or_else(control_lost)?;
            Ok(
                json!({"mode":"agent","control_epoch":epoch,"lease_until":row.get::<_,String>(0),
                "suggestion_updated":row.get::<_,bool>(1)}),
            )
        }
        "control.pause" | "control.revoke" => {
            let row = tx
                .query_one(
                    "INSERT INTO resident_control(resident,mode,epoch,client_id,lease_until,updated_at)
                     VALUES($1,'paused',1,NULL,NULL,clock_timestamp())
                     ON CONFLICT(resident) DO UPDATE SET mode='paused',
                       epoch=resident_control.epoch+1,client_id=NULL,lease_until=NULL,
                       updated_at=clock_timestamp()
                     RETURNING epoch",
                    &[&player.id],
                )
                .await
                .map_err(busy)?;
            Ok(json!({"mode":"paused","control_epoch":row.get::<_,i64>(0)}))
        }
        "control.take" => {
            let row = tx
                .query_one(
                    "INSERT INTO resident_control(resident,mode,epoch,client_id,lease_until,updated_at)
                     VALUES($1,'manual',1,NULL,NULL,clock_timestamp())
                     ON CONFLICT(resident) DO UPDATE SET mode='manual',
                       epoch=resident_control.epoch+1,client_id=NULL,lease_until=NULL,
                       updated_at=clock_timestamp()
                     RETURNING epoch",
                    &[&player.id],
                )
                .await
                .map_err(busy)?;
            Ok(json!({"mode":"manual","control_epoch":row.get::<_,i64>(0)}))
        }
        _ => Err(invalid("未知控制操作")),
    }
}

fn control_lost() -> ApiError {
    conflict("CONTROL_LOST", "控制权已暂停、过期或已由其他客户端接管")
}
