use std::collections::HashMap;
use std::io;
use std::process::{Command, Output};

#[derive(Clone, Debug, PartialEq)]
pub struct Proc {
    pub path: String,
    pub cpu_secs: f64,
}

pub type Snapshot = HashMap<i32, Proc>;

pub fn parse_ps(output: &str) -> Snapshot {
    output.lines().filter_map(parse_line).collect()
}

fn parse_line(line: &str) -> Option<(i32, Proc)> {
    let (pid, rest) = line.trim_start().split_once(' ')?;
    let (time, path) = rest.trim_start().split_once(' ')?;
    let cpu_secs = time.split(':').try_fold(0.0, |total, part| {
        part.parse::<f64>().ok().map(|n| total * 60.0 + n)
    })?;
    let path = path.trim().to_string();
    Some((pid.parse().ok()?, Proc { path, cpu_secs }))
}

pub fn display_name(path: &str) -> String {
    if path.contains("/CoreSimulator") {
        return "Simulator".to_string();
    }
    let mut parts = path.split('/');
    if let Some(app) = parts.find_map(|p| p.strip_suffix(".app")) {
        return app.to_string();
    }
    match path.rsplit('/').next().unwrap_or(path) {
        "com.apple.Virtualization.VirtualMachine" => "Virtual machine".to_string(),
        name => name.to_string(),
    }
}

pub fn top_users(prev: &Snapshot, now: &Snapshot, limit: usize) -> Vec<(String, f64)> {
    let mut totals: HashMap<String, f64> = HashMap::new();
    for (pid, proc) in now {
        let used = match prev.get(pid) {
            Some(old) if old.path == proc.path && old.cpu_secs <= proc.cpu_secs => {
                proc.cpu_secs - old.cpu_secs
            }
            _ => proc.cpu_secs,
        };
        if used > 0.0 {
            *totals.entry(display_name(&proc.path)).or_default() += used;
        }
    }
    ranked(totals, limit)
}

pub fn ranked(totals: HashMap<String, f64>, limit: usize) -> Vec<(String, f64)> {
    let mut rows: Vec<_> = totals.into_iter().collect();
    rows.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    rows.truncate(limit);
    rows
}

pub fn snapshot() -> io::Result<Snapshot> {
    let out = Command::new("/bin/ps")
        .args(["-Axo", "pid=,time=,comm="])
        .output()?;
    from_output(&out)
}

fn from_output(out: &Output) -> io::Result<Snapshot> {
    let snapshot = parse_ps(&String::from_utf8_lossy(&out.stdout));
    if out.status.success() && !snapshot.is_empty() {
        Ok(snapshot)
    } else {
        Err(io::Error::other("ps gave no usable output"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    fn snap(rows: &[(i32, &str, f64)]) -> Snapshot {
        rows.iter()
            .map(|&(pid, path, cpu_secs)| {
                let path = path.to_string();
                (pid, Proc { path, cpu_secs })
            })
            .collect()
    }

    #[test]
    fn parses_long_times_and_spaces() {
        let s = parse_ps(
            "  416 1242:09.09 /A/Foo Bar.app/Contents/MacOS/Foo Bar\n\
             7 1:02:03.50 /bin/x\n\
             broken\n\
             8 nonsense /bin/y\n\
             9 0:01.00\n",
        );
        assert_eq!(s.len(), 2);
        assert_eq!(s[&416].path, "/A/Foo Bar.app/Contents/MacOS/Foo Bar");
        assert!((s[&416].cpu_secs - 74529.09).abs() < 1e-6);
        assert!((s[&7].cpu_secs - 3723.5).abs() < 1e-6);
    }

    #[test]
    fn groups_helpers_by_outer_app() {
        let helper = "/Applications/X.app/Contents/Frameworks/X Helper.app/Contents/MacOS/X Helper";
        assert_eq!(display_name(helper), "X");
        assert_eq!(display_name("/usr/libexec/logd"), "logd");
        assert_eq!(
            display_name("/S/V.xpc/Contents/MacOS/com.apple.Virtualization.VirtualMachine"),
            "Virtual machine"
        );
        for path in [
            "/L/CoreSimulator/Devices/1/data/Containers/Bundle/Application/2/Some.app/Some",
            "/L/CoreSimulator.framework/Versions/A/XPCServices/SimMetalHost.xpc/SimMetalHost",
            "/X/Simulator.app/Contents/MacOS/Simulator",
        ] {
            assert_eq!(display_name(path), "Simulator");
        }
    }

    #[test]
    fn reused_pid_counts_as_new() {
        let prev = snap(&[(1, "/bin/a", 50.0), (2, "/bin/b", 50.0)]);
        let now = snap(&[(1, "/bin/c", 60.0), (2, "/bin/b", 2.0)]);
        assert_eq!(
            top_users(&prev, &now, 5),
            [("c".to_string(), 60.0), ("b".to_string(), 2.0)]
        );
    }

    #[test]
    fn top_users_sums_groups_and_limits() {
        let prev = snap(&[
            (1, "/A/X.app/Contents/MacOS/X", 1.0),
            (2, "/A/X.app/Contents/Helpers/h", 1.0),
            (3, "/bin/a", 0.0),
            (4, "/bin/idle", 9.0),
            (5, "/bin/b", 0.0),
        ]);
        let now = snap(&[
            (1, "/A/X.app/Contents/MacOS/X", 4.0),
            (2, "/A/X.app/Contents/Helpers/h", 5.0),
            (3, "/bin/a", 6.0),
            (4, "/bin/idle", 9.0),
            (5, "/bin/b", 1.0),
        ]);
        let x = ("X".to_string(), 7.0);
        let a = ("a".to_string(), 6.0);
        let b = ("b".to_string(), 1.0);
        assert_eq!(top_users(&prev, &now, 2), [x.clone(), a.clone()]);
        assert_eq!(top_users(&prev, &now, 5), [x, a, b]);
    }

    #[test]
    fn failed_or_empty_output_is_an_error() {
        let output = |status, stdout: &str| Output {
            status: ExitStatus::from_raw(status),
            stdout: stdout.into(),
            stderr: vec![],
        };
        assert!(from_output(&output(9, "1 0:01.00 /bin/a\n")).is_err());
        assert!(from_output(&output(0, "")).is_err());
        assert!(from_output(&output(0, "1 0:01.00 /bin/a\n")).is_ok());
    }
}
