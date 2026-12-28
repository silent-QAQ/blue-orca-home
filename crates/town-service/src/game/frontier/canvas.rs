use super::{Action, Game, Reply, Result, busy, conflict, invalid, lock_profile};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::HeaderMap,
};
use deadpool_postgres::Transaction;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const LAYERS: [(&str, i32); 7] = [
    ("exterior", 1),
    ("f1", 1),
    ("f2", 3),
    ("b1", 5),
    ("f3", 7),
    ("f4", 9),
    ("roof", 11),
];
fn scale(layer: &str) -> i32 {
    if layer == "exterior" { 1 } else { 2 }
}
fn size(layer: &str, level: i32) -> i32 {
    (4 + level * 2) * scale(layer)
}
pub(super) fn describe(state: &mut Value) {
    if let Some(level) = state["home"]["level"].as_i64() {
        let inherited = state["home"]["legacy_f3"] == true;
        state["home"]["layers"] = json!(
            LAYERS
                .iter()
                .filter(|(name, min)| i64::from(*min) <= level || inherited && *name == "f3")
                .map(|(name, _)| name)
                .collect::<Vec<_>>()
        );
        if let Some(actions) = state["allowed_actions"].as_array_mut() {
            actions.extend([json!("home.save"), json!("home.restore")]);
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Cell {
    x: i32,
    y: i32,
    rgba: u32,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    layer: String,
    cells: Vec<Cell>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Restore {
    layer: String,
    sequence: i64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct History {
    sequence: Option<i64>,
    before: Option<i64>,
}

struct Layout {
    level: i32,
    x: i32,
    y: i32,
}
struct Snapshot {
    sequence: i64,
    layout: Layout,
    cells: Vec<Cell>,
}
impl Layout {
    fn version(&self, sequence: i64) -> i64 {
        sequence * 32 + i64::from(self.level)
    }
    fn shift(&self, from: &Layout, layer: &str) -> (i32, i32) {
        (
            (self.x - from.x) * scale(layer),
            (self.y - from.y) * scale(layer),
        )
    }
}
async fn layout(tx: &Transaction<'_>, owner: &str, layer: &str) -> Result<Layout> {
    let min = LAYERS
        .iter()
        .find(|(name, _)| *name == layer)
        .ok_or_else(|| invalid("未知画布层"))?
        .1;
    let row = tx.query_opt("SELECT level,
      coalesce((SELECT sum(expand_left)::int FROM home_projects WHERE owner=$1 AND completed_ms IS NOT NULL),0),
      coalesce((SELECT sum(expand_up)::int FROM home_projects WHERE owner=$1 AND completed_ms IS NOT NULL),0),
      level=6 AND EXISTS(SELECT FROM home_canvas_revisions WHERE owner=$1 AND layer='f3')
      FROM frontier_homes WHERE owner=$1", &[&owner]).await.map_err(busy)?.ok_or_else(||conflict("NO_HOME","尚未建房"))?;
    let result = Layout {
        level: row.get(0),
        x: row.get(1),
        y: row.get(2),
    };
    if result.level < min && !(layer == "f3" && row.get::<_, bool>(3)) {
        return Err(conflict("LAYER_LOCKED", "住宅等级不足"));
    }
    Ok(result)
}
async fn snapshot(
    tx: &Transaction<'_>,
    owner: &str,
    layer: &str,
    sequence: Option<i64>,
) -> Result<Option<Snapshot>> {
    let row=tx.query_opt("SELECT sequence,level,origin_x,origin_y,cells FROM home_canvas_revisions
        WHERE owner=$1 AND layer=$2 AND ($3::bigint IS NULL OR sequence=$3) ORDER BY sequence DESC LIMIT 1", &[&owner,&layer,&sequence]).await.map_err(busy)?;
    row.map(|r| -> Result<_> {
        Ok(Snapshot {
            sequence: r.get(0),
            layout: Layout {
                level: r.get(1),
                x: r.get(2),
                y: r.get(3),
            },
            cells: serde_json::from_value(r.get(4)).map_err(busy)?,
        })
    })
    .transpose()
}
fn projected(source: &Snapshot, target: &Layout, layer: &str) -> Vec<Cell> {
    let (dx, dy) = target.shift(&source.layout, layer);
    source
        .cells
        .iter()
        .map(|c| Cell {
            x: c.x + dx,
            y: c.y + dy,
            rgba: c.rgba,
        })
        .collect()
}
fn missing() -> super::ApiError {
    conflict("BLUEPRINT_UNKNOWN", "该层没有这个历史版本")
}

pub(super) async fn read(
    State(g): State<Game>,
    h: HeaderMap,
    Path(layer): Path<String>,
    Query(q): Query<History>,
) -> Reply {
    let p = g.player(&h).await?;
    let mut db = g.pool.get().await.map_err(busy)?;
    let tx = db.transaction().await.map_err(busy)?;
    lock_profile(&tx, &p.id).await?;
    super::construction::finish(&tx, &p.id).await?;
    let current = layout(&tx, &p.id, &layer).await?;
    let latest = snapshot(&tx, &p.id, &layer, None).await?;
    let sequence = latest.as_ref().map_or(0, |s| s.sequence);
    let rows=tx.query("SELECT sequence,level,to_jsonb(saved_at) FROM home_canvas_revisions
      WHERE owner=$1 AND layer=$2 AND ($3::bigint IS NULL OR sequence<$3) ORDER BY sequence DESC LIMIT 21", &[&p.id,&layer,&q.before]).await.map_err(busy)?;
    let history:Vec<_>=rows.iter().take(20).map(|r|json!({"sequence":r.get::<_,i64>(0),"size":size(&layer,r.get(1)),"saved_at":r.get::<_,Value>(2)})).collect();
    let mut response = json!({"layer":layer,"version":current.version(sequence),"sequence":sequence,"size":size(&layer,current.level),"history":history,
        "pixel_origin":{"x":current.x * scale(&layer),"y":current.y * scale(&layer)},
        "next_before":if rows.len()>20 {Some(rows[19].get::<_,i64>(0))}else{None}});
    if let Some(requested) = q.sequence {
        let old = snapshot(&tx, &p.id, &layer, Some(requested))
            .await?
            .ok_or_else(missing)?;
        let (dx, dy) = current.shift(&old.layout, &layer);
        response["blueprint"] = json!({"sequence":old.sequence,"size":size(&layer,old.layout.level),"cells":old.cells,"offset":{"x":dx,"y":dy}});
    } else {
        response["cells"] = json!(
            latest
                .as_ref()
                .map_or_else(Vec::new, |s| projected(s, &current, &layer))
        );
    }
    tx.commit().await.map_err(busy)?;
    Ok(Json(response))
}

pub(super) async fn write(tx: &Transaction<'_>, owner: &str, a: Action) -> Result<Value> {
    let (layer, edit, source) = if a.kind == "home.save" {
        let e: Edit = serde_json::from_value(a.args).map_err(|_| invalid("画布编辑参数无效"))?;
        (e.layer, Some(e.cells), None)
    } else {
        let r: Restore = serde_json::from_value(a.args).map_err(|_| invalid("蓝图恢复参数无效"))?;
        (r.layer, None, Some(r.sequence))
    };
    let current = layout(tx, owner, &layer).await?;
    let latest = snapshot(tx, owner, &layer, None).await?;
    let sequence = latest.as_ref().map_or(0, |s| s.sequence);
    if current.version(sequence) != a.expected_version {
        return Err(conflict("VERSION_CONFLICT", "画布或尺寸已变化，请刷新"));
    }
    let side = size(&layer, current.level);
    let cells = if let Some(edits) = edit {
        if edits.is_empty() || edits.len() > (side * side) as usize {
            return Err(invalid("画笔格数无效"));
        }
        let mut patch = BTreeMap::new();
        for c in edits {
            if !(0..side).contains(&c.x)
                || !(0..side).contains(&c.y)
                || patch.insert((c.y, c.x), c.rgba).is_some()
            {
                return Err(invalid("格坐标越界或重复"));
            }
        }
        let mut grid: BTreeMap<_, _> = latest
            .as_ref()
            .map_or_else(Vec::new, |s| projected(s, &current, &layer))
            .into_iter()
            .map(|c| ((c.y, c.x), c.rgba))
            .collect();
        for (at, rgba) in patch {
            if rgba & 255 == 0 {
                grid.remove(&at);
            } else {
                grid.insert(at, rgba);
            }
        }
        grid.into_iter()
            .map(|((y, x), rgba)| Cell { x, y, rgba })
            .collect()
    } else {
        projected(
            &snapshot(tx, owner, &layer, source)
                .await?
                .ok_or_else(missing)?,
            &current,
            &layer,
        )
    };
    let next = sequence + 1;
    tx.execute(
        "INSERT INTO home_canvas_revisions(owner,layer,sequence,level,origin_x,origin_y,cells)
        VALUES($1,$2,$3,$4,$5,$6,$7)",
        &[
            &owner,
            &layer,
            &next,
            &current.level,
            &current.x,
            &current.y,
            &json!(cells),
        ],
    )
    .await
    .map_err(busy)?;
    Ok(json!({"layer":layer,"version":current.version(next),"sequence":next,"size":side}))
}
