use crate::process::{Snapshot, top_users};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Reading {
    pub wall: i64,
    pub awake: f64,
    pub pct: u8,
    pub on_ac: bool,
    pub load_mw_sum: Option<u64>,
    pub load_count: Option<u64>,
    pub capacity_wh: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sample {
    pub wall: i64,
    pub awake: f64,
    pub prev_seen: i64,
    pub pct: u8,
    pub on_ac: bool,
    pub launch: bool,
    pub load_mw_sum: Option<u64>,
    pub load_count: Option<u64>,
    pub capacity_wh: Option<f64>,
    pub top: Vec<(String, f64)>,
}

#[derive(Default)]
pub struct Recorder {
    last: Option<(u8, bool)>,
    last_seen: i64,
    baseline: Option<Snapshot>,
}

impl Recorder {
    pub fn observe(
        &mut self,
        r: Reading,
        take: impl FnOnce() -> Option<Snapshot>,
    ) -> Option<Sample> {
        let last = self.last.replace((r.pct, r.on_ac));
        let last_seen = std::mem::replace(&mut self.last_seen, r.wall);
        if last == self.last {
            return None;
        }

        let mut top = Vec::new();
        if r.on_ac {
            self.baseline = None;
        } else if let Some(now) = take() {
            if let Some(prev) = &self.baseline {
                top = top_users(prev, &now, 5);
            }
            self.baseline = Some(now);
        }

        Some(Sample {
            wall: r.wall,
            awake: r.awake,
            prev_seen: if last.is_some() { last_seen } else { r.wall },
            pct: r.pct,
            on_ac: r.on_ac,
            launch: last.is_none(),
            load_mw_sum: r.load_mw_sum,
            load_count: r.load_count,
            capacity_wh: r.capacity_wh,
            top,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::process::Proc;

    fn at(wall: i64, pct: u8, on_ac: bool) -> Reading {
        Reading {
            wall,
            awake: wall as f64,
            pct,
            on_ac,
            load_mw_sum: None,
            load_count: None,
            capacity_wh: None,
        }
    }

    fn cpu(cpu_secs: f64) -> Option<Snapshot> {
        let path = "/bin/a".to_string();
        Some(Snapshot::from([(1, Proc { path, cpu_secs })]))
    }

    fn never() -> Option<Snapshot> {
        panic!("took a process snapshot")
    }

    #[test]
    fn unchanged_reading_records_nothing() {
        let mut r = Recorder::default();
        r.observe(at(0, 50, false), || cpu(1.0));
        assert_eq!(r.observe(at(60, 50, false), never), None);
    }

    #[test]
    fn first_sample_has_no_process_totals() {
        let s = Recorder::default()
            .observe(at(0, 50, false), || cpu(900.0))
            .unwrap();
        assert!(s.launch);
        assert!(s.top.is_empty());
    }

    #[test]
    fn charging_never_takes_a_snapshot() {
        let mut r = Recorder::default();
        r.observe(at(0, 50, true), never);
        let s = r.observe(at(60, 51, true), never).unwrap();
        assert_eq!((s.pct, s.launch), (51, false));
    }

    #[test]
    fn unplugging_resets_the_baseline() {
        let mut r = Recorder::default();
        r.observe(at(0, 51, false), || cpu(1.0));
        r.observe(at(10, 51, true), never);
        let unplugged = r.observe(at(20, 51, false), || cpu(100.0)).unwrap();
        assert!(unplugged.top.is_empty());
        let drop = r.observe(at(30, 50, false), || cpu(103.0)).unwrap();
        assert_eq!(drop.top, [("a".to_string(), 3.0)]);
    }

    #[test]
    fn prev_seen_tracks_unrecorded_callbacks() {
        let mut r = Recorder::default();
        r.observe(at(0, 16, false), || cpu(1.0));
        r.observe(at(299, 16, false), never);
        let s = r.observe(at(300, 10, false), || cpu(1.0)).unwrap();
        assert_eq!(s.prev_seen, 299);
    }

    #[test]
    fn failed_snapshot_keeps_the_baseline() {
        let mut r = Recorder::default();
        r.observe(at(0, 50, false), || cpu(1.0));
        assert!(
            r.observe(at(60, 49, false), || None)
                .unwrap()
                .top
                .is_empty()
        );
        let s = r.observe(at(120, 48, false), || cpu(5.0)).unwrap();
        assert_eq!(s.top, [("a".to_string(), 4.0)]);
    }
}
