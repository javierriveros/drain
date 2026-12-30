use crate::recorder::Sample;
use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::PathBuf;

const KEEP_SECS: i64 = 30 * 24 * 60 * 60;

pub struct History {
    path: PathBuf,
}

impl History {
    pub fn open(path: PathBuf, now: i64) -> io::Result<Self> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let history = Self { path };
        let before = history.read()?;
        let mut after = String::new();
        for sample in parse(&before).filter(|s| now - s.wall <= KEEP_SECS) {
            after.push_str(&line(&sample)?);
        }
        if after != before {
            let temp = history.path.with_extension("tmp");
            fs::write(&temp, after)?;
            fs::rename(temp, &history.path)?;
        }
        Ok(history)
    }

    pub fn append(&self, sample: &Sample) -> io::Result<()> {
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?
            .write_all(line(sample)?.as_bytes())
    }

    pub fn load(&self) -> io::Result<Vec<Sample>> {
        Ok(parse(&self.read()?).collect())
    }

    fn read(&self) -> io::Result<String> {
        match fs::read(&self.path) {
            Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(e),
        }
    }
}

fn parse(text: &str) -> impl Iterator<Item = Sample> {
    text.lines().filter_map(|l| serde_json::from_str(l).ok())
}

fn line(sample: &Sample) -> io::Result<String> {
    Ok(serde_json::to_string(sample)? + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const NOW: i64 = 1_800_000_000;
    const KEEP: i64 = 30 * 24 * 60 * 60;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = format!("drain-{name}-{}", std::process::id());
            Self(std::env::temp_dir().join(dir))
        }
        fn file(&self) -> PathBuf {
            self.0.join("nested/history.jsonl")
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn sample(wall: i64) -> Sample {
        Sample {
            wall,
            awake: 12.5,
            prev_seen: wall - 1,
            pct: 50,
            on_ac: false,
            launch: false,
            load_mw_sum: Some(9_000_000_000),
            load_count: None,
            capacity_wh: Some(90.25),
            top: vec![("App “x”".to_string(), 1.5)],
        }
    }

    #[test]
    fn append_then_load_round_trips() {
        let dir = Folder::new("round-trip");
        let h = History::open(dir.file(), NOW).unwrap();
        assert_eq!(h.load().unwrap(), []);
        h.append(&sample(NOW)).unwrap();
        h.append(&sample(NOW + 1)).unwrap();
        assert_eq!(h.load().unwrap(), [sample(NOW), sample(NOW + 1)]);
    }

    #[test]
    fn cut_off_last_line_is_skipped() {
        let dir = Folder::new("cut-off");
        let h = History::open(dir.file(), NOW).unwrap();
        h.append(&sample(NOW)).unwrap();
        let mut bytes = fs::read(dir.file()).unwrap();
        bytes.extend_from_slice(b"{\"wall\":18000\xe2\x80");
        fs::write(dir.file(), bytes).unwrap();
        assert_eq!(h.load().unwrap(), [sample(NOW)]);

        let h = History::open(dir.file(), NOW).unwrap();
        h.append(&sample(NOW + 1)).unwrap();
        assert_eq!(h.load().unwrap(), [sample(NOW), sample(NOW + 1)]);
    }

    #[test]
    fn open_drops_entries_older_than_30_days() {
        let dir = Folder::new("old");
        let h = History::open(dir.file(), NOW).unwrap();
        h.append(&sample(NOW - KEEP - 1)).unwrap();
        h.append(&sample(NOW - KEEP)).unwrap();
        let h = History::open(dir.file(), NOW).unwrap();
        assert_eq!(h.load().unwrap(), [sample(NOW - KEEP)]);
    }
}
