use crate::periods::{HIGH_DRAIN_SECS, Kind, high_drain, periods};
use crate::process::ranked;
use crate::recorder::Sample;
use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_foundation::{NSBundle, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest,
    UNUserNotificationCenter,
};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub enum Alert {
    Correction { from: u8, to: u8 },
    HighDrain { watts: f64, busiest: Option<String> },
    Unplugged,
    StopFailed { what: String },
}

const REMIND_EVERY_SECS: i64 = 3600;

#[derive(Default)]
pub struct AlertState {
    was_on_ac: bool,
    reminded_at: Option<i64>,
    since_unplug: Vec<Sample>,
    correction_end: Option<i64>,
    high_drain_sent: bool,
}

impl AlertState {
    pub fn update(&mut self, s: &Sample) -> Option<Alert> {
        if s.on_ac || s.launch {
            *self = Self {
                reminded_at: self.reminded_at,
                ..Self::default()
            };
        }
        let unplugged = std::mem::replace(&mut self.was_on_ac, s.on_ac);
        if s.on_ac {
            return None;
        }
        self.since_unplug.push(s.clone());

        let due = |at| s.wall - at >= REMIND_EVERY_SECS;
        if unplugged && self.reminded_at.is_none_or(due) {
            self.reminded_at = Some(s.wall);
            return Some(Alert::Unplugged);
        }

        if let Some(p) = periods(&self.since_unplug).last()
            && p.kind == Kind::Correction
            && p.end == s.wall
        {
            let extended = self.correction_end.is_some_and(|end| p.start <= end);
            self.correction_end = Some(p.end);
            if !extended {
                return Some(Alert::Correction {
                    from: p.start_pct,
                    to: p.end_pct,
                });
            }
        }
        if self.high_drain_sent {
            return None;
        }
        let watts = high_drain(&self.since_unplug)?;
        self.high_drain_sent = true;
        let busiest = self.busiest_app(s.awake - HIGH_DRAIN_SECS);
        Some(Alert::HighDrain { watts, busiest })
    }

    fn busiest_app(&self, since_awake: f64) -> Option<String> {
        let mut totals = HashMap::new();
        let recent = self.since_unplug.iter().filter(|s| s.awake > since_awake);
        for (name, secs) in recent.flat_map(|s| &s.top) {
            if name != "WindowServer" {
                *totals.entry(name.clone()).or_default() += secs;
            }
        }
        ranked(totals, 1).pop().map(|(name, _)| name)
    }
}

fn text(alert: &Alert, running: Option<&str>) -> Option<(&'static str, String)> {
    Some(match alert {
        Alert::Correction { from, to } => (
            "Battery reading corrected",
            format!("{from}% → {to}%. This was not real use."),
        ),
        Alert::HighDrain { watts, busiest } => {
            let mut body = format!("Averaging {watts:.0} W over the last 10 minutes.");
            if let Some(app) = busiest {
                body += &format!(" Busiest app: {app}.");
            }
            if let Some(running) = running {
                body += &format!(" Still running: {running}.");
            }
            ("Battery draining quickly", body)
        }
        Alert::Unplugged => (
            "Still running on battery",
            format!("{}. Open Drain to stop them.", running?),
        ),
        Alert::StopFailed { what } => (
            "Something is still running",
            format!("Drain could not stop {what}."),
        ),
    })
}

pub fn send(alert: &Alert, running: Option<&str>) {
    // The notification centre throws when the program runs outside an app bundle.
    if NSBundle::mainBundle().bundleIdentifier().is_none() {
        return;
    }
    let Some((title, body)) = text(alert, running) else {
        return;
    };
    let deliver = RcBlock::new(move |granted: Bool, _| {
        if !granted.as_bool() {
            return;
        }
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(title));
        content.setBody(&NSString::from_str(&body));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
            &NSString::from_str(title),
            &content,
            None,
        );
        UNUserNotificationCenter::currentNotificationCenter()
            .addNotificationRequest_withCompletionHandler(&request, None);
    });
    UNUserNotificationCenter::currentNotificationCenter()
        .requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert, &deliver);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(wall: i64, pct: u8) -> Sample {
        Sample {
            wall,
            awake: wall as f64,
            prev_seen: wall - 1,
            pct,
            on_ac: false,
            launch: false,
            load_mw_sum: Some(40_000 * wall as u64),
            load_count: Some(wall as u64),
            capacity_wh: Some(90.0),
            top: vec![],
        }
    }

    fn quiet(wall: i64, pct: u8) -> Sample {
        Sample {
            load_mw_sum: None,
            load_count: None,
            ..sample(wall, pct)
        }
    }

    #[test]
    fn high_drain_alerts_once_per_discharge() {
        let mut state = AlertState::default();
        let high = Some(Alert::HighDrain {
            watts: 40.0,
            busiest: None,
        });
        assert_eq!(state.update(&sample(100, 90)), None);
        assert_eq!(state.update(&sample(400, 88)), None);
        assert_eq!(state.update(&sample(700, 86)), high);
        assert_eq!(state.update(&sample(1400, 84)), None);
        let plugged = Sample {
            on_ac: true,
            ..sample(1500, 82)
        };
        assert_eq!(state.update(&plugged), None);
        assert_eq!(state.update(&sample(2000, 90)), Some(Alert::Unplugged));
        assert_eq!(state.update(&sample(2600, 88)), high);
    }

    #[test]
    fn extending_a_correction_does_not_repeat_it() {
        let mut state = AlertState::default();
        assert_eq!(state.update(&quiet(0, 16)), None);
        assert_eq!(
            state.update(&quiet(300, 10)),
            Some(Alert::Correction { from: 16, to: 10 })
        );
        assert_eq!(state.update(&quiet(301, 9)), None);
        assert_eq!(state.update(&quiet(900, 8)), None);
        assert_eq!(
            state.update(&quiet(1200, 3)),
            Some(Alert::Correction { from: 8, to: 3 })
        );
    }

    #[test]
    fn launch_clears_previous_samples() {
        let mut state = AlertState::default();
        state.update(&sample(100, 90));
        let relaunched = Sample {
            launch: true,
            ..sample(800, 86)
        };
        assert_eq!(state.update(&relaunched), None);
        assert_eq!(state.update(&sample(900, 85)), None);
    }

    fn plugged(wall: i64) -> Sample {
        Sample {
            on_ac: true,
            ..quiet(wall, 80)
        }
    }

    #[test]
    fn unplugging_reminds_at_most_once_an_hour() {
        let mut state = AlertState::default();
        state.update(&plugged(0));
        assert_eq!(state.update(&quiet(10, 80)), Some(Alert::Unplugged));
        assert_eq!(state.update(&quiet(400, 79)), None);
        state.update(&plugged(500));
        assert_eq!(state.update(&quiet(600, 80)), None);
        state.update(&plugged(3000));
        assert_eq!(state.update(&quiet(3610, 80)), Some(Alert::Unplugged));
    }

    #[test]
    fn starting_on_battery_does_not_remind() {
        let launched = Sample {
            launch: true,
            ..quiet(0, 80)
        };
        assert_eq!(AlertState::default().update(&launched), None);
    }

    #[test]
    fn high_drain_names_the_busiest_app_of_the_last_ten_minutes() {
        let with = |s: Sample, top: &[(&str, f64)]| Sample {
            top: top.iter().map(|(n, c)| (n.to_string(), *c)).collect(),
            ..s
        };
        let mut state = AlertState::default();
        state.update(&with(sample(100, 95), &[]));
        state.update(&with(sample(200, 93), &[("Old", 9000.0)]));
        state.update(&with(
            sample(500, 91),
            &[("WindowServer", 500.0), ("Simulator", 100.0), ("A", 150.0)],
        ));
        let alert = state.update(&with(sample(800, 89), &[("Simulator", 100.0)]));
        assert_eq!(
            alert,
            Some(Alert::HighDrain {
                watts: 40.0,
                busiest: Some("Simulator".into())
            })
        );
    }

    #[test]
    fn describes_alerts() {
        let body = |alert, running| text(&alert, running).map(|(_, body)| body);
        let high = |busiest: Option<&str>| Alert::HighDrain {
            watts: 40.2,
            busiest: busiest.map(Into::into),
        };
        assert_eq!(
            text(&Alert::Correction { from: 16, to: 10 }, None),
            Some((
                "Battery reading corrected",
                "16% → 10%. This was not real use.".to_string()
            ))
        );
        assert_eq!(
            text(&high(None), None),
            Some((
                "Battery draining quickly",
                "Averaging 40 W over the last 10 minutes.".to_string()
            ))
        );
        assert_eq!(
            body(high(Some("Simulator")), Some("2 simulators")).unwrap(),
            "Averaging 40 W over the last 10 minutes. Busiest app: Simulator. \
             Still running: 2 simulators."
        );
        assert_eq!(body(Alert::Unplugged, None), None);
        assert_eq!(
            text(&Alert::Unplugged, Some("29 containers")),
            Some((
                "Still running on battery",
                "29 containers. Open Drain to stop them.".to_string()
            ))
        );
        assert_eq!(
            body(
                Alert::StopFailed {
                    what: "2 containers".into()
                },
                None
            )
            .unwrap(),
            "Drain could not stop 2 containers."
        );
    }
}
