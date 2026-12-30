use crate::periods::{Kind, Period};
use crate::recorder::Reading;
use crate::running::{Running, count};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{
    NSColor, NSControlStateValueOff, NSControlStateValueOn, NSFont, NSMenu, NSMenuItem,
    NSTextField, NSView,
};
use objc2_foundation::{
    NSDate, NSDateFormatter, NSDateFormatterStyle, NSPoint, NSRect, NSSize, NSString, ns_string,
};

const SHOWN: usize = 10;
const ROW_INSET: f64 = 14.0;
const ROW_HEIGHT: f64 = 22.0;

pub fn title(r: Option<&Reading>) -> String {
    r.map_or("–".to_string(), |r| format!("{}%", r.pct))
}

pub fn status(r: Option<&Reading>) -> String {
    match r {
        None => "No battery".to_string(),
        Some(r) if r.on_ac => format!("{}%  plugged in", r.pct),
        Some(r) => format!("{}%  on battery", r.pct),
    }
}

pub fn duration(secs: i64) -> String {
    match (secs / 3600, secs % 3600 / 60) {
        (0, 0) => format!("{secs}s"),
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

pub fn lines(p: &Period, when: &str) -> Vec<String> {
    let mut head = format!(
        "{when}   {}% → {}%   {}",
        p.start_pct,
        p.end_pct,
        duration(p.end - p.start)
    );
    if p.kind == Kind::Correction {
        return vec![head + "   gauge correction"];
    }
    if p.asleep_secs >= 60.0 {
        head += &format!(" ({} asleep)", duration(p.asleep_secs as i64));
    }
    if let Some(w) = p.watts {
        let mark = if w.estimated { "~" } else { "" };
        head += &format!("   {mark}{:.0} W", w.value);
    }
    let top: Vec<_> = p
        .top
        .iter()
        .filter(|(_, percent)| *percent >= 1.0)
        .map(|(name, percent)| format!("{name} {percent:.0}%"))
        .collect();
    let mut lines = vec![head];
    if !top.is_empty() {
        lines.push(top.join(" · "));
    }
    lines
}

pub struct Contents<'a> {
    pub reading: Option<&'a Reading>,
    pub periods: &'a [Period],
    pub running: &'a Running,
    pub history_failed: bool,
    pub opens_at_login: bool,
}

pub fn fill(menu: &NSMenu, c: &Contents, target: &AnyObject, mtm: MainThreadMarker) {
    let (primary, secondary) = (NSColor::labelColor(), NSColor::secondaryLabelColor());
    menu.removeAllItems();
    menu.addItem(&info(&status(c.reading), &primary, mtm));
    if c.history_failed {
        menu.addItem(&info("History could not be saved", &primary, mtm));
    }
    if let Some(s) = c.running.simulators {
        let title = format!(
            "Shut Down {} (up {})",
            count(s.count, "Simulator"),
            duration(s.longest_secs)
        );
        menu.addItem(&button(
            &title,
            sel!(shutDownSimulators:),
            Some(target),
            mtm,
        ));
    }
    if !c.running.containers.is_empty() {
        let title = format!("Stop {}…", count(c.running.containers.len(), "Container"));
        menu.addItem(&button(&title, sel!(stopContainers:), Some(target), mtm));
    }
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    if c.periods.is_empty() {
        menu.addItem(&info("No drain recorded yet", &primary, mtm));
    }
    let dates = NSDateFormatter::new();
    dates.setDateStyle(NSDateFormatterStyle::ShortStyle);
    dates.setTimeStyle(NSDateFormatterStyle::ShortStyle);
    dates.setDoesRelativeDateFormatting(true);
    for period in c.periods.iter().rev().take(SHOWN) {
        let when =
            dates.stringFromDate(&NSDate::dateWithTimeIntervalSince1970(period.start as f64));
        for (i, line) in lines(period, &when.to_string()).iter().enumerate() {
            let color = if i == 0 { &primary } else { &secondary };
            menu.addItem(&info(line, color, mtm));
        }
    }
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    let login = button("Open at Login", sel!(toggleLogin:), Some(target), mtm);
    login.setState(if c.opens_at_login {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    });
    menu.addItem(&login);
    menu.addItem(&button("Quit", sel!(terminate:), None, mtm));
}

fn info(text: &str, color: &NSColor, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    // Enabled rows highlight and disabled rows are dimmed, so plain text needs its own view.
    let label = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    label.setFont(Some(&NSFont::menuFontOfSize(0.0)));
    label.setTextColor(Some(color));
    label.sizeToFit();
    let size = label.frame().size;
    label.setFrameOrigin(NSPoint::new(ROW_INSET, (ROW_HEIGHT - size.height) / 2.0));
    let row = NSView::initWithFrame(
        NSView::alloc(mtm),
        NSRect::new(
            NSPoint::ZERO,
            NSSize::new(size.width + ROW_INSET * 2.0, ROW_HEIGHT),
        ),
    );
    row.addSubview(&label);
    let item = NSMenuItem::new(mtm);
    item.setTitle(&NSString::from_str(text));
    item.setView(Some(&row));
    item
}

fn button(
    title: &str,
    action: Sel,
    target: Option<&AnyObject>,
    mtm: MainThreadMarker,
) -> Retained<NSMenuItem> {
    // SAFETY: every action takes one sender argument, and the app delegate outlives the menu.
    unsafe {
        let item = NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            Some(action),
            ns_string!(""),
        );
        item.setTarget(target);
        item
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::periods::{Kind, Watts};

    fn discharge() -> Period {
        Period {
            kind: Kind::Discharge,
            start: 0,
            end: 9180,
            start_pct: 75,
            end_pct: 32,
            awake_secs: 9180.0,
            asleep_secs: 0.0,
            watts: Some(Watts {
                value: 15.2,
                estimated: false,
            }),
            top: vec![
                ("WindowServer".into(), 17.1),
                ("Virtual machine".into(), 15.9),
                ("logd".into(), 0.4),
            ],
        }
    }

    fn reading(pct: u8, on_ac: bool) -> Reading {
        Reading {
            wall: 0,
            awake: 0.0,
            pct,
            on_ac,
            load_mw_sum: None,
            load_count: None,
            capacity_wh: None,
        }
    }

    #[test]
    fn formats_durations() {
        assert_eq!(duration(1), "1s");
        assert_eq!(duration(540), "9m");
        assert_eq!(duration(7200), "2h");
        assert_eq!(duration(9180), "2h 33m");
    }

    #[test]
    fn describes_a_discharge() {
        assert_eq!(
            lines(&discharge(), "Today at 09:48"),
            [
                "Today at 09:48   75% → 32%   2h 33m   15 W",
                "WindowServer 17% · Virtual machine 16%"
            ]
        );
    }

    #[test]
    fn marks_estimates_and_missing_figures() {
        let mut p = discharge();
        p.top.clear();
        p.watts = Some(Watts {
            value: 15.2,
            estimated: true,
        });
        assert_eq!(
            lines(&p, "Today at 09:48"),
            ["Today at 09:48   75% → 32%   2h 33m   ~15 W"]
        );
        p.watts = None;
        assert_eq!(
            lines(&p, "Today at 09:48"),
            ["Today at 09:48   75% → 32%   2h 33m"]
        );
    }

    #[test]
    fn shows_time_asleep() {
        let p = Period {
            asleep_secs: 7200.0,
            top: vec![],
            ..discharge()
        };
        assert_eq!(
            lines(&p, "Today at 09:48"),
            ["Today at 09:48   75% → 32%   2h 33m (2h asleep)   15 W"]
        );
    }

    #[test]
    fn describes_a_correction() {
        let p = Period {
            kind: Kind::Correction,
            start: 299,
            end: 301,
            start_pct: 16,
            end_pct: 9,
            watts: None,
            top: vec![],
            ..discharge()
        };
        assert_eq!(
            lines(&p, "Today at 09:48"),
            ["Today at 09:48   16% → 9%   2s   gauge correction"]
        );
    }

    #[test]
    fn shows_charge_or_no_battery() {
        assert_eq!(title(None), "–");
        assert_eq!(status(None), "No battery");
        assert_eq!(title(Some(&reading(32, false))), "32%");
        assert_eq!(status(Some(&reading(32, false))), "32%  on battery");
        assert_eq!(status(Some(&reading(32, true))), "32%  plugged in");
    }
}
