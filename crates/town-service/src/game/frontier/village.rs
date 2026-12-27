use super::{Action, CENTER, Game, Reply, Result, busy, conflict, invalid, lock_profile, world};
use axum::{Json, extract::State, http::HeaderMap};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    name: String,
    founders: BTreeMap<String, i32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    id: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Vote {
    id: Uuid,
    approve: bool,
}

fn parse<T: serde::de::DeserializeOwned>(v: Value) -> Result<T> {
    serde_json::from_value(v).map_err(|_| invalid("建村参数无效"))
}

pub(super) async fn lock_commit(tx: &Transaction<'_>, who: &str, a: &Action) -> Result<()> {
    let p: Proposal = parse(a.args.clone())?;
    let rows = tx
        .query(
            "SELECT id,suspended FROM players WHERE id=$1 OR id IN (
          SELECT s.resident FROM frontier_village_signatures s
          JOIN frontier_village_proposals p ON p.id=s.proposal
          WHERE p.id=$2 AND p.founder=$1) ORDER BY id FOR UPDATE",
            &[&who, &p.id.to_string()],
        )
        .await
        .map_err(busy)?;
    if rows.iter().any(|r| r.get::<_, bool>(1)) {
        return Err(conflict("FOUNDER_UNAVAILABLE", "有居民已暂停操作"));
    }
    Ok(())
}

pub(super) async fn read(State(g): State<Game>, h: HeaderMap) -> Reply {
    let p = g.player(&h).await?;
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    lock_profile(&tx, &p.id).await?;
    let r = tx.query_opt(
        "SELECT jsonb_build_object('village',frontier_village_info($1,$2),
          'proposals',coalesce((SELECT jsonb_agg(q) FROM (
          SELECT p.id,p.name,p.x-$2 AS x,p.y-$2 AS y,p.founder,p.expires_at,s.contribution,s.approved,
          p.upgrade_village,p.target_level,
          CASE WHEN p.status='pending' AND p.expires_at<=now() THEN 'expired' ELSE p.status END AS status,
          (SELECT count(*) FROM frontier_village_signatures t WHERE t.proposal=p.id AND NOT t.approved) AS pending
          FROM frontier_village_signatures s JOIN frontier_village_proposals p ON p.id=s.proposal
          WHERE s.resident=$1 ORDER BY p.expires_at DESC,p.id LIMIT 32) q),'[]'::jsonb))
         FROM players WHERE id=$1", &[&p.id,&CENTER],
    ).await.map_err(busy)?.ok_or_else(|| conflict("NOT_JOINED","请先进入世界"))?;
    let mut data: Value = r.get(0);
    data["permits"] = super::permits::list(&tx, &p.id).await?;
    if let Some(id) = data["village"]["id"].as_str() {
        let funds = bill(&tx, id).await?;
        let market = super::village_market::details(&tx, id).await?;
        let facilities = super::village_facilities::details(&tx, id).await?;
        let granary = super::granary::observe(&tx, &p.id, id).await?;
        let travel = super::village_travel::settings(&tx, id).await?;
        let meeting: Value = tx
            .query_one("SELECT village_motion_board($1,$2)", &[&id, &p.id])
            .await
            .map_err(busy)?
            .get(0);
        data["village"]["motions"] = meeting;
        data["village"]["granary"] = granary;
        data["village"]["facilities"] = facilities;
        data["village"]["travel"] = travel;
        data["village"]["treasury"] = funds;
        data["village"]["market"] = market;
    }
    tx.commit().await.map_err(busy)?;
    Ok(Json(data))
}

pub(super) async fn bill(tx: &Transaction<'_>, id: &str) -> Result<Value> {
    Ok(tx
        .query_one("SELECT village_bill($1,village_now())", &[&id])
        .await
        .map_err(busy)?
        .get(0))
}

pub(super) fn schedule(game: Game) {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(std::time::Duration::from_secs(5));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            timer.tick().await;
            if let Err(err) = bill_due(&game).await {
                eprintln!("frontier village maintenance: {}", err.1);
            }
        }
    });
}

async fn bill_due(game: &Game) -> Result<()> {
    let mut db = game.pool.get().await.map_err(busy)?;
    let rows = db
        .query(
            "SELECT id FROM frontier_villages
         WHERE created_at+(billed_days+1)*interval '24 hours'<=(SELECT village_now())
         ORDER BY created_at+(billed_days+1)*interval '24 hours',id LIMIT 64",
            &[],
        )
        .await
        .map_err(busy)?;
    for r in rows {
        let id: &str = r.get(0);
        let tx = db.transaction().await.map_err(busy)?;
        if tx
            .query_opt(
                "SELECT id FROM frontier_villages WHERE id=$1 FOR UPDATE SKIP LOCKED",
                &[&id],
            )
            .await
            .map_err(busy)?
            .is_some()
        {
            bill(&tx, id).await?;
        }
        tx.commit().await.map_err(busy)?;
    }
    Ok(())
}

async fn donate(tx: &Transaction<'_>, who: &str, key: Uuid, args: Value) -> Result<Value> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Donation {
        amount: i64,
    }
    let Donation { amount } = parse(args)?;
    if !(1..=1_000_000).contains(&amount) {
        return Err(invalid("捐助金额须为 1 至 1000000 鲸币"));
    }
    let r = tx
        .query_opt(
            "SELECT village FROM frontier_village_members WHERE resident=$1",
            &[&who],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NO_VILLAGE", "请先加入村庄"))?;
    let id: &str = r.get(0);
    bill(tx, id).await?;
    super::budget::charge(tx, who, amount).await?;
    let balance: i64 = tx
        .query_opt(
            "UPDATE players SET balance=balance-$2 WHERE id=$1 AND balance>=$2 RETURNING balance",
            &[&who, &amount],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("INSUFFICIENT_FUNDS", "鲸币不足"))?
        .get(0);
    let key = key.to_string();
    tx.execute(
        "INSERT INTO ledger(player,key,delta,balance,reason) VALUES($1,$2,$3,$4,'村库捐助')",
        &[&who, &key, &(-amount), &balance],
    )
    .await
    .map_err(busy)?;
    tx.execute("INSERT INTO frontier_village_donations(village,resident,operation,amount) VALUES($1,$2,$3,$4)",
        &[&id,&who,&key,&amount]).await.map_err(busy)?;
    tx.execute(
        "UPDATE frontier_villages SET treasury=treasury+$2 WHERE id=$1",
        &[&id, &amount],
    )
    .await
    .map_err(busy)?;
    bill(tx, id).await
}

async fn draft(
    tx: &Transaction<'_>,
    who: &str,
    world_id: &str,
    x: i32,
    y: i32,
    d: Draft,
) -> Result<Value> {
    let name = d.name.trim();
    if name.is_empty()
        || name.chars().count() > 32
        || name.chars().any(char::is_control)
        || d.founders.len() != 3
        || !d.founders.contains_key(who)
        || !d.founders.values().all(|n| (0..=3000).contains(n))
        || d.founders.values().sum::<i32>() != 3000
    {
        return Err(invalid("须指定三位创办人，合计出资 3000 鲸币，并填写村名"));
    }
    if d.founders[who] > 0 {
        super::budget::require_human_for_deferred(tx, who).await?;
    }
    if !(40..crate::WORLD_SIZE - 40).contains(&x)
        || !(40..crate::WORLD_SIZE - 40).contains(&y)
        || world::protected(x, y)
    {
        return Err(conflict(
            "INVALID_SITE",
            "村庄超出世界边界或中心位于传送塔保护区",
        ));
    }
    let founders: Vec<_> = d.founders.keys().cloned().collect();
    if tx
        .query_one(
            "SELECT count(*) FROM players WHERE id=ANY($1) AND world_id=$2 AND NOT suspended
          AND inside IS NULL AND (x-$3)^2+(y-$4)^2<=400",
            &[&founders, &world_id, &x, &y],
        )
        .await
        .map_err(busy)?
        .get::<_, i64>(0)
        != 3
    {
        return Err(conflict("FOUNDER_DISTANCE", "三位创办人必须在中心 20 格内"));
    }
    tx.execute(
        "UPDATE frontier_village_proposals SET status='cancelled'
                WHERE founder=$1 AND status='pending' AND expires_at<=now()",
        &[&who],
    )
    .await
    .map_err(busy)?;
    let id = Uuid::new_v4().to_string();
    if tx
        .execute(
            "INSERT INTO frontier_village_proposals(id,founder,world_id,name,x,y)
         VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING",
            &[&id, &who, &world_id, &name, &x, &y],
        )
        .await
        .map_err(busy)?
        == 0
    {
        return Err(conflict("PROPOSAL_EXISTS", "请先结束已有提案"));
    }
    let contributions: Vec<_> = d.founders.values().copied().collect();
    tx.execute(
        "INSERT INTO frontier_village_signatures(proposal,resident,contribution,approved)
         SELECT $1,f.id,f.coins,f.id=$2 FROM unnest($3::text[],$4::int[]) f(id,coins)
         UNION ALL SELECT $1,h,NULL,false FROM village_affected($5,$6,$7) h WHERE NOT(h=ANY($3))",
        &[&id, &who, &founders, &contributions, &world_id, &x, &y],
    )
    .await
    .map_err(busy)?;
    Ok(json!({"id":id,"x":x-CENTER,"y":y-CENTER}))
}

async fn commit(tx: &Transaction<'_>, who: &str, a: &Action) -> Result<Value> {
    let id = parse::<Proposal>(a.args.clone())?.id.to_string();
    let p = tx
        .query_opt(
            "SELECT world_id,name,x,y FROM frontier_village_proposals
         WHERE id=$1 AND founder=$2 AND upgrade_village IS NULL
           AND status='pending' AND expires_at>clock_timestamp() FOR UPDATE",
            &[&id, &who],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NO_PROPOSAL", "没有可提交的提案"))?;
    let (w, name, x, y): (&str, &str, i32, i32) = (p.get(0), p.get(1), p.get(2), p.get(3));
    world::lock_area(
        tx,
        w,
        ((x - 320).max(0), (y - 320).max(0)),
        (
            (x + 320).min(crate::WORLD_SIZE - 1),
            (y + 320).min(crate::WORLD_SIZE - 1),
        ),
    )
    .await?;
    let check=tx.query_one(
        "SELECT
         EXISTS(SELECT FROM frontier_villages WHERE world_id=$2 AND abs(x-$3)<half+40 AND abs(y-$4)<half+40),
         EXISTS(SELECT FROM frontier_village_signatures s JOIN players p ON p.id=s.resident
              LEFT JOIN frontier_village_members m ON m.resident=p.id
              WHERE s.proposal=$1 AND (NOT s.approved OR p.suspended OR p.world_id<>$2 OR m.resident IS NOT NULL
               OR (s.contribution IS NOT NULL AND (p.inside IS NOT NULL OR (p.x-$3)^2+(p.y-$4)^2>400)))),
         EXISTS(SELECT FROM village_affected($2,$3,$4) h
                WHERE NOT EXISTS(SELECT FROM frontier_village_signatures s WHERE s.proposal=$1 AND s.resident=h))
         OR EXISTS(SELECT FROM frontier_village_signatures s WHERE s.proposal=$1 AND s.contribution IS NULL
                AND NOT EXISTS (SELECT FROM village_affected($2,$3,$4) h WHERE h=s.resident))",
        &[&id,&w,&x,&y],
    ).await.map_err(busy)?;
    if check.get::<_, bool>(0) {
        return Err(conflict("VILLAGE_OVERLAP", "村界与现有村庄重叠"));
    }
    if check.get::<_, bool>(2) {
        return Err(conflict("CONSENT_CHANGED", "附近产权变化，请重新发起征询"));
    }
    if check.get::<_, bool>(1) {
        return Err(conflict(
            "CONSENT_REQUIRED",
            "尚未同意、已入其他村或创办人不在场",
        ));
    }
    let rows=tx.query(
        "SELECT resident,contribution FROM frontier_village_signatures WHERE proposal=$1 ORDER BY resident",&[&id],
    ).await.map_err(busy)?;
    for row in rows {
        let resident: &str = row.get(0);
        let amount = i64::from(row.get::<_, Option<i32>>(1).unwrap_or_default());
        super::budget::charge(tx, resident, amount).await?;
        let balance=tx.query_opt(
            "UPDATE players SET balance=balance-$2,revision=revision+CASE WHEN id=$3 THEN 0 ELSE 1 END
             WHERE id=$1 AND balance>=$2 RETURNING balance",&[&resident,&amount,&who],
        ).await.map_err(busy)?.ok_or_else(|| conflict("INSUFFICIENT_FUNDS","有创办人余额不足"))?;
        if amount > 0 {
            tx.execute("INSERT INTO ledger(player,key,delta,balance,reason) VALUES($1,$2,$3,$4,'建村出资')",
                &[&resident,&format!("village:{id}:founding"),&(-amount),&balance.get::<_,i64>(0)]).await.map_err(busy)?;
        }
    }
    let seed: i64 = tx
        .query_one("SELECT seed FROM worlds WHERE id=$1", &[&w])
        .await
        .map_err(busy)?
        .get(0);
    let (ex, ey) = super::village_travel::reserve(tx, w, seed as u64, (x, y)).await?;
    tx.execute(
        "INSERT INTO frontier_villages(id,world_id,name,x,y,mayor,entry_x,entry_y) VALUES($1,$2,$3,$4,$5,$6,$7,$8)",
        &[&id, &w, &name, &x, &y, &who,&ex,&ey],
    )
    .await
    .map_err(busy)?;
    tx.execute(
        "INSERT INTO frontier_village_members(resident,village)
        SELECT resident,proposal FROM frontier_village_signatures WHERE proposal=$1",
        &[&id],
    )
    .await
    .map_err(busy)?;
    tx.execute(
        "UPDATE frontier_village_proposals SET status='created' WHERE id=$1",
        &[&id],
    )
    .await
    .map_err(busy)?;
    Ok(json!({"id":id,"cost":3000,"size":80}))
}

async fn upgrade_draft(tx: &Transaction<'_>, who: &str) -> Result<Value> {
    let id = Uuid::new_v4().to_string();
    tx.execute(
        "UPDATE frontier_village_proposals SET status='cancelled'
        WHERE founder=$1 AND status='pending' AND expires_at<=clock_timestamp()",
        &[&who],
    )
    .await
    .map_err(busy)?;
    let r = tx.query_opt(
        "INSERT INTO frontier_village_proposals(id,founder,world_id,name,x,y,upgrade_village,target_level)
         SELECT $1,mayor,world_id,name,x,y,id,level+1 FROM frontier_villages WHERE mayor=$2 AND level<13
         ON CONFLICT DO NOTHING RETURNING upgrade_village,target_level",
        &[&id,&who],
    ).await.map_err(busy)?.ok_or_else(|| conflict("UPGRADE_UNAVAILABLE","仅未满级村庄的村长可发起升级，且不能有其他待处理提案"))?;
    let village: &str = r.get(0);
    let level: i32 = r.get(1);
    tx.execute(
        "INSERT INTO frontier_village_signatures(proposal,resident,approved)
         SELECT $1,resident,resident=$2 FROM (
             SELECT $2::text AS resident UNION
             SELECT o FROM frontier_villages v CROSS JOIN LATERAL frontier_expansion_owners(v) o WHERE v.id=$3
         ) s",
        &[&id,&who,&village],
    ).await.map_err(busy)?;
    Ok(json!({"id":id,"target_level":level,"size":60+20*level}))
}

async fn upgrade_commit(tx: &Transaction<'_>, who: &str, a: &Action) -> Result<Value> {
    const POPULATION: [i64; 12] = [4, 5, 6, 8, 10, 12, 15, 18, 22, 26, 32, 40];
    let id = parse::<Proposal>(a.args.clone())?.id.to_string();
    let r = tx.query_opt(
        "SELECT v.id,v.world_id,v.x,v.y,v.half+10,p.target_level FROM frontier_village_proposals p
         JOIN frontier_villages v ON v.id=p.upgrade_village
         WHERE p.id=$1 AND p.founder=$2 AND v.mayor=$2 AND p.target_level=v.level+1
           AND p.status='pending' AND p.expires_at>clock_timestamp() FOR UPDATE OF p,v",
        &[&id,&who],
    ).await.map_err(busy)?.ok_or_else(|| conflict("NO_PROPOSAL","没有可提交的升级提案"))?;
    let (v, w, x, y, half, target): (&str, &str, i32, i32, i32, i32) =
        (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4), r.get(5));
    if bill(tx, v).await?["paused"] == true {
        return Err(conflict("VILLAGE_IN_ARREARS", "村庄维护费逾期，请先补缴"));
    }
    let lo = (x - half, y - half);
    let hi = (x + half - 1, y + half - 1);
    if !((0..crate::WORLD_SIZE).contains(&lo.0)
        && (0..crate::WORLD_SIZE).contains(&lo.1)
        && (0..crate::WORLD_SIZE).contains(&hi.0)
        && (0..crate::WORLD_SIZE).contains(&hi.1))
        || super::TOWERS.iter().any(|&(_, _, x, y)| {
            world::protected(
                (x + CENTER).clamp(lo.0, hi.0),
                (y + CENTER).clamp(lo.1, hi.1),
            )
        })
    {
        return Err(conflict(
            "INVALID_SITE",
            "拟扩范围超出世界或触及传送塔保护区",
        ));
    }
    world::lock_area(tx, w, lo, hi).await?;
    let check = tx.query_one(
        "SELECT frontier_population(v,rental_ms()),
         EXISTS(SELECT FROM frontier_villages n WHERE n.id<>v.id AND n.world_id=v.world_id
            AND abs(n.x-v.x)<n.half+$3 AND abs(n.y-v.y)<n.half+$3),
         EXISTS(SELECT FROM frontier_expansion_owners(v) o WHERE NOT EXISTS(
             SELECT FROM frontier_village_signatures s WHERE s.proposal=$1 AND s.resident=o))
         OR EXISTS(SELECT FROM frontier_village_signatures s WHERE s.proposal=$1 AND s.resident<>v.mayor
             AND NOT EXISTS (SELECT FROM frontier_expansion_owners(v) o WHERE o=s.resident)),
         EXISTS(SELECT FROM frontier_village_signatures s JOIN players p ON p.id=s.resident
            LEFT JOIN frontier_village_members m ON m.resident=s.resident
            WHERE s.proposal=$1 AND (NOT s.approved OR p.suspended OR p.world_id<>v.world_id
                 OR (m.village IS NOT NULL AND m.village<>v.id)))
         FROM frontier_villages v WHERE v.id=$2",
         &[&id,&v,&half],
    ).await.map_err(busy)?;
    let required = POPULATION[(target - 2) as usize];
    if check.get::<_, bool>(1) {
        return Err(conflict("VILLAGE_OVERLAP", "拟扩村界与邻村重叠"));
    }
    if check.get::<_, bool>(2) {
        return Err(conflict(
            "CONSENT_CHANGED",
            "新纳入的产权有变化，请重新征询",
        ));
    }
    if check.get::<_, bool>(3) {
        return Err(conflict(
            "CONSENT_REQUIRED",
            "受影响屋主尚未同意或已属于其他村",
        ));
    }
    if check.get::<_, i64>(0) < required {
        return Err(conflict(
            "POPULATION_REQUIRED",
            &format!("当前村界内至少需要 {required} 位入住成员"),
        ));
    }
    let wood = 10 + 5 * target;
    let stone = (wood + 1) / 2;
    let key = a.key.to_string();
    super::home::spend(tx, who, &key, "wood", wood).await?;
    super::home::spend(tx, who, &key, "stone", stone).await?;
    if bill(tx, v).await?["paused"] == true {
        return Err(conflict("VILLAGE_IN_ARREARS", "村庄维护费逾期，请先补缴"));
    }
    tx.execute(
        "UPDATE frontier_villages SET level=$2 WHERE id=$1",
        &[&v, &target],
    )
    .await
    .map_err(busy)?;
    tx.execute(
        "INSERT INTO frontier_village_members(resident,village)
         SELECT s.resident,v.id FROM frontier_villages v
         JOIN frontier_village_signatures s ON s.proposal=$1 WHERE v.id=$2
         ON CONFLICT(resident) DO NOTHING",
        &[&id, &v],
    )
    .await
    .map_err(busy)?;
    tx.execute(
        "UPDATE frontier_village_proposals SET status='created' WHERE id=$1",
        &[&id],
    )
    .await
    .map_err(busy)?;
    Ok(json!({"id":v,"level":target,"size":2*half,"spent":{"wood":wood,"stone":stone}}))
}

pub(super) async fn apply(tx: &Transaction<'_>, who: &str, a: Action) -> Result<Value> {
    let r = tx
        .query_opt(
            "SELECT world_id,x,y,revision FROM players WHERE id=$1 AND inside IS NULL",
            &[&who],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NOT_JOINED", "请先进入世界"))?;
    if r.get::<_, i64>(3) != a.expected_version {
        return Err(conflict("VERSION_CONFLICT", "请重新观察角色状态"));
    }
    let mut out = match a.kind.as_str() {
        kind if kind.starts_with("village.meeting.") => {
            super::meeting::apply(tx, who, r.get(0), a).await?
        }
        "village.propose" => draft(tx, who, r.get(0), r.get(1), r.get(2), parse(a.args)?).await?,
        "village.vote" => {
            let v: Vote = parse(a.args)?;
            let id = v.id.to_string();
            if tx.query_opt(
                "SELECT p.id FROM frontier_village_proposals p JOIN frontier_village_signatures s ON s.proposal=p.id
                 WHERE p.id=$1 AND s.resident=$2 AND p.status='pending' AND p.expires_at>clock_timestamp() FOR UPDATE OF p",
                &[&id,&who],
            ).await.map_err(busy)?.is_none() {
                return Err(conflict("NO_PROPOSAL","没有可表决的提案"));
            }
            if v.approve {
                if tx
                    .query_one(
                        "SELECT coalesce(contribution,0)>0 FROM frontier_village_signatures
                     WHERE proposal=$1 AND resident=$2",
                        &[&id, &who],
                    )
                    .await
                    .map_err(busy)?
                    .get::<_, bool>(0)
                {
                    super::budget::require_human_for_deferred(tx, who).await?;
                }
                tx.execute("UPDATE frontier_village_signatures SET approved=true WHERE proposal=$1 AND resident=$2",
                    &[&id,&who]).await.map_err(busy)?;
            } else {
                tx.execute(
                    "UPDATE frontier_village_proposals SET status='rejected' WHERE id=$1",
                    &[&id],
                )
                .await
                .map_err(busy)?;
            }
            json!({"id":id,"approved":v.approve})
        }
        "village.cancel" => {
            let id = parse::<Proposal>(a.args)?.id.to_string();
            if tx.execute("UPDATE frontier_village_proposals SET status='cancelled' WHERE id=$1 AND founder=$2 AND status='pending'",
                &[&id,&who]).await.map_err(busy)?==0 {
                return Err(conflict("NO_PROPOSAL","没有可取消的提案"));
            }
            json!({"id":id,"cancelled":true})
        }
        "village.commit" => commit(tx, who, &a).await?,
        "village.upgrade.propose" => {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Empty {}
            let _: Empty = parse(a.args)?;
            upgrade_draft(tx, who).await?
        }
        "village.upgrade.commit" => upgrade_commit(tx, who, &a).await?,
        "village.travel.configure" | "village.travel.invite" => {
            super::village_travel::configure(tx, who, &a.kind, a.args).await?
        }
        "village.donate" => donate(tx, who, a.key, a.args).await?,
        "village.permit.request" => {
            super::permits::request(tx, who, r.get(0), r.get(1), r.get(2), a.args).await?
        }
        "village.permit.review" => super::permits::review(tx, who, a.args).await?,
        _ => return Err(invalid("未知建村操作")),
    };
    let revision: i64 = tx
        .query_one(
            "UPDATE players SET revision=revision+1 WHERE id=$1 RETURNING revision",
            &[&who],
        )
        .await
        .map_err(busy)?
        .get(0);
    out["revision"] = json!(revision);
    Ok(out)
}
