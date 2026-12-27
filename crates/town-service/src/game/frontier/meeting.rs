use super::{Action, Result, busy, conflict, invalid};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Motion {
    title: String,
    body: String,
    hours: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Vote {
    id: Uuid,
    approve: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cancel {
    id: Uuid,
}

pub(super) async fn apply(
    tx: &Transaction<'_>,
    who: &str,
    world: &str,
    a: Action,
) -> Result<Value> {
    // Serialize proposals, ballots and cancellations with village membership changes.
    let r=tx.query_opt("SELECT v.id,v.mayor FROM frontier_village_members m JOIN frontier_villages v ON v.id=m.village
        WHERE m.resident=$1 AND v.world_id=$2 FOR UPDATE OF v", &[&who,&world]).await.map_err(busy)?
        .ok_or_else(||conflict("NO_VILLAGE","只有本村村民可以参与议事"))?;
    let village: &str = r.get(0);
    let mayor: &str = r.get(1);
    match a.kind.as_str() {
        "village.meeting.propose" => {
            let m: Motion = serde_json::from_value(a.args)
                .map_err(|_| invalid("请提供提案标题、正文及表决时长"))?;
            let (title, body) = (m.title.trim(), m.body.trim());
            if !(1..=80).contains(&title.chars().count())
                || !(1..=1200).contains(&body.chars().count())
                || !(1..=168).contains(&m.hours)
                || title.contains('\0')
                || body.contains('\0')
            {
                return Err(invalid(
                    "标题和正文须为 1～80 字和 1～1200 字，表决时长为 1～168 小时",
                ));
            }
            let level: i32 = tx
                .query_opt(
                    "SELECT level-(ready_at>statement_timestamp())::int
                FROM frontier_village_facilities WHERE village=$1 AND kind='meeting'",
                    &[&village],
                )
                .await
                .map_err(busy)?
                .map_or(0, |r| r.get(0));
            if level < 2 {
                return Err(conflict("FACILITY_UNAVAILABLE", "会议室须完成二级升级"));
            }
            let capacity: i64 = if level == 2 { 1 } else { 3 };
            let active: i64 = tx
                .query_one(
                    "SELECT count(*) FROM frontier_village_motions WHERE village=$1
              AND cancelled_at IS NULL AND closes_at>statement_timestamp()",
                    &[&village],
                )
                .await
                .map_err(busy)?
                .get(0);
            if active >= capacity {
                return Err(conflict("MEETING_FULL", "进行中的表决已达会议室容量"));
            }
            let id = a.key.to_string();
            let deadline:Value=tx.query_one("INSERT INTO frontier_village_motions(id,village,author,title,body,created_at,closes_at)
                VALUES($1,$2,$3,$4,$5,statement_timestamp(),statement_timestamp()+make_interval(hours=>$6))
                RETURNING to_jsonb(closes_at)", &[&id,&village,&who,&title,&body,&m.hours]).await.map_err(busy)?.get(0);
            let electorate = tx
                .execute(
                    "INSERT INTO frontier_village_ballots(motion,resident)
                SELECT $1,p.id FROM frontier_village_members m JOIN players p ON p.id=m.resident
                WHERE m.village=$2 AND world_id=$3 AND NOT p.suspended",
                    &[&id, &village, &world],
                )
                .await
                .map_err(busy)?;
            Ok(json!({"id":id,"closes_at":deadline,"electorate":electorate}))
        }
        "village.meeting.vote" => {
            let v: Vote = serde_json::from_value(a.args)
                .map_err(|_| invalid("请提供提案编号和赞成或反对"))?;
            let id = v.id.to_string();
            let r=tx.query_opt("SELECT b.approve FROM frontier_village_ballots b JOIN frontier_village_motions m ON m.id=b.motion
                WHERE m.id=$1 AND m.village=$2 AND b.resident=$3", &[&id,&village,&who]).await.map_err(busy)?
                .ok_or_else(||conflict("BALLOT_UNAVAILABLE","未取得该提案的表决资格"))?;
            if r.get::<_, Option<bool>>(0).is_some() {
                return Err(conflict("ALREADY_VOTED", "每位居民每项提案只能投一票"));
            }
            if tx.execute("UPDATE frontier_village_ballots b SET approve=$4 FROM frontier_village_motions m
                WHERE b.motion=m.id AND m.id=$1 AND m.village=$2 AND b.resident=$3 AND b.approve IS NULL
                AND m.cancelled_at IS NULL AND m.closes_at>statement_timestamp()", &[&id,&village,&who,&v.approve]).await.map_err(busy)?!=1 {
                return Err(closed());
            }
            Ok(json!({"id":id,"approve":v.approve}))
        }
        "village.meeting.cancel" => {
            let c: Cancel =
                serde_json::from_value(a.args).map_err(|_| invalid("请提供提案编号"))?;
            let id = c.id.to_string();
            if tx.execute("UPDATE frontier_village_motions SET cancelled_at=statement_timestamp()
                WHERE id=$1 AND village=$2 AND (author=$3 OR $3=$4) AND cancelled_at IS NULL
                AND closes_at>statement_timestamp() AND NOT EXISTS(SELECT FROM frontier_village_ballots
                WHERE motion=$1 AND approve IS NOT NULL)", &[&id,&village,&who,&mayor]).await.map_err(busy)?!=1 {
                return Err(conflict("CANNOT_CANCEL","仅提案人或村长可取消尚无人投票的进行中提案"));
            }
            Ok(json!({"id":id,"cancelled":true}))
        }
        _ => Err(invalid("未知议事操作")),
    }
}

fn closed() -> super::ApiError {
    conflict("MOTION_CLOSED", "表决已结束或取消")
}
