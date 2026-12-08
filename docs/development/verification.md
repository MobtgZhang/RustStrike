# Verification and Build

Run the focused workspace gates before a change is submitted.

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo check --locked --workspace
cargo bench --locked -p ruststrike-gameplay --bench simulation
```

The benchmark reports server tick percentiles, observation and serialization time, map loading, and maximum observation size. The client `--metrics frames.csv` export includes frame intervals, resolution, server tick, visible players, local position, and input acknowledgment latency. The server `--metrics metrics.jsonl` export includes tick timing, connections, inputs, maximum snapshot size, and per-session traffic. Unix memory can be measured with `/usr/bin/time -v`.

## Runtime Smoke Tests

Run the production SDK protocol against an isolated server.

```sh
cargo run --locked -p ruststrike-api --example online_peer -- --local
cargo run --locked -p ruststrike-server -- --config configs/server.toml --check-config
```

Run the Vulkan presentation and resize test under Xvfb. Clear Wayland variables when Xvfb is used.

```sh
xvfb-run -a env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET \
  cargo run --locked -p ruststrike-client -- --mute --validation --smoke-frames 40 --smoke-resize
```

Set `VK_DRIVER_FILES` to Mesa lavapipe's ICD file for software rendering. Set `VK_LAYER_VALIDATE_SYNC=1` when the synchronization validation layer is installed. CI runs the Linux presentation test and the Windows and macOS build matrix.

Use the seeded skirmish smoke run to exercise bot movement, rendering, and combat. The metrics CSV records bot visibility and local health. The smoke flag runs the simulation without mouse capture.

```sh
xvfb-run -a env -u WAYLAND_DISPLAY -u WAYLAND_SOCKET \
  cargo run --locked -p ruststrike-client -- --bots 4 --seed 4 --mute --validation \
  --smoke-frames 420 --smoke-resize --metrics skirmish-frames.csv
```

## Load Test

Use Python 3.11 or later. The script starts a dedicated server, connects eight loopback clients, submits 4,800 inputs over 900 ticks, and verifies acknowledgments and final metrics.

```sh
cargo build --locked --release -p ruststrike-server
python3 scripts/verify_load.py target/release/ruststrike-server
```

## Package Test

Use Python 3.12 or later. Build and package twice with the same inputs. The verifier compares archive bytes, checks every packaged notice, extracts into a temporary directory, validates the client version, runs server preflight, and starts the extracted server for eight ticks.

```sh
cargo build --locked --release --workspace
python3 scripts/package.py linux-x86_64 --output target/ruststrike-linux-x86_64.tar.gz
python3 scripts/package.py linux-x86_64 --output target/ruststrike-linux-x86_64-repeat.tar.gz
python3 scripts/verify_package.py target/ruststrike-linux-x86_64.tar.gz target/ruststrike-linux-x86_64-repeat.tar.gz
```

The package includes the client, server, maps, configuration, documentation, dependency inventory, and third-party notices. macOS archives remain blocked from public distribution until the notices for `block 0.1.6`, `dispatch 0.2.0`, and `malloc_buf 0.0.6` are reconciled with the exact redistributed source.

## Recorded Linux Evidence

On December 8, 2026, the local Linux x86-64 host used an Intel Core i5-10505, Mesa lavapipe, and Xvfb.

- Validation layers passed a 40-frame presentation run. Swapchain recreation produced a 960 × 600 surface. Training included keyboard and mouse movement and jumping.
- The extracted client completed 40 frames under Wayland with Intel UHD Graphics 630. Native presentation and resize passed without synchronization validation errors.
- Two Vulkan clients joined one server, moved, and observed one another. The authoritative replay recorded two damage events, one elimination, and a `Finished` event. The Vulkan client loaded the recording and verified pause, forward seek, and reverse seek.
- A network namespace injected one-way 55 ms delay, 12 ms jitter, and configured 2% packet loss. The run dropped 69 packets. Both graphical clients received acknowledgments and completed a recorded round. The smoothed input acknowledgment peak was approximately 163 ms and the server completed 658 ticks without an overrun.
- An eight-player local benchmark measured tick p50/p95/p99 of 2.018/2.659/6.244 microseconds. Eight-player observation encoding measured 17.579/32.354/73.510 microseconds. Map loading took 258 microseconds and the largest encoded observation was 842 bytes.
- Eight loopback protocol clients submitted 4,800 inputs over 900 ticks. All clients received acknowledgment sequence 600. Tick overruns were 0, maximum tick duration was 0.403 ms, maximum snapshot payload was 1,013 bytes, and peak RSS was 5,128 KiB.
- The software-driver archive smoke test measured frame interval p50/p95/p99 of 8.440/13.700/85.436 ms and peak RSS of 128,404 KiB. The interval includes initial presentation and resize work.
- A packaged server applied the sample WASM module's score limit of 2. A loop module exhausted fuel and fell back to the TOML score limit of 5. Both runs wrote eight ticks of replay with Unix file mode `0600`.
- Cross-target `cargo check --locked --workspace --all-targets` passed for `x86_64-pc-windows-msvc` and `aarch64-apple-darwin`. Native platform linking, graphics runtime tests, and the macOS dependency notice review remain pending.
- `cargo-audit 0.23.0` scanned the lockfile with the current RustSec database and reported no advisories. This covers recorded advisories. Public deployment still requires transport protection, abuse controls, and an independent capacity review.

The follow-up candidate passed all 19 tests, strict Clippy, both cross-target checks, and the RustSec scan with warnings denied. The updated Vulkan pipelines passed 40-frame presentation and 960 × 600 resize on native Wayland and on lavapipe under Xvfb. The repeat eight-client load run acknowledged all 4,800 inputs over 900 ticks, with zero tick overruns, one schedule reset, and a maximum tick duration of 1.273 ms. The local WASM preflight accepted the sample score override and rejected an out-of-fuel module; normal startup used the configured fallback and finalized an eight-tick replay.

The expanded Furnace Quay candidate passed 26 workspace tests, strict Clippy, formatting, and asset validation for all three maps. The four-bot, seed-4 skirmish presented 420 frames with Vulkan validation on Xvfb/lavapipe and resized from 1280 × 800 to 960 × 600 without validation errors. The metrics recorded four visible opponents at peak and the local player returning from 0 to 100 health. The simulation tests independently verify that eliminated bots wait three seconds and choose another clear spawn.
