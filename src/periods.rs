use crate::process::ranked;
use crate::recorder::Sample;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Discharge,
    Correction,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Watts {
    pub value: f64,
    pub estimated: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Period {
    pub kind: Kind,
    pub start: i64,
    pub end: i64,
    pub start_pct: u8,
    pub end_pct: u8,
    pub awake_secs: f64,
    pub asleep_secs: f64,
    pub watts: Option<Watts>,
    pub top: Vec<(String, f64)>,
}

const CORRECTION_WINDOW_SECS: i64 = 60;
const CORRECTION_MIN_POINTS: u8 = 3;
const CORRECTION_WATTS: f64 = 150.0;
const SLEEP_WATTS: f64 = 3.0;
const DEFAULT_CAPACITY_WH: f64 = 70.0;
const HIGH_DRAIN_WATTS: f64 = 35.0;
pub const HIGH_DRAIN_SECS: f64 = 600.0;
const TOP_LIMIT: usize = 5;

pub fn periods(samples: &[Sample]) -> Vec<Period> {
    samples
        .chunk_by(|a, b| !a.on_ac && !b.launch && b.pct <= a.pct)
        .flat_map(unbroken_run)
        .collect()
}

fn unbroken_run(run: &[Sample]) -> Vec<Period> {
    let mut found = Vec::new();
    let mut start = 0;
    let mut i = 1;
    while i < run.len() {
        if let Some(end) = correction_end(run, i) {
            found.extend(discharge(&run[start..i]));
            found.push(Period {
                kind: Kind::Correction,
                start: run[i].prev_seen,
                end: run[end].wall,
                start_pct: run[i - 1].pct,
                end_pct: run[end].pct,
                awake_secs: run[end].awake - run[i - 1].awake,
                asleep_secs: 0.0,
                watts: None,
                top: Vec::new(),
            });
            start = end;
            i = end;
        }
        i += 1;
    }
    found.extend(discharge(&run[start..]));
    found
}

fn correction_end(run: &[Sample], first: usize) -> Option<usize> {
    let mut end = None;
    for i in first..run.len() {
        if run[i].pct >= run[i - 1].pct || run[i].wall - run[first].wall > CORRECTION_WINDOW_SECS {
            break;
        }
        if is_too_fast(&run[first - 1], &run[first], &run[i]) {
            end = Some(i);
        }
    }
    end
}

fn is_too_fast(before: &Sample, first: &Sample, last: &Sample) -> bool {
    let points = before.pct - last.pct;
    if points < CORRECTION_MIN_POINTS {
        return false;
    }
    let capacity = last.capacity_wh.unwrap_or(DEFAULT_CAPACITY_WH);
    let slept_wh = asleep_secs(before, last) / 3600.0 * SLEEP_WATTS;
    // Percentages are rounded, so real use can be almost one point less than shown.
    let used_wh = f64::from(points - 1) / 100.0 * capacity - slept_wh;
    let secs = (last.wall - first.prev_seen).max(1) as f64;
    used_wh * 3600.0 / secs > CORRECTION_WATTS
}

fn asleep_secs(a: &Sample, b: &Sample) -> f64 {
    ((b.wall - a.wall) as f64 - (b.awake - a.awake)).max(0.0)
}

fn discharge(run: &[Sample]) -> Option<Period> {
    let (a, b) = (run.first()?, run.last()?);
    if b.pct >= a.pct {
        return None;
    }
    let awake_secs = b.awake - a.awake;
    // Plugging in takes no process snapshot, so CPU use is only known up to the last battery sample.
    let measured_secs = run.iter().rfind(|s| !s.on_ac)?.awake - a.awake;
    let mut totals = HashMap::new();
    for (name, secs) in run[1..].iter().flat_map(|s| &s.top) {
        *totals.entry(name.clone()).or_default() += secs / measured_secs.max(1.0) * 100.0;
    }
    Some(Period {
        kind: Kind::Discharge,
        start: a.wall,
        end: b.wall,
        start_pct: a.pct,
        end_pct: b.pct,
        awake_secs,
        asleep_secs: asleep_secs(a, b),
        watts: average_watts(a, b),
        top: ranked(totals, TOP_LIMIT),
    })
}

pub fn average_watts(a: &Sample, b: &Sample) -> Option<Watts> {
    let rise = |a: Option<u64>, b: Option<u64>| b?.checked_sub(a?).filter(|d| *d > 0);
    if let (Some(sum), Some(count)) = (
        rise(a.load_mw_sum, b.load_mw_sum),
        rise(a.load_count, b.load_count),
    ) {
        return Some(Watts {
            value: sum as f64 / count as f64 / 1000.0,
            estimated: false,
        });
    }
    let hours = (b.awake - a.awake) / 3600.0;
    let points = a.pct.checked_sub(b.pct).filter(|p| *p > 0)?;
    (hours > 0.0).then_some(Watts {
        value: f64::from(points) / 100.0 * b.capacity_wh? / hours,
        estimated: true,
    })
}

pub fn high_drain(since_unplug: &[Sample]) -> Option<f64> {
    let last = since_unplug.last()?;
    let earlier = since_unplug
        .iter()
        .rfind(|s| last.awake - s.awake >= HIGH_DRAIN_SECS)?;
    average_watts(earlier, last)
        .filter(|w| !w.estimated && w.value > HIGH_DRAIN_WATTS)
        .map(|w| w.value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recorder::{Reading, Recorder};

    fn sample(wall: i64, pct: u8) -> Sample {
        Sample {
            wall,
            awake: wall as f64,
            prev_seen: wall - 1,
            pct,
            on_ac: false,
            launch: false,
            load_mw_sum: None,
            load_count: None,
            capacity_wh: Some(90.0),
            top: vec![],
        }
    }

    fn metered(wall: i64, pct: u8, watts: u64) -> Sample {
        Sample {
            load_mw_sum: Some(5_000_000 + watts * 1000 * wall as u64),
            load_count: Some(1000 + wall as u64),
            ..sample(wall, pct)
        }
    }

    fn spans(samples: &[Sample]) -> Vec<(Kind, u8, u8)> {
        periods(samples)
            .iter()
            .map(|p| (p.kind, p.start_pct, p.end_pct))
            .collect()
    }

    #[test]
    fn jump_16_10_9_is_one_correction() {
        let found = periods(&[sample(0, 16), sample(300, 10), sample(301, 9)]);
        assert_eq!(found.len(), 1);
        let p = &found[0];
        assert_eq!((p.kind, p.start_pct, p.end_pct), (Kind::Correction, 16, 9));
        assert_eq!(p.end - p.start, 2);
        assert_eq!(p.watts, None);
    }

    #[test]
    fn jump_during_heavy_drain_is_still_found() {
        let mut samples: Vec<_> = (0..10).map(|i| sample(i * 50, 60 - i as u8)).collect();
        samples.push(sample(500, 43));
        samples.push(sample(550, 42));
        samples.push(sample(600, 41));
        let kinds: Vec<_> = periods(&samples).iter().map(|p| p.kind).collect();
        assert_eq!(kinds, [Kind::Discharge, Kind::Correction, Kind::Discharge]);
    }

    #[test]
    fn heavy_real_drain_is_not_a_correction() {
        let samples: Vec<_> = (0..20).map(|i| sample(i * 40, 60 - i as u8)).collect();
        assert_eq!(spans(&samples), [(Kind::Discharge, 60, 41)]);
    }

    #[test]
    fn rounding_does_not_turn_full_load_into_a_correction() {
        let samples: Vec<_> = (0..20).map(|i| sample(i * 30, 60 - i as u8)).collect();
        assert_eq!(spans(&samples), [(Kind::Discharge, 60, 41)]);
    }

    #[test]
    fn steady_drop_is_one_discharge() {
        let samples: Vec<_> = (0..=43)
            .map(|i| metered(i * 9180 / 43, 75 - i as u8, 15))
            .collect();
        let found = periods(&samples);
        assert_eq!(found.len(), 1);
        let p = &found[0];
        assert_eq!((p.start_pct, p.end_pct, p.end - p.start), (75, 32, 9180));
        let watts = p.watts.unwrap();
        assert!((watts.value - 15.0).abs() < 1e-9);
        assert!(!watts.estimated);
    }

    #[test]
    fn stalled_or_missing_totals_are_estimated() {
        let expected = Some(Watts {
            value: 9.0,
            estimated: true,
        });
        assert_eq!(average_watts(&sample(0, 50), &sample(3600, 40)), expected);
        let stalled = |s: Sample| Sample {
            load_mw_sum: Some(7),
            load_count: Some(7),
            ..s
        };
        assert_eq!(
            average_watts(&stalled(sample(0, 50)), &stalled(sample(3600, 40))),
            expected
        );
    }

    #[test]
    fn missing_capacity_has_no_watts() {
        let no_capacity = |s: Sample| Sample {
            capacity_wh: None,
            ..s
        };
        let (a, b) = (no_capacity(sample(0, 50)), no_capacity(sample(3600, 40)));
        assert_eq!(average_watts(&a, &b), None);
        assert_eq!(average_watts(&sample(5, 50), &sample(5, 40)), None);
    }

    #[test]
    fn rising_charge_has_no_watts() {
        let samples = [sample(0, 50), sample(3600, 52)];
        assert_eq!(periods(&samples), []);
        assert_eq!(average_watts(&samples[0], &samples[1]), None);
        assert_eq!(high_drain(&samples), None);
    }

    #[test]
    fn sleep_is_excluded() {
        let mut end = sample(10_800, 47);
        end.awake = 3600.0;
        end.prev_seen = 0;
        end.top = vec![("a".to_string(), 360.0)];
        let found = periods(&[sample(0, 50), end]);
        assert_eq!(found.len(), 1);
        let p = &found[0];
        assert_eq!(p.kind, Kind::Discharge);
        assert_eq!(p.asleep_secs, 7200.0);
        assert_eq!(p.top, [("a".to_string(), 10.0)]);
    }

    #[test]
    fn launch_and_ac_split_periods() {
        let relaunched = Sample {
            launch: true,
            ..sample(2000, 40)
        };
        let plugged = Sample {
            on_ac: true,
            ..sample(4000, 39)
        };
        let samples = [
            sample(0, 50),
            sample(1000, 49),
            relaunched,
            sample(3000, 39),
            plugged,
            sample(5000, 80),
            sample(6000, 79),
        ];
        assert_eq!(
            spans(&samples),
            [
                (Kind::Discharge, 50, 49),
                (Kind::Discharge, 40, 39),
                (Kind::Discharge, 80, 79)
            ]
        );
    }

    #[test]
    fn high_drain_needs_ten_minutes() {
        let run = |secs, watts| high_drain(&[metered(0, 50, watts), metered(secs, 44, watts)]);
        assert_eq!(run(599, 40), None);
        assert_eq!(run(600, 40), Some(40.0));
        assert_eq!(run(600, 35), None);
    }

    #[test]
    fn high_drain_ignores_estimates() {
        assert_eq!(high_drain(&[sample(0, 50), sample(600, 40)]), None);
    }

    fn replay(readings: &[(i64, f64, u8, bool)]) -> Vec<Sample> {
        let mut recorder = Recorder::default();
        readings
            .iter()
            .filter_map(|&(wall, awake, pct, on_ac)| {
                let reading = Reading {
                    wall,
                    awake,
                    pct,
                    on_ac,
                    load_mw_sum: None,
                    load_count: None,
                    capacity_wh: Some(90.0),
                };
                recorder.observe(reading, || None)
            })
            .collect()
    }

    #[test]
    fn drain_during_sleep_is_not_a_correction() {
        let samples = replay(&[
            (0, 0.0, 50, false),
            (28_800, 10.0, 50, false),
            (28_802, 12.0, 45, false),
        ]);
        assert_eq!(spans(&samples), [(Kind::Discharge, 50, 45)]);
    }

    #[test]
    fn jump_after_a_short_sleep_is_a_correction() {
        let samples = replay(&[
            (0, 0.0, 8, false),
            (900, 10.0, 8, false),
            (901, 11.0, 4, false),
        ]);
        assert_eq!(spans(&samples), [(Kind::Correction, 8, 4)]);
    }

    #[test]
    fn drop_first_seen_when_plugged_in_is_kept() {
        let samples = replay(&[(0, 0.0, 50, false), (36_000, 600.0, 30, true)]);
        assert_eq!(spans(&samples), [(Kind::Discharge, 50, 30)]);
    }

    #[test]
    fn charging_before_it_is_noticed_keeps_the_drain() {
        let samples = replay(&[
            (0, 0.0, 50, false),
            (3600, 3600.0, 48, false),
            (9000, 4000.0, 90, true),
        ]);
        assert_eq!(spans(&samples), [(Kind::Discharge, 50, 48)]);
    }

    #[test]
    fn time_after_the_last_snapshot_does_not_dilute_percentages() {
        let mut used = sample(100, 49);
        used.top = vec![("a".to_string(), 50.0)];
        let plugged = Sample {
            on_ac: true,
            ..sample(200, 49)
        };
        let found = periods(&[sample(0, 50), used, plugged]);
        assert_eq!(found[0].top, [("a".to_string(), 50.0)]);
        assert_eq!(found[0].end, 200);
    }

    #[test]
    fn later_drain_does_not_hide_a_jump() {
        let small = |wall, pct| Sample {
            capacity_wh: Some(52.0),
            ..sample(wall, pct)
        };
        let samples = [small(0, 16), small(300, 13), small(340, 12)];
        assert_eq!(
            spans(&samples),
            [(Kind::Correction, 16, 13), (Kind::Discharge, 13, 12)]
        );
    }
}
