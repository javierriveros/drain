# Drain

A macOS menu bar app that explains battery drops: when they happened, how long they took, how much power was used and which processes were busy. It also tells you when a sudden drop was only the battery gauge correcting itself.

It has no polling timer. macOS wakes it when the battery changes.

## Build and install

Needs Rust 1.92 or later, on Apple Silicon.

```sh
scripts/bundle.sh
cp -R dist/Drain.app /Applications/
open /Applications/Drain.app
```

The script signs with your Apple Development certificate if you have one. Without it the app still works, but macOS blocks its notifications.

Turn on **Open at Login** from the menu if you want it. The first alert asks for notification permission.

## Development

```sh
cargo test
cargo run -- --once                    # print one battery reading
cargo run --release --example cost     # CPU used per wake-up
```

Measured on an M4 Max: about 20 ms of CPU per recorded battery change, counting `ps`, 0.05 ms per ignored wake-up, and about 14 MB of memory.

## Data

Everything stays in `~/Library/Application Support/Drain/history.jsonl`. Entries older than 30 days are removed at launch.

To remove the app, turn off Open at Login, quit, then delete `Drain.app` and that folder.

## What the figures mean

- Percentages are of one CPU core while the Mac was awake. They are not each app's share of the battery.
- `~` marks watts estimated from the charge used, because macOS had no fresh power totals.
- A gauge correction is a drop of 3 or more points within a minute that would need over 150 W, after allowing for time asleep.

## Limits

- Screen and GPU power are not attributed to anything.
- Processes that start and exit between two battery changes are missed.
- `kernel_task` is not reported by `ps`, so it never appears.
- Process use is not recorded while plugged in, and nothing is recorded while the app is closed.
