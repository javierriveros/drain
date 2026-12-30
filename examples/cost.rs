use drain::recorder::Recorder;
use drain::{power, process};

fn cpu_secs() -> f64 {
    [libc::RUSAGE_SELF, libc::RUSAGE_CHILDREN]
        .into_iter()
        .map(|who| {
            // SAFETY: a zeroed rusage is valid, and getrusage only writes to it.
            let usage = unsafe {
                let mut usage: libc::rusage = std::mem::zeroed();
                libc::getrusage(who, &mut usage);
                usage
            };
            let secs = |t: libc::timeval| t.tv_sec as f64 + t.tv_usec as f64 / 1e6;
            secs(usage.ru_utime) + secs(usage.ru_stime)
        })
        .sum()
}

fn main() {
    const RUNS: u32 = 20;
    let Some(mut reading) = power::read() else {
        return println!("No battery");
    };
    let mut recorder = Recorder::default();
    let start = cpu_secs();
    for i in 0..RUNS {
        power::read();
        reading.pct = (i % 2) as u8;
        reading.on_ac = false;
        recorder.observe(reading, || process::snapshot().ok());
    }
    let recorded = (cpu_secs() - start) / f64::from(RUNS);
    let start = cpu_secs();
    for _ in 0..RUNS {
        power::read();
    }
    let idle = (cpu_secs() - start) / f64::from(RUNS);
    println!("CPU per recorded change: {:.1} ms", recorded * 1e3);
    println!("CPU per ignored wake-up: {:.2} ms", idle * 1e3);
}
