use super::{Action, Game, Reply, Result, busy, conflict, invalid, market, world};
use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use deadpool_postgres::Transaction;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

const MAX_STEPS: usize = 20;

#[derive(Clone)]
pub(super) struct Step {
    pub(super) recipe: String,
    pub(super) profession: String,
    pub(super) level: i32,
    pub(super) runs: i32,
    pub(super) base_duration_ms: i64,
    pub(super) duration_ms: i64,
}

pub(super) struct Expanded {
    pub(super) output: String,
    pub(super) shelf_hours: Option<i32>,
    pub(super) output_cook_level: Option<i32>,
    pub(super) raw: BTreeMap<String, i32>,
    pub(super) intermediates: BTreeMap<String, i32>,
    pub(super) steps: Vec<Step>,
    pub(super) duration_ms: i64,
    pub(super) base_duration_ms: i64,
    pub(super) freshness_guard_ms: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    venue_id: String,
    plan_id: String,
    runs: i32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Claim {
    venue_id: String,
    job_id: Uuid,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanStep {
    recipe: String,
    depends: Vec<String>,
}

struct RecipeStep {
    recipe: String,
    ingredients: Vec<Ingredient>,
    minutes: i32,
    shelf_hours: Option<i32>,
    profession: String,
}

#[derive(Deserialize)]
struct Ingredient {
    item: String,
    quantity: i32,
}

pub(super) async fn read(State(g): State<Game>, h: HeaderMap) -> Reply {
    let p = g.player(&h).await?;
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    super::lock_profile(&tx, &p.id).await?;
    super::work::finish(&tx, &p.id).await?;
    let resident = tx
        .query_opt(
            "SELECT world_id,x,y,revision FROM players WHERE id=$1 AND inside IS NULL",
            &[&p.id],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NOT_JOINED", "请先进入世界"))?;
    let venue = match world::tower(resident.get(1), resident.get(2)) {
        Some(tower) => Some(tower.to_string()),
        None => {
            super::village_market::nearby(&tx, resident.get(0), resident.get(1), resident.get(2))
                .await?
        }
    };
    let data: Value = tx.query_one(
        "SELECT jsonb_build_object(
           'plans',coalesce((SELECT jsonb_agg(jsonb_build_object('id',id,'title',title,'steps',steps) ORDER BY id)
                            FROM frontier_production_plans),'[]'::jsonb),
           'jobs',coalesce((SELECT jsonb_agg(to_jsonb(j) ORDER BY j.finishes_at DESC,j.id) FROM (
             SELECT id,venue_id,plan_id,output_item,quantity,duration_ms,finishes_at,expires_at,
                    CASE WHEN settled THEN 'ready' ELSE 'running' END AS status,claimed_at
             FROM frontier_production_jobs WHERE owner=$1 AND claimed_at IS NULL
               AND (expires_at IS NULL OR expires_at>statement_timestamp())
             ORDER BY settled,finishes_at DESC,id LIMIT 64) j),'[]'::jsonb))",
        &[&p.id]).await.map_err(busy)?.get(0);
    tx.commit().await.map_err(busy)?;
    let mut data = data;
    data["venue_id"] = json!(venue);
    data["revision"] = json!(resident.get::<_, i64>(3));
    Ok(Json(data))
}

pub(super) async fn preview(
    State(g): State<Game>,
    h: HeaderMap,
    Path((plan_id, runs)): Path<(String, i32)>,
) -> Reply {
    if !(1..=20).contains(&runs) {
        return Err(invalid("批次数须为 1 至 20"));
    }
    let p = g.player(&h).await?;
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    super::lock_profile(&tx, &p.id).await?;
    super::work::finish(&tx, &p.id).await?;
    let expanded = expand(&tx, &p.id, &plan_id, runs).await?;
    let raw: Vec<_> = expanded
        .raw
        .iter()
        .map(|(item, quantity)| json!({"item":item,"quantity":quantity}))
        .collect();
    let steps: Vec<_> = expanded
        .steps
        .iter()
        .map(|step| {
            json!({
                "recipe":step.recipe,"profession":step.profession,
                "level":step.level,"runs":step.runs,"base_duration_ms":step.base_duration_ms,
                "duration_ms":step.duration_ms
            })
        })
        .collect();
    let intermediates: Vec<_> = expanded
        .intermediates
        .iter()
        .map(|(item, quantity)| json!({"item":item,"quantity":quantity}))
        .collect();
    tx.commit().await.map_err(busy)?;
    Ok(Json(json!({
        "plan_id":plan_id,"runs":runs,"output_item":expanded.output,
        "output_quantity":runs,"raw_materials":raw,"available_intermediates":intermediates,"steps":steps,
        "duration_ms":expanded.duration_ms,"base_duration_ms":expanded.base_duration_ms,
        "shelf_hours":expanded.shelf_hours,"output_cook_level":expanded.output_cook_level
    })))
}

pub(super) async fn apply(tx: &Transaction<'_>, who: &str, action: Action) -> Result<Value> {
    let player = tx
        .query_opt(
            "SELECT world_id,x,y,revision FROM players WHERE id=$1 AND inside IS NULL",
            &[&who],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| conflict("NOT_JOINED", "请先进入世界"))?;
    if player.get::<_, i64>(3) != action.expected_version {
        return Err(conflict("VERSION_CONFLICT", "请重新读取居民状态"));
    }
    let world_id: &str = player.get(0);
    let x: i32 = player.get(1);
    let y: i32 = player.get(2);
    let key = action.key.to_string();
    let result = match action.kind.as_str() {
        "production.start" => {
            let start: Start = serde_json::from_value(action.args)
                .map_err(|_| invalid("请指定工作台、计划和批次数"))?;
            if !(1..=20).contains(&start.runs) {
                return Err(invalid("批次数须为 1 至 20"));
            }
            market::require_order_venue(tx, world_id, x, y, true, &start.venue_id).await?;
            super::processing::require_idle(tx, who).await?;
            if tx.query_one(
                "SELECT count(*)>=64 FROM frontier_production_jobs WHERE owner=$1 AND claimed_at IS NULL
                 AND (expires_at IS NULL OR expires_at>statement_timestamp())",
                &[&who]).await.map_err(busy)?.get::<_, bool>(0) {
                return Err(conflict("PRODUCTION_FULL","请先领取已完成的计划成品"));
            }
            let expanded = expand(tx, who, &start.plan_id, start.runs).await?;
            for (item, quantity) in &expanded.raw {
                spend_material(tx, who, &key, item, *quantity, expanded.freshness_guard_ms).await?;
            }
            let output = expanded.output.clone();
            let output_cook_level = expanded.output_cook_level;
            let id = key.clone();
            let snapshot = json!({
                "steps": expanded.steps.iter().map(|s| json!({
                    "recipe":s.recipe,"profession":s.profession,"level":s.level,
                    "base_duration_ms":s.base_duration_ms,"duration_ms":s.duration_ms,"runs":s.runs
                })).collect::<Vec<_>>()
            });
            tx.execute(
                "INSERT INTO frontier_production_jobs(id,owner,world_id,venue_id,plan_id,output_item,
                 quantity,snapshot,duration_ms,finishes_at,expires_at,output_cook_level)
                 VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,
                   statement_timestamp()+$9::bigint*interval '1 millisecond',
                   statement_timestamp()+$9::bigint*interval '1 millisecond'
                     + CASE WHEN $10::int IS NULL THEN NULL ELSE make_interval(hours=>$10::int) END,$11)",
                &[&id,&who,&world_id,&start.venue_id,&start.plan_id,&output,&start.runs,
                  &snapshot,&expanded.duration_ms,&expanded.shelf_hours,&output_cook_level]).await.map_err(busy)?;
            json!({"id":id,"plan_id":start.plan_id,"output_item":output,"quantity":start.runs,
                   "duration_ms":expanded.duration_ms,"output_cook_level":output_cook_level,"snapshot":snapshot})
        }
        "production.claim" => {
            let claim: Claim = serde_json::from_value(action.args)
                .map_err(|_| invalid("请指定原工作台和计划编号"))?;
            market::require_order_venue(tx, world_id, x, y, true, &claim.venue_id).await?;
            let job_id = claim.job_id.to_string();
            let row = tx.query_opt(
                "UPDATE frontier_production_jobs SET claimed_at=statement_timestamp()
                 WHERE id=$1 AND owner=$2 AND world_id=$3 AND venue_id=$4 AND settled
                   AND claimed_at IS NULL AND (expires_at IS NULL OR expires_at>statement_timestamp())
                 RETURNING output_item,quantity,output_cook_level",
                &[&job_id,&who,&world_id,&claim.venue_id]).await.map_err(busy)?
                .ok_or_else(|| conflict("PRODUCTION_UNAVAILABLE","原工作台没有可领取的计划成品"))?;
            let output: &str = row.get(0);
            let quantity: i32 = row.get(1);
            let output_cook_level: Option<i32> = row.get(2);
            let batch = Uuid::new_v4().to_string();
            if tx.execute(
                "INSERT INTO inventory_batches(id,owner,item,quantity,created_at,expires_at,source_key,cook_level)
                 SELECT $1,owner,output_item,quantity,finishes_at,expires_at,id,output_cook_level
                 FROM frontier_production_jobs WHERE id=$2 AND owner=$3
                   AND (SELECT count(*) FROM inventory_batches WHERE owner=$3
                     AND (expires_at IS NULL OR expires_at>statement_timestamp()))<frontier_inventory_limit($3)",
                &[&batch,&job_id,&who]).await.map_err(busy)? != 1 {
                return Err(conflict("PRODUCTION_CLAIM_BLOCKED","背包已满或计划成品已过期"));
            }
            tx.execute(
                "INSERT INTO material_log(owner,operation,batch,item,delta) VALUES($1,$2,$3,$4,$5)",
                &[&who, &key, &batch, &output, &quantity],
            )
            .await
            .map_err(busy)?;
            json!({"id":job_id,"batch_id":batch,"item":output,"quantity":quantity,
                "cook_level":output_cook_level})
        }
        _ => return Err(invalid("未知生产计划操作")),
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

pub(super) async fn expand(
    tx: &Transaction<'_>,
    who: &str,
    plan_id: &str,
    runs: i32,
) -> Result<Expanded> {
    let plan = tx
        .query_opt(
            "SELECT steps FROM frontier_production_plans WHERE id=$1",
            &[&plan_id],
        )
        .await
        .map_err(busy)?
        .ok_or_else(|| invalid("未知制造计划"))?;
    let definitions: Vec<PlanStep> =
        serde_json::from_value(plan.get(0)).map_err(|_| invalid("制造计划数据无效"))?;
    if definitions.len() < 2 || definitions.len() > MAX_STEPS {
        return Err(invalid("制造计划须包含 2 至 20 道工序"));
    }

    let mut done = BTreeSet::new();
    let mut recipes = Vec::with_capacity(definitions.len());
    for definition in &definitions {
        if definition.recipe.is_empty()
            || done.contains(&definition.recipe)
            || definition
                .depends
                .iter()
                .any(|dependency| !done.contains(dependency))
            || definition.depends.iter().collect::<BTreeSet<_>>().len() != definition.depends.len()
        {
            return Err(invalid("制造计划步骤重复或依赖尚未完成的工序"));
        }
        let row = tx
            .query_opt(
                "SELECT ingredients,minutes,shelf_hours,profession
                 FROM frontier_processing_recipes WHERE item=$1",
                &[&definition.recipe],
            )
            .await
            .map_err(busy)?
            .ok_or_else(|| invalid("制造计划引用了不存在的配方"))?;
        let ingredients: Vec<Ingredient> =
            serde_json::from_value(row.get(0)).map_err(|_| invalid("配方材料数据无效"))?;
        if ingredients.is_empty()
            || ingredients.len() > 4
            || ingredients
                .iter()
                .any(|ingredient| ingredient.item.is_empty() || ingredient.quantity <= 0)
        {
            return Err(invalid("配方材料数据无效"));
        }
        let expected_dependencies: BTreeSet<&str> = recipes
            .iter()
            .filter(|step: &&RecipeStep| {
                ingredients
                    .iter()
                    .any(|ingredient| step.recipe == ingredient.item)
            })
            .map(|step| step.recipe.as_str())
            .collect();
        let declared_dependencies: BTreeSet<&str> =
            definition.depends.iter().map(String::as_str).collect();
        if expected_dependencies != declared_dependencies {
            return Err(invalid("制造计划依赖必须与实际中间品投入完全一致"));
        }
        recipes.push(RecipeStep {
            recipe: definition.recipe.clone(),
            ingredients,
            minutes: row.get(1),
            shelf_hours: row.get(2),
            profession: row.get(3),
        });
        done.insert(definition.recipe.clone());
    }

    let output = recipes
        .last()
        .map(|recipe| recipe.recipe.clone())
        .ok_or_else(|| invalid("制造计划没有最终步骤"))?;
    let shelf_hours = recipes.last().and_then(|recipe| recipe.shelf_hours);

    // A no-inventory upper bound protects intermediate batches from expiring
    // before their serialized downstream step begins.
    let mut maximum_needs = BTreeMap::from([(output.clone(), runs)]);
    let mut ignored_raw = BTreeMap::new();
    let mut reachable = BTreeSet::new();
    let mut freshness_guard_ms = 0i64;
    for index in (0..recipes.len()).rev() {
        let recipe = &recipes[index];
        let count = maximum_needs.remove(&recipe.recipe).unwrap_or_default();
        if count == 0 {
            continue;
        }
        reachable.insert(recipe.recipe.as_str());
        freshness_guard_ms = freshness_guard_ms
            .checked_add(i64::from(recipe.minutes) * 60_000 * i64::from(count))
            .ok_or_else(|| invalid("计划时长超限"))?;
        for ingredient in &recipe.ingredients {
            add_input(
                &ingredient.item,
                ingredient
                    .quantity
                    .checked_mul(count)
                    .ok_or_else(|| invalid("材料数量超限"))?,
                &recipes[..index],
                &mut maximum_needs,
                &mut ignored_raw,
            )?;
        }
    }
    if reachable.len() != recipes.len() {
        return Err(invalid("制造计划包含未连接到最终成品的工序"));
    }

    let mut stored = BTreeMap::<String, i32>::new();
    for (index, recipe) in recipes.iter().enumerate().take(recipes.len() - 1) {
        if !definitions
            .iter()
            .skip(index + 1)
            .any(|step| step.depends.contains(&recipe.recipe))
        {
            continue;
        }
        let quantity: i64 = tx
            .query_one(
                "SELECT coalesce(sum(quantity),0)::bigint FROM inventory_batches
                 WHERE owner=$1 AND item=$2 AND
                   (expires_at IS NULL OR expires_at>
                     statement_timestamp()+$3::bigint*interval '1 millisecond')",
                &[&who, &recipe.recipe, &freshness_guard_ms],
            )
            .await
            .map_err(busy)?
            .get(0);
        stored.insert(
            recipe.recipe.clone(),
            i32::try_from(quantity).unwrap_or(i32::MAX),
        );
    }

    let mut needs = BTreeMap::from([(output.clone(), runs)]);
    let mut raw = BTreeMap::<String, i32>::new();
    let mut intermediates = BTreeMap::<String, i32>::new();
    let mut steps = Vec::with_capacity(recipes.len());
    let mut duration_ms = 0i64;
    let mut base_duration_ms = 0i64;
    for index in (0..recipes.len()).rev() {
        let recipe = &recipes[index];
        let requested = needs.remove(&recipe.recipe).unwrap_or_default();
        if requested == 0 {
            continue;
        }
        let from_pack = requested.min(stored.get(&recipe.recipe).copied().unwrap_or_default());
        if from_pack > 0 {
            add_total(&mut raw, &recipe.recipe, from_pack)?;
            add_total(&mut intermediates, &recipe.recipe, from_pack)?;
            let balance = stored.get(&recipe.recipe).copied().unwrap_or_default() - from_pack;
            stored.insert(recipe.recipe.clone(), balance);
        }
        let craft_runs = requested - from_pack;
        if craft_runs == 0 {
            continue;
        }
        for ingredient in &recipe.ingredients {
            add_input(
                &ingredient.item,
                ingredient
                    .quantity
                    .checked_mul(craft_runs)
                    .ok_or_else(|| invalid("材料数量超限"))?,
                &recipes[..index],
                &mut needs,
                &mut raw,
            )?;
        }
        let level: i32 = tx
            .query_one(
                "SELECT coalesce((SELECT gather_level(worked_ms) FROM gathering_skills
                 WHERE owner=$1 AND profession=$2),0)",
                &[&who, &recipe.profession],
            )
            .await
            .map_err(busy)?
            .get(0);
        let reduction = if recipe.profession == "cooking" {
            0
        } else {
            4 * level.min(5)
        };
        let base_step_ms = i64::from(recipe.minutes) * 60_000 * i64::from(craft_runs);
        let step_ms = base_step_ms * i64::from(100 - reduction) / 100;
        duration_ms = duration_ms
            .checked_add(step_ms)
            .ok_or_else(|| invalid("计划时长超限"))?;
        base_duration_ms = base_duration_ms
            .checked_add(base_step_ms)
            .ok_or_else(|| invalid("计划时长超限"))?;
        steps.push(Step {
            recipe: recipe.recipe.clone(),
            profession: recipe.profession.clone(),
            level,
            runs: craft_runs,
            base_duration_ms: base_step_ms,
            duration_ms: step_ms,
        });
    }
    if !needs.is_empty() {
        return Err(invalid("制造计划存在未连接到最终成品的步骤"));
    }
    steps.reverse();
    let output_cook_level = steps
        .last()
        .filter(|step| step.profession == "cooking")
        .map(|step| step.level);
    Ok(Expanded {
        output,
        shelf_hours,
        output_cook_level,
        raw,
        intermediates,
        steps,
        duration_ms,
        base_duration_ms,
        freshness_guard_ms,
    })
}

fn add_input(
    item: &str,
    amount: i32,
    preceding: &[RecipeStep],
    needs: &mut BTreeMap<String, i32>,
    raw: &mut BTreeMap<String, i32>,
) -> Result<()> {
    if amount <= 0 {
        return Err(invalid("配方投入数量无效"));
    }
    if preceding.iter().any(|step| step.recipe == item) {
        add_total(needs, item, amount)
    } else {
        add_total(raw, item, amount)
    }
}

fn add_total(totals: &mut BTreeMap<String, i32>, item: &str, amount: i32) -> Result<()> {
    let total = totals.entry(item.to_owned()).or_default();
    *total = total
        .checked_add(amount)
        .ok_or_else(|| invalid("材料数量超限"))?;
    Ok(())
}

async fn spend_material(
    tx: &Transaction<'_>,
    who: &str,
    key: &str,
    item: &str,
    mut remaining: i32,
    freshness_guard_ms: i64,
) -> Result<()> {
    let batches = tx
        .query(
            "SELECT id,quantity FROM inventory_batches WHERE owner=$1 AND item=$2
             AND (expires_at IS NULL OR expires_at>
               statement_timestamp()+$3::bigint*interval '1 millisecond')
             ORDER BY expires_at,created_at,id FOR UPDATE",
            &[&who, &item, &freshness_guard_ms],
        )
        .await
        .map_err(busy)?;
    for batch in batches {
        let batch_id: String = batch.get(0);
        let quantity: i32 = batch.get(1);
        let used = quantity.min(remaining);
        if used == quantity {
            tx.execute("DELETE FROM inventory_batches WHERE id=$1", &[&batch_id])
                .await
                .map_err(busy)?;
        } else {
            tx.execute(
                "UPDATE inventory_batches SET quantity=quantity-$2 WHERE id=$1",
                &[&batch_id, &used],
            )
            .await
            .map_err(busy)?;
        }
        tx.execute(
            "INSERT INTO material_log(owner,operation,batch,item,delta) VALUES($1,$2,$3,$4,$5)",
            &[&who, &key, &batch_id, &item, &(-used)],
        )
        .await
        .map_err(busy)?;
        remaining -= used;
        if remaining == 0 {
            return Ok(());
        }
    }
    Err(conflict(
        "MATERIALS_REQUIRED",
        &format!("计划原料不足：还缺 {remaining} 份{item}"),
    ))
}

pub(super) async fn finish(tx: &Transaction<'_>, who: &str) -> Result<()> {
    if let Some(row) = tx
        .query_opt(
            "UPDATE frontier_production_jobs SET settled=true
         WHERE owner=$1 AND NOT settled AND finishes_at<=statement_timestamp()
         RETURNING snapshot",
            &[&who],
        )
        .await
        .map_err(busy)?
    {
        let snapshot: Value = row.get(0);
        if let Some(steps) = snapshot.get("steps").and_then(Value::as_array) {
            let mut totals = BTreeMap::<String, i64>::new();
            for step in steps {
                if let (Some(profession), Some(duration)) =
                    (step["profession"].as_str(), step["duration_ms"].as_i64())
                {
                    *totals.entry(profession.to_owned()).or_default() += duration;
                }
            }
            for (profession, duration) in totals {
                tx.execute(
                    "INSERT INTO gathering_skills(owner,profession,worked_ms) VALUES($1,$2,$3)
                     ON CONFLICT(owner,profession) DO UPDATE
                       SET worked_ms=gathering_skills.worked_ms+excluded.worked_ms",
                    &[&who, &profession, &duration],
                )
                .await
                .map_err(busy)?;
            }
        }
    }
    Ok(())
}
