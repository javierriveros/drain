# Drain: design

Status: built.

## Intent

A macOS menu bar app that explains battery drops after the fact: when the charge fell, how long it took, how much power was used, and which processes were busy. It exists because macOS logs too little to answer that later.

Decided by the user: written in Rust, native menu bar app, as fast as possible, lowest possible battery use. Everything else here is a proposal.

## Goals

- Sleep until macOS reports a battery change. No polling timer.
- Show discharge periods with start and end charge, duration, average watts and top processes.
- Tell gauge corrections apart from real drain.

## Non-goals

- Live meters (iStat Menus covers these), charts, settings screen, sync, telemetry, App Store release, Intel support.
- Exact watts per app, or the screen's share of power.

## Approaches considered

- **Recorder plus terminal command:** lowest cost, but no visible app.
- **Native menu bar app (chosen by the user):** nearly the same idle cost, at the price of more AppKit code in Rust.
- **Tauri window:** easiest to style, but loads a browser engine.

## How it works

One process on the main thread, with no async runtime.

1. **Wake:** `IOPSNotificationCreateRunLoopSource` calls back when power source data changes. If neither the percentage nor AC/battery state changed, return immediately.
2. **Sample on battery:** read `AppleSmartBattery` from IOKit and run `/bin/ps -Axo pid=,time=,comm=` once. `ps` is setuid root, so it sees system processes without the app needing admin rights. Measured at about 0.035 s of CPU with roughly 800 processes.
3. **Sample while charging:** record the charge only and skip `ps`. The first sample after unplugging sets a new process baseline.
4. **Attribute:** subtract the previous CPU times per process and keep the top 5. A reused PID (different name, or CPU time that went down) counts as new.
5. **Store:** append one JSON line to `~/Library/Application Support/Drain/history.jsonl`. On launch, drop entries older than 30 days.
6. **Draw:** update the icon only when the percentage changes, and build the menu only when it is opened.

### Watts

Average watts come from the change in `AccumulatedSystemLoad` divided by the change in `SystemLoadAccumulatorCount`. These are undocumented, so if they are missing or go backwards, estimate from the charge used and mark the figure `~`.

### Sleep

Compare wall-clock time with `CLOCK_UPTIME_RAW`, which stops during sleep. Show time asleep separately and exclude it from process percentages.

### Gauge corrections

Merge drops that happen within 60 seconds. If the total is at least 3 points and would need more than 150 W, label it a gauge correction and leave it out of the watts figure.

### Alerts

- A gauge correction happened.
- Drain averaged over 35 W for at least 10 minutes. At most once per discharge.

If notification permission is denied, the entry still appears in the menu.

## Menu

```
32%  on battery
75% → 32%   2h 33m   15 W
    WindowServer 17% · Docker 16% · T3 Code 15%
16% → 9%    1s   gauge correction
Open at Login  ✓
Quit
```

It shows the 10 most recent periods. Percentages are of one CPU core. Helper processes are grouped under their app by bundle path. Docker's VM appears as "Virtual machine" unless the owner can be identified.

## Dependencies

`objc2` with its AppKit, IOKit, UserNotifications and ServiceManagement bindings, plus `serde_json`. No database: the history is small and only appended to.

## Known limits

- Processes that start and exit between two samples are missed.
- CPU use is not energy use: GPU and screen power are not attributed.
- Nothing is recorded while the app is not running.

## Done when

- Unit tests cover process differences, PID reuse, sleep, discharge periods, missing telemetry and gauge corrections, including the 16 → 10 → 9 case.
- One hour on battery uses under 1 s of CPU, counting `ps`, and under 30 MB of memory. At 17 changes an hour `ps` alone is about 0.6 s, so this is tight. If it misses, sample processes every second percentage change.
- The menu, both alerts and Open at Login are checked in the real app bundle, signed locally.

## Left to the builder

Module layout, icon drawing, exact JSON fields and the bundling script.

## Addition: still running suggestions and named alerts

- The menu offers **Shut Down Simulators** (one click) and **Stop Containers…** (lists them and asks first). Nothing is stopped automatically.
- Simulators are found with one `ps` call and containers through the local Docker socket, with a 250 ms limit so a stuck engine cannot freeze the menu.
- These checks run only when the menu opens, on unplugging and with a high-drain alert. The unplug reminder appears at most once an hour.
- High-drain alerts name the busiest app by CPU over the last 10 minutes, leaving out WindowServer, plus anything still running.
