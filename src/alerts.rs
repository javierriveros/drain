use crate::periods::{Kind, high_drain, periods};
use crate::recorder::Sample;
use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_foundation::{NSBundle, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest,
    UNUserNotificationCenter,
};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Alert {
    Correction { from: u8, to: u8 },
    HighDrain { watts: f64 },
}

#[derive(Default)]
pub struct AlertState {
    since_unplug: Vec<Sample>,
    correction_end: Option<i64>,
    high_drain_sent: bool,
}

impl AlertState {
    pub fn update(&mut self, s: &Sample) -> Option<Alert> {
        if s.on_ac || s.launch {
            *self = Self::default();
        }
        if s.on_ac {
            return None;
        }
        self.since_unplug.push(s.clone());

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
        Some(Alert::HighDrain { watts })
    }
}

fn text(alert: &Alert) -> (&'static str, String) {
    match alert {
        Alert::Correction { from, to } => (
            "Battery reading corrected",
            format!("{from}% → {to}%. This was not real use."),
        ),
        Alert::HighDrain { watts } => (
            "Battery draining quickly",
            format!("Averaging {watts:.0} W over the last 10 minutes."),
        ),
    }
}

pub fn send(alert: &Alert) {
    // The notification centre throws when the program runs outside an app bundle.
    if NSBundle::mainBundle().bundleIdentifier().is_none() {
        return;
    }
    let (title, body) = text(alert);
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
        let high = Some(Alert::HighDrain { watts: 40.0 });
        assert_eq!(state.update(&sample(100, 90)), None);
        assert_eq!(state.update(&sample(400, 88)), None);
        assert_eq!(state.update(&sample(700, 86)), high);
        assert_eq!(state.update(&sample(1400, 84)), None);
        let plugged = Sample {
            on_ac: true,
            ..sample(1500, 82)
        };
        assert_eq!(state.update(&plugged), None);
        assert_eq!(state.update(&sample(2000, 90)), None);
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

    #[test]
    fn describes_alerts() {
        assert_eq!(
            text(&Alert::Correction { from: 16, to: 10 }),
            (
                "Battery reading corrected",
                "16% → 10%. This was not real use.".to_string()
            )
        );
        assert_eq!(
            text(&Alert::HighDrain { watts: 40.2 }),
            (
                "Battery draining quickly",
                "Averaging 40 W over the last 10 minutes.".to_string()
            )
        );
    }
}
