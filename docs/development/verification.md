# Verification and Build

Run the focused workspace gates before a change is submitted.

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo check --locked --workspace
cargo bench --locked -p ruststrike-gameplay --bench simulation
```

The benchmark reports server tick percentiles, observation and serialization time, map loading, and maximum observation size. The client `--metrics frames.csv` export includes frame intervals, resolution, server tick, visible players, local position, and input acknowledgment latency. The server `--metrics metrics.jsonl` export includes tick timing, connections, inputs, maximum snapshot size, and per-session traffic. Tick work percentiles use 100 µs histogram buckets, with the estimates bounded by the maximum observed tick work. Map rotation resets the histogram. Unix memory can be measured with `/usr/bin/time -v`.

## Combat regression suite

Use matching v2 clients and servers. Earlier v1 compatibility and latency figures below describe historical builds.

On December 23, 2026, the suite checked 600 Furnace Quay simulation steps and 1,000 seeded opening shots at a target moving laterally at 6.8 m/s at 30 m. All samples matched the current observation and all opening shots hit. On Breakwater, six seeds ran for 3,600 ticks each with four and eight bots. The longest route stalls were one and seven ticks respectively. The test excludes guards without a route. The isolated near-range tests use stationary targets. All three difficulties hit every opening shot at 8 and 16 m in those tests.

```sh
cargo test --locked -p ruststrike-gameplay -p ruststrike-client --no-default-features -- --nocapture
cargo test --locked -p ruststrike-api --test net_loopback moving_target_latency_baseline -- --ignored --nocapture
```

The second command delays submission by 80 ms. The test compares the authoritative hit and sample tick with an offline branch. For graphics tests request 1, 2 or 4 samples via `RUSTSTRIKE_MSAA` and check the selected count in the log. The offline press metric covers application receipt through presentation submission.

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

Use Python 3.11 or later. The script discovers the map's advertised player limit, fills every slot, and verifies that an extra join is rejected. Each client offers 600 inputs at 60 Hz by default. The verifier checks final acknowledgments and server metrics. An acknowledgment can advance past inputs superseded before the next tick.

```sh
cargo build --locked --release -p ruststrike-server
for arena in switchyard relay-9 furnace-quay breakwater-terminal; do
  python3 scripts/verify_load.py target/release/ruststrike-server --map "assets/maps/$arena.toml"
done
python3 scripts/verify_load.py target/release/ruststrike-server \
  --map assets/maps/breakwater-terminal.toml --relay-control --inputs 10800
```

The relay load uses the same movement workload with relay rules enabled. The two-peer relay regression exercises objective interactions and round outcomes.

## P0 Qualification

These measurements were recorded on December 8, 2026 on Linux x86-64 with an Intel Core i5-10505. The load generator and server ran on the same host. The 32-socket cap is distinct from the number of playable slots exercised below. Every row reached its advertised player count, rejected one extra join, and acknowledged each player's final input sequence.

| Map and condition | Players | Input phase | ACK p50/p95/p99 (ms) | Tick overruns |
| --- | ---: | ---: | ---: | ---: |
| Switchyard, debug loopback | 4 | 10 s | 15 / 16 / 16 | 0 |
| Relay 9, debug loopback | 8 | 10 s | 16 / 19 / 21 | 0 |
| Furnace Quay, release loopback | 16 | 20 s | 14 / 20 / 22 | 0 |
| Breakwater Terminal, debug loopback | 16 | 10 s | 15 / 21 / 22 | 0 |
| Breakwater Terminal, debug, 45 ± 5 ms one-way delay | 16 | 10 s | 106 / 114 / 117 | 0 |
| Breakwater Terminal, release, 2 ms one-way delay | 16 | 120 s | 23 / 26 / 30 | 0 |
| Breakwater Terminal relay, release, 2 ms one-way delay and 0.25% configured loss | 16 | 180 s | 19 / 24 / 27 | 0 |
| Breakwater Terminal relay, release loopback with tick profiling | 16 | 120 s | 10 / 15 / 17 | 0 |

The 120-second elimination run received 115,200 inputs, superseded 8,482 before simulation, and generated 115,232 snapshots with zero snapshot supersessions or event-backlog disconnects. Maximum tick work was 8.05 ms. Application frames totaled 24.95 MB read and 120.18 MB written. The 180-second relay run accepted 172,800 inputs and superseded 457 before simulation. Maximum tick work was 8.39 ms, with zero snapshot supersessions or event-backlog disconnects. Application frames totaled 37.44 MB read and 199.88 MB written. The server's resident memory stayed at 5,796 KiB in samples taken approximately every five seconds. The isolated loopback queue reported 903 drops. The busiest debug runs reported 48 overruns on Furnace Quay and 66 in a 60-second Breakwater soak run during a concurrent build.

A separate Breakwater relay soak held 16 loopback players for 3,600.04 seconds. The release server completed 216,300 ticks with three overruns, 26.62 ms maximum tick work, zero schedule resets, and zero event-backlog disconnects. It accepted 3,456,000 inputs and the verifier observed 3,454,977 acknowledgments, including every final sequence. ACK p50/p95/p99 was 15/21/23 ms. Server RSS peaked at 5,772 KiB across 721 samples. The physical LAN workload remains open.

The tick-profiling relay run measured work p50/p95/p99 of 1.30/6.40/7.00 ms over 7,500 ticks, with 7.61 ms maximum work and zero schedule resets. The verifier observed 115,195 input acknowledgments including every final sequence. It recorded 5 superseded inputs and 15 superseded snapshots, zero event-backlog disconnects, a 1,814-byte maximum snapshot, 24.95 MB read, 132.42 MB written, and 5,828 KiB peak server RSS.

The Vulkan operation and both authored previews each presented 40 frames, resized to 960 × 600, and passed validation under Xvfb/lavapipe. Frame-interval p50/p95/p99 was 36.1/42.5/131.0 ms for operation, 25.9/38.6/39.3 ms for Breakwater preview, and 25.8/34.7/37.3 ms for Furnace preview. The intervals include startup and resize. A new two-spawn Signal Court test arena and animated prop passed the same preview using only TOML inputs. Keyboard-driven testing entered the operation from the title screen, started simulation, opened pause, and returned to title. SDK relay matches verify both captures, a next-round role change, rejoin, and agreement between client results, metrics, and replay. Human match and route playtests remain open.

An additional Vulkan run used the title menu to discover and join a short Breakwater relay match against a protocol peer. The results screen showed both players and the authoritative winner after expiry. The results menu opened the finalized format-v2 replay with the current arena selected, and the client paused and sought the recording before returning to the title screen. Vulkan synchronization validation reported no errors.

The graphical client built from `5c72bb1` and the P0 client joined the same P0 elimination server over wire v1. Each recorded 74 rendered frames with a nonzero input acknowledgment. The server finalized a format-v1 elimination replay, and the older Vulkan client opened it and presented 15 frames. Two Linux x86-64 release packages built from the same inputs were byte-identical. The extracted-package verifier passed. The archive included the landmark catalog and excluded `plan.md`, `reports/`, and `push.sh`.

### Moving-Target Baseline

These figures use the v1 revision. To reproduce them use the test from that revision. The v2 test adds an 80 ms wait on its own, so adding the original network delay can put the observation outside the eight-tick window.

```sh
cargo test --locked -p ruststrike-api --test net_loopback moving_target_latency_baseline -- --ignored --nocapture
```

Repeat with the compiled test in an isolated Linux network namespace. Bring up loopback and apply `tc qdisc add dev lo root netem delay 45ms 5ms` inside that namespace. The shooter aims at the mover on the received snapshot. The test reports snapshot age at authoritative shot resolution and time to observe the shot event. After recording, it uses the round state at the tick before the authoritative shot to validate the sample, seeks to the observed state, and fires in an offline replay branch. A deterministic test checks an age of one through eight ticks, stale, same-tick and future observations, expiry, round transitions, and a restarted round with a reused round number.

| Condition | Live hits | Historical branch hits | Snapshot age | Shot event delay |
| --- | ---: | ---: | ---: | ---: |
| Loopback | 5 / 5 | 5 / 5 | 1 tick | 16.7–18.8 ms |
| 45 ± 5 ms one-way delay | 0 / 5 | 5 / 5 | 6–7 ticks | 102.4–112.5 ms |

Five additional trials at each latency reproduced the hit counts after validating the exact pre-shot round from replay. The repeated loopback runs measured an age of one tick and a shot-event delay of 16.5–18.6 ms. The delayed runs measured six ticks and 92.8–103.3 ms.

The experiment isolates one lateral movement and sight-line case. Its eight-tick limit covers the observed 100–117 ms snapshot age. Treat 133 ms as an experimental sample cap. A live implementation needs server-owned timing, an active-round lower bound, and validation of stale, future, and invalid timing claims. Compare open movement, steps, occlusion, rejoin, and round transitions at both network conditions and inspect the result from the target's view. Ratify a fairness budget with human playtests and replay tests before enabling rewind. The v1 builds in this experiment resolved hits against the current server state. The v2 policy is documented in the [protocol guide](../api/v1.md).

## P1 Qualification

The December 8, 2026 candidate passed 55 workspace tests, with one opt-in moving-target experiment recorded separately. Formatting, strict Clippy, all-target workspace checks, the no-audio client check, and the Linux x86-64 release build passed.

Both Furnace Quay sample routes, objective-aware bot behavior, competitive purchases and credit carryover, and cooperative calibration and partner rejoin have automated coverage. Version 3 replays capture Requisition and version 4 captures cooperative calibration. The editor automation drew cover, placed a team start, exercised undo and redo, saved and reopened a Lock Garden variant, ran validation, switched Vulkan preview cameras, and exited cleanly. The four bundled arenas and the unmodified Lock Garden example passed validation. Furnace Quay retained its `3c3830ea` fingerprint prefix.

The Pulse and Arc viewmodels now lower, move their magazines and support hands, and return to the ready pose over the same reload duration used by the simulation. The client regression checks the visible animation phases. Linux Vulkan validation passed presentation and resize on Intel UHD 630 under Wayland and Mesa lavapipe under Xvfb. Injected surface and logical-device losses each completed 40 presented frames and resized to 960 × 600. A PulseAudio monitor captured the release client's configured ambience during a 180-frame run. Physical listening, accessibility review, and artist-led character and interface review remain open.

### Optics and Controls

The release client passed a Vulkan synchronization-validation journey on Xvfb and Mesa lavapipe. Mouse navigation opened Controls, rejected a duplicate binding, canceled capture, and saved Middle Mouse for aiming, `B` for zoom switching, and 4× as the default. A fresh training session loaded the saved preferences, showed 4× while held, switched to 2×, fired and won the practice round, and restored the normal view after release and pause. The test captured the controls at 1280 × 800 and the 480 × 320 minimum window. Unit tests cover the projection ratio, input edges, legacy settings, reserved and duplicate inputs, and save or discard behavior.

### Native Vulkan Profile

The renderer retains static map vertices in the mapped buffer. In a separate 300-frame cache comparison, the median Breakwater detailed upload fell from 3,925,248 to 934,848 bytes per frame. The subsequent presentation comparison used the release client, Intel UHD 630, Mesa 26.0.8, Wayland FIFO, and the two offline operations. For each run the first 30 frames were discarded. The detailed configuration requested 1920 × 1080 and the window measured 1912 × 957. The low configuration measured 1280 × 720. Frame interval and GPU time are separate metrics.

| Arena and setting | Frame p50/p95/p99 before notification (ms) | Frame p50/p95/p99 with notification (ms) | GPU p50/p95/p99 with notification (ms) |
| --- | ---: | ---: | ---: |
| Breakwater, detailed | 16.68 / 33.38 / 49.18 | 16.69 / 30.78 / 34.10 | 8.24 / 13.13 / 15.69 |
| Breakwater, low | 16.66 / 17.49 / 44.89 | 16.67 / 18.60 / 33.28 | 2.25 / 4.79 / 6.90 |
| Furnace Quay, detailed | 16.69 / 33.87 / 49.84 | 16.71 / 29.80 / 35.36 | 8.39 / 13.92 / 16.23 |
| Furnace Quay, low | Incomplete run | 16.68 / 17.38 / 18.12 | 2.20 / 2.98 / 5.10 |

Signaling presentation to the window event loop reduced median CPU time inside the draw call from approximately 16 ms to under 0.7 ms in these runs. Each notified run presented 1,800 frames. Breakwater low showed a higher p95 despite its improved p99. The remaining tails exceed the 16.67 ms frame budget. Exact 1080p, longer active sessions, and additional GPU and display setups remain to be tested.

The client with the new HUD presented 600 frames per detailed arena on the same Wayland GPU at 1912 × 957. After excluding the first 30 frames, Breakwater frame p50/p95/p99 was 16.71/31.40/33.69 ms and Furnace Quay was 16.70/21.20/33.41 ms. Using a smaller glyph raster for body text reduced median uploads from 2.23 MB to 1.09 MB on Breakwater and from 2.21 MB to 1.32 MB on Furnace Quay across the two runs. The frame-pacing gate remains open.

| Target | Verified on this candidate | Open release checks |
| --- | --- | --- |
| Linux x86-64 | Release build, native and software Vulkan, and reproducible archive | Independent install and playtest, sustained frame pacing |
| Windows x86-64 | All-target cross-check for `x86_64-pc-windows-msvc` | Native linking, installation, input, graphics, and audio |
| macOS arm64 | All-target cross-check for `aarch64-apple-darwin` | Native linking, installation, input, graphics, audio, and dependency notices |
| Linux AArch64 | Cross-linked both binaries and ran QEMU user-mode content and headless server smoke | Native graphics, gameplay, audio, and packaging |
| Linux RISC-V 64 | Cross-linked both binaries and ran QEMU user-mode content and headless server smoke | Native graphics, gameplay, audio, and packaging |
| Linux LoongArch64 | Cross-linked both binaries and ran QEMU user-mode content and headless server smoke | Native graphics, gameplay, audio, and packaging |

Independent new-player and author sessions, two full human teams, physical LAN reconnect and match results, deployment review, and beta feedback remain open. Use the [playtest and qualification guide](playtest.md) to record those sessions.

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
