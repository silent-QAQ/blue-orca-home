use super::{
    Action, CENTER, Result, busy, conflict, invalid, village, village_market,
    work::{Actor, coord},
    world,
};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Site {
    kind: String,
    x: Option<i32>,
    y: Option<i32>,
}

pub(super) async fn details(tx: &Transaction<'_>, id: &str) -> Result<Value> {
    Ok(tx.query_one("SELECT jsonb_build_object('buildings',coalesce((SELECT jsonb_agg(
        jsonb_build_object('kind',kind,'x',x-$2,'y',y-$2,'size',size,'target_level',level,
           'level',level-(ready_at>statement_timestamp())::int,'ready_at',ready_at) ORDER BY kind)
        FROM frontier_village_facilities WHERE village=$1),'[]'::jsonb),
        'announcements',coalesce((SELECT jsonb_agg(to_jsonb(a) ORDER BY a.created_at DESC,a.id) FROM (
        SELECT id,author,title,body,created_at FROM frontier_village_announcements WHERE village=$1
        ORDER BY created_at DESC,id LIMIT 20) a),'[]'::jsonb))", &[&id,&CENTER]).await.map_err(busy)?.get(0))
}

pub(super) async fn apply(tx: &Transaction<'_>, p: &Actor<'_>, a: Action) -> Result<Value> {
    let v = tx
        .query_opt(
            "SELECT v.id,v.mayor,v.x-v.half,v.y-v.half,v.x+v.half-1,v.y+v.half-1
        FROM frontier_village_members m JOIN frontier_villages v ON v.id=m.village
        WHERE m.resident=$1 AND v.world_id=$2 FOR UPDATE OF v",
            &[&p.id, &p.world],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NO_VILLAGE", "请先加入本世界的村庄"))?;
    let id: &str = v.get(0);
    if v.get::<_, &str>(1) != p.id {
        return Err(conflict("NO_PERMISSION", "此操作仅限村长"));
    }
    if a.kind == "village.facility.announce" {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Notice {
            title: String,
            body: String,
        }
        let notice: Notice =
            serde_json::from_value(a.args).map_err(|_| invalid("请提供公告标题与正文"))?;
        let (title, body) = (notice.title.trim(), notice.body.trim());
        if !(1..=80).contains(&title.chars().count()) || !(1..=1200).contains(&body.chars().count())
        {
            return Err(invalid("公告标题最多 80 字，正文最多 1200 字，均不能为空"));
        }
        let key = a.key.to_string();
        if tx
            .execute(
                "INSERT INTO frontier_village_announcements(village,id,author,title,body)
            SELECT $1,$2,$3,$4,$5 WHERE EXISTS(SELECT FROM frontier_village_facilities
            WHERE village=$1 AND kind='meeting' AND opened_at<=clock_timestamp())",
                &[&id, &key, &p.id, &title, &body],
            )
            .await
            .map_err(busy)?
            == 0
        {
            return Err(conflict("FACILITY_UNAVAILABLE", "会议室须先完工"));
        }
        return Ok(json!({"id":key}));
    }
    let site: Site = serde_json::from_value(a.args).map_err(|_| invalid("设施参数无效"))?;
    let size = match site.kind.as_str() {
        "plaza" => 8,
        "meeting" | "granary" => 6,
        _ => return Err(invalid("未知设施类型")),
    };
    if village::bill(tx, id).await?["paused"] == true {
        return Err(conflict("VILLAGE_IN_ARREARS", "请先补缴村庄维护费"));
    }
    let prior = tx
        .query_opt(
            "SELECT x,y,level,ready_at<=clock_timestamp() FROM frontier_village_facilities
        WHERE village=$1 AND kind=$2",
            &[&id, &site.kind],
        )
        .await
        .map_err(busy)?;
    let (x, y, level) = match (a.kind.as_str(), prior, site.x, site.y) {
        ("village.facility.build", None, Some(x), Some(y)) => (coord(x)?, coord(y)?, 1),
        ("village.facility.build", Some(_), _, _) => {
            return Err(conflict("ALREADY_BUILT", "本村已有该设施"));
        }
        ("village.facility.upgrade", Some(r), None, None)
            if r.get::<_, bool>(3) && r.get::<_, i32>(2) < 3 =>
        {
            (r.get(0), r.get(1), r.get::<_, i32>(2) + 1)
        }
        ("village.facility.upgrade", _, None, None) => {
            return Err(conflict(
                "UPGRADE_UNAVAILABLE",
                "设施尚未建造、正在施工或已达到最高等级",
            ));
        }
        _ => return Err(invalid("建造须指定左上角坐标，升级只须指定设施类型")),
    };
    let (ex, ey) = (x + size - 1, y + size - 1);
    if (p.x - p.x.clamp(x, ex)).abs() + (p.y - p.y.clamp(y, ey)).abs() > 1 {
        return Err(conflict("NOT_AT_SITE", "请到设施现场"));
    }
    if level == 1 {
        if x < v.get::<_, i32>(2)
            || y < v.get::<_, i32>(3)
            || ex > v.get::<_, i32>(4)
            || ey > v.get::<_, i32>(5)
        {
            return Err(conflict("VILLAGE_BOUNDARY", "公共设施必须完整位于村内"));
        }
        validate_site(tx, p, (x, y), (ex, ey)).await?;
    }
    village_market::spend_materials(tx, id, p.id, &a.key.to_string(), level).await?;
    let hours = 2 * level;
    tx.execute("INSERT INTO frontier_village_facilities(village,world_id,kind,x,y,level,ready_at,opened_at)
        SELECT $1,$2,$3,$4,$5,$6,t.finish,t.finish FROM (SELECT clock_timestamp()+make_interval(hours=>$7) AS finish) t
        ON CONFLICT(village,kind) DO UPDATE SET level=excluded.level,ready_at=excluded.ready_at",
        &[&id,&p.world,&site.kind,&x,&y,&level,&hours]).await.map_err(busy)?;
    details(tx, id).await
}

pub(super) async fn validate_site(
    tx: &Transaction<'_>,
    p: &Actor<'_>,
    start: (i32, i32),
    end: (i32, i32),
) -> Result<()> {
    let (x, y) = start;
    let (ex, ey) = end;
    let lo = ((x - 1).max(0), (y - 1).max(0));
    let hi = (
        (ex + 1).min(crate::WORLD_SIZE - 1),
        (ey + 1).min(crate::WORLD_SIZE - 1),
    );
    world::lock_area(tx, &p.world, lo, hi).await?;
    if tx
        .query_one(
            "SELECT EXISTS(SELECT FROM frontier_homes WHERE world_id=$1
         AND door_x BETWEEN $2 AND $3 AND door_y+1 BETWEEN $4 AND $5)",
            &[&p.world, &x, &ex, &y, &ey],
        )
        .await
        .map_err(busy)?
        .get::<_, bool>(0)
    {
        return Err(conflict("SITE_OCCUPIED", "不能占用住宅出口"));
    }
    let overlays = world::overlays(tx, &p.world, lo, hi).await?;
    let mut access = false;
    for px in lo.0..=hi.0 {
        for py in lo.1..=hi.1 {
            let o = overlays.iter().find(|o| o.x == px && o.y == py);
            let c = world::cell(p.seed, px, py, o);
            if (x..=ex).contains(&px) && (y..=ey).contains(&py) {
                if world::protected(px, py)
                    || c.blocked
                    || !matches!(c.tile, 0..=2 | 6)
                    || o.is_some_and(|v| {
                        v.dwelling.is_some()
                            || v.working
                            || v.farm.is_some()
                            || v.project.is_some()
                            || v.market.is_some()
                            || v.facility.is_some()
                            || v.entry
                    })
                {
                    return Err(conflict(
                        "SITE_OCCUPIED",
                        "公共设施须避开道路、水域、住宅、农田和未清理的资源",
                    ));
                }
            } else if ((x..=ex).contains(&px) || (y..=ey).contains(&py)) && !c.blocked {
                access = true;
            }
        }
    }
    if !access {
        return Err(conflict("NO_APPROACH", "公共设施需保留可通行的入口"));
    }
    Ok(())
}
