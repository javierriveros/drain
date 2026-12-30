# Drain

A tiny macOS menu bar app that explains battery drops: when they happened, how long they took, how much power was used and which processes were busy. It also spots sudden drops that are only the battery gauge correcting itself.

```
Today, 10:03   75% → 32%   2h 33m   15 W
WindowServer 17% · Virtual machine 16% · Brave Browser 13%
Today, 12:43   16% → 9%   2s   gauge correction
```

There is no polling timer: macOS wakes it when the battery changes. Each recorded change costs about 20 ms of CPU on an M4 Max, and the app uses about 14 MB of memory.

It also helps you save power. When simulators or containers are still running, the menu offers to stop them. Drain mentions them when you unplug, at most once an hour, and when the battery drains quickly. It never stops anything by itself.

## Install

Needs Apple Silicon, macOS 14 and Rust 1.92 or later.

```sh
scripts/bundle.sh
cp -R dist/Drain.app /Applications/
open /Applications/Drain.app
```

The script signs with your Apple Development certificate if you have one. Without it, macOS blocks the app's notifications.

## Good to know

- Process figures are percentages of one CPU core, not shares of the battery. Screen and GPU power are not attributed.
- `~` marks estimated watts.
- Processes that start and exit between two battery changes are missed, and `kernel_task` is never listed.
- Process use is not recorded while plugged in.
- Containers are found through the local Docker socket, so any engine that provides one works.
- History stays on your Mac, in `~/Library/Application Support/Drain/`, for 30 days.

## Development

```sh
cargo test
cargo run -- --once                  # print one battery reading
cargo run --release --example cost   # measure CPU per wake-up
```

## License

[MIT](LICENSE)
