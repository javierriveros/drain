use serde::Deserialize;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

const LIST_TIMEOUT: Duration = Duration::from_millis(250);
const STOP_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Simulators {
    pub count: usize,
    pub longest_secs: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Container {
    pub id: String,
    pub name: String,
}

#[derive(Default)]
pub struct Running {
    pub simulators: Option<Simulators>,
    pub containers: Vec<Container>,
    socket: PathBuf,
}

impl Running {
    pub fn detect() -> Self {
        let simulators = Command::new("/bin/ps")
            .args(["-Axo", "etime=,comm="])
            .output()
            .ok()
            .and_then(|out| parse_simulators(&String::from_utf8_lossy(&out.stdout)));
        let (socket, containers) = sockets()
            .into_iter()
            .find_map(|path| list_containers(&path).ok().map(|found| (path, found)))
            .unwrap_or_default();
        Self {
            simulators,
            containers,
            socket,
        }
    }

    pub fn summary(&self) -> Option<String> {
        let mut parts = Vec::new();
        if let Some(s) = self.simulators {
            parts.push(count(s.count, "simulator"));
        }
        if !self.containers.is_empty() {
            parts.push(count(self.containers.len(), "container"));
        }
        (!parts.is_empty()).then(|| parts.join(" and "))
    }

    /// Returns how many containers could not be stopped.
    pub fn stop_containers(&self) -> usize {
        stop_all(&self.socket, &self.containers)
    }
}

pub fn shut_down_simulators() -> bool {
    Command::new("/usr/bin/xcrun")
        .args(["simctl", "shutdown", "all"])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

pub fn count(n: usize, noun: &str) -> String {
    format!("{n} {noun}{}", if n == 1 { "" } else { "s" })
}

fn parse_simulators(ps: &str) -> Option<Simulators> {
    let ages: Vec<_> = ps
        .lines()
        .filter_map(|line| line.trim_start().split_once(' '))
        .filter(|(_, path)| path.trim().rsplit('/').next() == Some("launchd_sim"))
        .filter_map(|(etime, _)| elapsed_secs(etime))
        .collect();
    Some(Simulators {
        count: ages.len(),
        longest_secs: ages.into_iter().max()?,
    })
}

fn elapsed_secs(etime: &str) -> Option<i64> {
    let (days, time) = etime.split_once('-').unwrap_or(("0", etime));
    let secs = time.split(':').try_fold(0, |total, part| {
        part.parse::<i64>().ok().map(|n| total * 60 + n)
    })?;
    Some(days.parse::<i64>().ok()? * 86_400 + secs)
}

fn sockets() -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::from("/var/run/docker.sock")];
    paths.extend(std::env::home_dir().map(|home| home.join(".docker/run/docker.sock")));
    paths
}

fn list_containers(socket: &Path) -> io::Result<Vec<Container>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct Entry {
        id: String,
        names: Vec<String>,
    }
    let body = request(socket, "GET /containers/json", LIST_TIMEOUT)?;
    let entries: Vec<Entry> = serde_json::from_str(&body)?;
    Ok(entries
        .into_iter()
        .map(|e| Container {
            name: e
                .names
                .first()
                .map_or(e.id.as_str(), |n| n.trim_start_matches('/'))
                .to_string(),
            id: e.id,
        })
        .collect())
}

fn stop_all(socket: &Path, containers: &[Container]) -> usize {
    thread::scope(|scope| {
        let stops: Vec<_> = containers
            .iter()
            .map(|c| {
                let call = format!("POST /containers/{}/stop", c.id);
                scope.spawn(move || request(socket, &call, STOP_TIMEOUT).is_ok())
            })
            .collect();
        stops
            .into_iter()
            .filter_map(|stop| stop.join().ok())
            .filter(|stopped| !stopped)
            .count()
    })
}

fn request(socket: &Path, call: &str, timeout: Duration) -> io::Result<String> {
    let mut stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    // HTTP/1.0 makes the engine close the connection instead of sending chunks.
    write!(stream, "{call} HTTP/1.0\r\nHost: docker\r\n\r\n")?;
    let mut reply = String::new();
    stream.read_to_string(&mut reply)?;
    let status = reply.split(' ').nth(1).unwrap_or_default();
    if !status.starts_with('2') && status != "304" {
        return Err(io::Error::other(format!("engine replied {status}")));
    }
    let body = reply.split_once("\r\n\r\n").map_or("", |(_, body)| body);
    Ok(body.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::net::UnixListener;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn socket(name: &str) -> PathBuf {
        let path = PathBuf::from(format!("/tmp/drain-{name}-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    fn serve(path: &Path, replies: Vec<&'static str>) -> mpsc::Receiver<String> {
        let listener = UnixListener::bind(path).unwrap();
        let (sent, seen) = mpsc::channel();
        std::thread::spawn(move || {
            for reply in replies {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0; 1024];
                let n = stream.read(&mut buf).unwrap();
                let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                sent.send(request.lines().next().unwrap().to_string())
                    .unwrap();
                stream.write_all(reply.as_bytes()).unwrap();
            }
        });
        seen
    }

    fn container(id: &str, name: &str) -> Container {
        Container {
            id: id.into(),
            name: name.into(),
        }
    }

    #[test]
    fn finds_booted_simulators() {
        let ps = "   01:05 launchd_sim\n\
                  21:50:33 /R/iOS 26.5.simruntime/Contents/Resources/RuntimeRoot/sbin/launchd_sim\n\
                  09-00:19:32 /sbin/launchd\n";
        assert_eq!(
            parse_simulators(ps),
            Some(Simulators {
                count: 2,
                longest_secs: 78_633
            })
        );
        assert_eq!(parse_simulators("01-00:00:01 /sbin/launchd\n"), None);
        assert_eq!(
            parse_simulators("01-00:00:01 /x/launchd_sim\n")
                .unwrap()
                .longest_secs,
            86_401
        );
    }

    #[test]
    fn lists_running_containers() {
        let path = socket("list");
        let seen = serve(
            &path,
            vec![
                "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n\
                 [{\"Id\":\"a1\",\"Names\":[\"/db\"]},{\"Id\":\"b2\",\"Names\":[]}]",
            ],
        );
        assert_eq!(
            list_containers(&path).unwrap(),
            [container("a1", "db"), container("b2", "b2")]
        );
        assert_eq!(seen.recv().unwrap(), "GET /containers/json HTTP/1.0");
    }

    #[test]
    fn engine_errors_are_errors() {
        let path = socket("error");
        serve(&path, vec!["HTTP/1.1 500 Oops\r\n\r\n[]"]);
        assert!(list_containers(&path).is_err());
        assert!(list_containers(Path::new("/tmp/drain-missing.sock")).is_err());
    }

    #[test]
    fn a_stuck_engine_does_not_block_the_menu() {
        let path = socket("stuck");
        let _listener = UnixListener::bind(&path).unwrap();
        let start = Instant::now();
        assert!(list_containers(&path).is_err());
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn stops_only_the_given_containers_and_counts_failures() {
        let path = socket("stop");
        let seen = serve(
            &path,
            vec![
                "HTTP/1.1 204 No Content\r\n\r\n",
                "HTTP/1.1 304 Not Modified\r\n\r\n",
                "HTTP/1.1 500 Oops\r\n\r\n",
            ],
        );
        let all = [
            container("a", "a"),
            container("b", "b"),
            container("c", "c"),
        ];
        assert_eq!(stop_all(&path, &all), 1);
        let mut requests: Vec<_> = seen.iter().take(3).collect();
        requests.sort();
        assert_eq!(
            requests,
            [
                "POST /containers/a/stop HTTP/1.0",
                "POST /containers/b/stop HTTP/1.0",
                "POST /containers/c/stop HTTP/1.0"
            ]
        );
    }

    #[test]
    fn summarises_what_is_running() {
        let mut running = Running::default();
        assert_eq!(running.summary(), None);
        running.containers = vec![container("a", "a")];
        assert_eq!(running.summary().unwrap(), "1 container");
        running.simulators = Some(Simulators {
            count: 2,
            longest_secs: 5,
        });
        assert_eq!(running.summary().unwrap(), "2 simulators and 1 container");
        running.containers.clear();
        assert_eq!(running.summary().unwrap(), "2 simulators");
    }

    #[test]
    fn looks_for_the_standard_socket_first() {
        assert_eq!(sockets()[0], Path::new("/var/run/docker.sock"));
    }
}
