use super::world;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const PERIOD: i64 = 7_200_000;

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Plant {
    pub crop: i16,
    pub version: i64,
    pub needs_water: bool,
    pub grow_ms: i64,
    pub shelf_seconds: i32,
    pub level: i32,
    pub last_ms: i64,
    // Hundredths of a millisecond: changing water or polling cannot lose fractions.
    pub units: i64,
}

impl Plant {
    pub fn ready(&self) -> bool {
        self.units >= self.grow_ms * 100
    }

    pub fn advance(&mut self, seed: i64, wet: bool, until: i64) {
        if self.last_ms >= until {
            return;
        }
        if self.needs_water == wet {
            while self.last_ms < until && !self.ready() {
                let period = self.last_ms.div_euclid(PERIOD);
                let end = until.min((period + 1) * PERIOD);
                let bonus = match (wet, world::weather(seed, period as i32)) {
                    (true, "rain") | (false, "sunny") => 10,
                    _ => 0,
                };
                let rate = 100 + 2 * i64::from(self.level) + bonus;
                self.units = (self.units + (end - self.last_ms) * rate).min(self.grow_ms * 100);
                self.last_ms = end;
            }
        }
        self.last_ms = until;
    }

    pub fn describe(&self, wet: bool) -> Value {
        let status = if self.ready() {
            "ready"
        } else if self.needs_water == wet {
            "growing"
        } else if wet {
            "flooded"
        } else {
            "needs_water"
        };
        json!({"crop":self.crop,"version":self.version,"needs_water":self.needs_water,
            "level":self.level,"grow_ms":self.grow_ms,"progress_ms":self.units/100,"status":status})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rain_pause_and_restart_preserve_the_exact_harvest_boundary() {
        let seed = 42;
        let period = (1..1000)
            .find(|&p| world::weather(seed, p) == "rain" && world::weather(seed, p + 1) != "rain")
            .unwrap();
        let boundary = (i64::from(period) + 1) * PERIOD;
        let minute = 60000;
        let mut plant = Plant {
            crop: 0,
            version: 1,
            needs_water: true,
            grow_ms: 45 * minute,
            shelf_seconds: 86400,
            level: 0,
            last_ms: boundary - 10 * minute,
            units: 0,
        };
        plant.advance(seed, true, boundary);
        plant.advance(seed, false, boundary + 20 * minute);
        assert_eq!(plant.units, 11 * minute * 100);
        plant.advance(seed, true, boundary + 54 * minute - 1);
        assert!(!plant.ready());
        plant.advance(seed, true, boundary + 54 * minute);
        plant.advance(seed, false, boundary + 100 * minute);
        assert!(plant.ready());
        assert_eq!(plant.describe(false)["status"], "ready");
    }
    #[test]
    fn elapsed_time_is_split_at_weather_boundary() {
        let seed = 42;
        let p = (1..1000)
            .find(|&p| world::weather(seed, p) == "sunny" && world::weather(seed, p + 1) != "sunny")
            .unwrap();
        let boundary = (i64::from(p) + 1) * PERIOD;
        let mut plant = Plant {
            crop: 1,
            version: 1,
            needs_water: false,
            grow_ms: 900000,
            shelf_seconds: 86400,
            level: 2,
            last_ms: boundary - 123,
            units: 0,
        };
        plant.advance(seed, false, boundary + 456);
        plant.advance(seed, true, boundary + 900000);
        assert_eq!(plant.units, 123 * 114 + 456 * 104);
    }
}
