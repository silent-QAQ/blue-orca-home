use super::{Plant, Point, Result, Transaction, busy, conflict, neighbours};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet, VecDeque};

type Changes = Vec<(Point, bool, Option<Plant>)>;

pub(super) struct Plot {
    pub owner: String,
    pub ditch: bool,
    pub source: bool,
    pub wet: bool,
    pub due: Option<i64>,
    pub plant: Option<Plant>,
}

pub(super) struct Network<'a> {
    world: &'a str,
    seed: i64,
    pub now: i64,
    pub plots: BTreeMap<Point, Plot>,
}

impl<'a> Network<'a> {
    pub async fn load(tx: &Transaction<'_>, world: &'a str, seed: i64, at: Point) -> Result<Self> {
        let args: &[&(dyn tokio_postgres::types::ToSql + Sync)] = &[&world, &at.0, &at.1];
        let rows = tx
            .query(
                "SELECT f.x,f.y,f.owner,f.ditch,f.source,f.wet,
            floor(extract(epoch FROM f.finish_at)*1000)::bigint,f.plant
            FROM farm_network($1,$2,$3) n JOIN farm_cells f USING(x,y)
            WHERE f.world_id=$1 ORDER BY f.x,f.y FOR UPDATE OF f",
                args,
            )
            .await
            .map_err(busy)?;
        let mut plots = BTreeMap::new();
        for row in rows {
            let plant = row
                .get::<_, Option<Value>>(7)
                .map(serde_json::from_value)
                .transpose()
                .map_err(busy)?;
            plots.insert(
                (row.get(0), row.get(1)),
                Plot {
                    owner: row.get(2),
                    ditch: row.get(3),
                    source: row.get(4),
                    wet: row.get(5),
                    due: row.get(6),
                    plant,
                },
            );
        }
        // A concurrent extension may have committed while we waited for a
        // shared row. Never split a newly connected component across snapshots.
        let current = tx
            .query(
                "SELECT f.x,f.y FROM farm_network($1,$2,$3) n JOIN farm_cells f USING(x,y)
            WHERE f.world_id=$1 ORDER BY f.x,f.y",
                args,
            )
            .await
            .map_err(busy)?;
        if current
            .iter()
            .map(|r| (r.get::<_, i32>(0), r.get::<_, i32>(1)))
            .ne(plots.keys().copied())
        {
            return Err(conflict("NETWORK_CHANGED", "附近水路已变化，请重新观察"));
        }
        let now = tx
            .query_one(
                "SELECT floor(extract(epoch FROM clock_timestamp())*1000)::bigint",
                &[],
            )
            .await
            .map_err(busy)?
            .get(0);
        let mut network = Self {
            world,
            seed,
            now,
            plots,
        };
        let mut due: Vec<_> = network
            .plots
            .iter()
            .filter_map(|(&pos, p)| p.due.filter(|&t| t <= now).map(|t| (t, pos)))
            .collect();
        due.sort_unstable();
        for (time, pos) in due {
            network.complete(tx, pos, time).await?;
        }
        Ok(network)
    }

    // Start at every surviving water inlet, not just the last edited ditch.
    fn irrigated(&self) -> HashSet<Point> {
        let mut wet = HashSet::new();
        let mut queue = VecDeque::new();
        for (&at, p) in &self.plots {
            if p.source && p.due.is_none() {
                wet.insert(at);
                queue.push_back(at);
            }
        }
        while let Some(pos) = queue.pop_front() {
            for next in neighbours(pos) {
                if self.plots.get(&next).is_some_and(|p| p.due.is_none()) && wet.insert(next) {
                    queue.push_back(next);
                }
            }
        }
        wet
    }

    // Return only the conflict count. The coordinates and owners of distant
    // fields stay server-side, including in the caller's action receipt.
    pub fn changes(&self, actor: &str, time: i64) -> std::result::Result<Changes, usize> {
        let wet = self.irrigated();
        let mut changes = Vec::new();
        let mut conflicts = 0;
        for (&pos, p) in &self.plots {
            let next = wet.contains(&pos);
            if p.due.is_some() || p.wet == next {
                continue;
            }
            let mut plant = p.plant.clone();
            if let Some(crop) = &mut plant {
                crop.advance(self.seed, p.wet, time);
                if actor != p.owner && !crop.ready() && crop.needs_water != next {
                    conflicts += 1;
                }
            }
            changes.push((pos, next, plant));
        }
        if conflicts == 0 {
            Ok(changes)
        } else {
            Err(conflicts)
        }
    }

    pub async fn apply(&mut self, tx: &Transaction<'_>, changes: Changes, time: i64) -> Result<()> {
        for (pos, wet, plant) in changes {
            let p = self.plots.get_mut(&pos).ok_or_else(|| busy(()))?;
            p.wet = wet;
            p.plant = plant;
            let data = p
                .plant
                .as_ref()
                .map(serde_json::to_value)
                .transpose()
                .map_err(busy)?;
            tx.execute(
                "UPDATE farm_cells SET wet=$4,plant=$5 WHERE world_id=$1 AND x=$2 AND y=$3",
                &[&self.world, &pos.0, &pos.1, &wet, &data],
            )
            .await
            .map_err(busy)?;
            if !p.ditch {
                event(tx, &p.owner, pos, if wet { "wet" } else { "dry" }, time).await?;
            }
        }
        Ok(())
    }

    async fn complete(&mut self, tx: &Transaction<'_>, pos: Point, time: i64) -> Result<()> {
        let plot = self.plots.get_mut(&pos).ok_or_else(|| busy(()))?;
        let owner = plot.owner.clone();
        plot.due = None;
        let Ok(changes) = self.changes(&owner, time) else {
            // A neighbour planted during construction. Release the reservation
            // instead of stranding a busy worker or interrupting that crop.
            self.plots.remove(&pos);
            tx.execute("WITH lost AS (DELETE FROM farm_cells WHERE world_id=$1 AND x=$2 AND y=$3 AND job IS NOT NULL RETURNING owner,job)
              UPDATE field_trips t SET status='paused',reason='WATER_CONFLICT',job=NULL FROM lost WHERE t.owner=lost.owner AND t.job=lost.job AND t.status='running'", &[&self.world,&pos.0,&pos.1]).await.map_err(busy)?;
            return event(tx, &owner, pos, "water_conflict", time).await;
        };
        tx.execute("WITH finished AS (SELECT owner,job,CASE WHEN ditch THEN 'ditch' ELSE 'till' END AS op FROM farm_cells WHERE world_id=$1 AND x=$2 AND y=$3 AND job IS NOT NULL)
          UPDATE field_trips t SET job=NULL,wake=now(),gains=jsonb_set(t.gains,ARRAY[f.op],to_jsonb(coalesce((t.gains->>f.op)::int,0)+1)) FROM finished f WHERE t.owner=f.owner AND t.job=f.job AND t.status='running'", &[&self.world,&pos.0,&pos.1]).await.map_err(busy)?;
        tx.execute(
            "UPDATE farm_cells SET job=NULL,finish_at=NULL WHERE world_id=$1 AND x=$2 AND y=$3",
            &[&self.world, &pos.0, &pos.1],
        )
        .await
        .map_err(busy)?;
        event(tx, &owner, pos, "completed", time).await?;
        self.apply(tx, changes, time).await
    }
}

async fn event(tx: &Transaction<'_>, owner: &str, pos: Point, kind: &str, time: i64) -> Result<()> {
    // A connected field can belong to a neighbour who already holds their
    // player lock and is waiting on this network. Retry rather than deadlock.
    let updated = tx
        .execute(
            "UPDATE players SET revision=revision+1 WHERE id IN
             (SELECT id FROM players WHERE id=$1 FOR UPDATE SKIP LOCKED)",
            &[&owner],
        )
        .await
        .map_err(busy)?;
    if updated == 0 {
        return Err(conflict("NETWORK_CHANGED", "附近居民正在操作，请重新观察"));
    }
    tx.execute(
        "INSERT INTO farm_events(owner,x,y,event,at_ms) VALUES($1,$2,$3,$4,$5)",
        &[&owner, &pos.0, &pos.1, &kind, &time],
    )
    .await
    .map_err(busy)?;
    Ok(())
}
