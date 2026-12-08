# RustStrike

RustStrike is an independent tactical FPS written in Rust. Its first-person client uses Vulkan directly through `ash`. Offline skirmishes, stationary practice, four original arenas, and seekable match replays share the same simulation as the authoritative 60 Hz dedicated server.

## Build and Run

The client needs a Vulkan 1.1 loader and a compatible driver. On Ubuntu, install `libvulkan1` and your GPU's Vulkan driver. On Windows, use the GPU vendor's Vulkan driver. On macOS, install a Vulkan loader and ensure it can discover MoltenVK. The dedicated server runs headless without graphics or audio libraries.

### From a Release Archive

Run the following commands from the extracted directory. In Windows PowerShell, use `./ruststrike-client.exe` or `./ruststrike-server.exe` with the same arguments.

```sh
./ruststrike-client
```

The client opens Breakwater Terminal with four offline opponents. Leave the sheltered south yard through either gate. The west warehouse has a service alley and a covered passage to customs. The east gantry has a central ramp and bridge from customs, two end ramps, and a separate ground-level underpass. The north customs courtyard provides multiple approaches to extraction.

You have five minutes to activate the warehouse and gantry relays in either order, then extract at north customs. Stand inside a relay ring and hold `E` for three seconds. Once both relays are online, hold `E` inside the extraction ring for five seconds. The HUD shows the status of each site and gives the bearing, distance, and relative height of the nearest unfinished objective. Taking damage, leaving the ring, or releasing the key resets the current hold. Completed relays stay online through respawns, and the clock keeps running. Press `F5` to restart with the same seed.

Click the window to start and release the cursor to pause. You have 2.5 seconds of protection when you first spawn and after each respawn. Firing ends protection immediately. Bots deploy from the far team yard, take different patrols, and search where they last saw you. Eliminated bots wait at least three seconds and return from cover at least 18 units away.

Use `--bots 1` through `--bots 8` to set the roster on Breakwater Terminal and `--seed 4` to repeat spawn selection and bot behavior with the same inputs. Use `--skirmish` for frag-only play, `--training` for stationary target practice, or `--operators assets/operators.toml` to load or customize the original operator variants.

To run a multiplayer match, start the server in one terminal and run the client command in two separate terminals.

```sh
./ruststrike-server --config configs/server.toml --record match.jsonl
./ruststrike-client --connect 127.0.0.1:4000
```

Stop the server with `Ctrl+C`, then run `./ruststrike-client --replay match.jsonl` to play the recording.

### From Source

Use Rust stable. The default audio build requires `libasound2-dev` on Ubuntu.

```sh
cargo build --locked --release --workspace
cargo run --locked -p ruststrike-client
```

Build the dedicated server or a client without audio support separately.

```sh
cargo build --locked --release -p ruststrike-server
cargo build --locked --release -p ruststrike-client --no-default-features
```

## Controls

Click the window to capture the mouse. Use `WASD` to move, `Space` to jump, `Ctrl` to crouch, `Shift` to walk, left click to fire, `R` to reload, and `1` or `2` to switch weapons. Hold `E` to interact with an operation site and press `F5` to restart the operation. Press `Esc` to release the mouse and again to quit. `F3` toggles the performance and network display. `F11` toggles fullscreen. Use `--config configs/client.toml` for sensitivity, field of view, key bindings, and volume, or pass `--mute` for the current run.

## Matches, Server Configuration, and Replays

The dedicated server, online client, replay viewer, and stationary practice default to Relay 9. Select any other arena with `--map`, including `assets/maps/breakwater-terminal.toml`, `assets/maps/furnace-quay.toml`, or `assets/maps/switchyard.toml`. Use byte-identical map files on the server, every client, and replay viewers.

```sh
cargo run --locked -p ruststrike-server -- --config configs/server.toml --check-config
cargo run --locked -p ruststrike-server -- --config configs/server.toml --record match.jsonl --metrics server-metrics.jsonl
cargo run --locked -p ruststrike-client -- --connect 127.0.0.1:4000
cargo run --locked -p ruststrike-client -- --replay match.jsonl
```

`--check-config` validates the startup settings, map, and optional WASM rules without listening or creating output files. The default bind address is loopback. For trusted LAN play, use `--listen 0.0.0.0:4000` and have players connect to the host's LAN address. See the [operator guide](docs/development/server.md) for local management, private matches, and transport requirements.

Use `Ctrl+C` or `--ticks` to finish a recording cleanly. Supply new paths for replay and metrics outputs. In playback, press `Space` to pause and use the left and right arrows to seek five seconds.

## Architecture Screenshots

The gallery shows `uname -srm` on a native Linux x86-64 host and in three Linux guests booted with QEMU. The output identifies each kernel and machine architecture. See the [verification guide](docs/development/verification.md) for RustStrike build and runtime coverage.

| x86-64 · Native Linux | AArch64 · QEMU Linux guest |
| --- | --- |
| ![Native Linux terminal showing uname -srm and x86_64](assets/uname-x86_64.png) | ![QEMU Linux guest terminal showing uname -srm and aarch64](assets/uname-aarch64.png) |
| **RISC-V 64 · QEMU Linux guest** | **LoongArch64 · QEMU Linux guest** |
| ![QEMU Linux guest terminal showing uname -srm and riscv64](assets/uname-riscv64.png) | ![QEMU Linux guest terminal showing uname -srm and loongarch64](assets/uname-loongarch64.png) |

## Documentation

- [Architecture and Vulkan renderer](docs/architecture/overview.md)
- [Architecture decisions](docs/decisions/README.md)
- [Rust SDK, test environment, and wire protocol](docs/api/v1.md)
- [Map authoring and asset provenance](docs/assets/arena-v1.md)
- [Dedicated-server operation](docs/development/server.md)
- [WASM rule extensions](docs/api/rule-mod-v1.md)
- [Verification, performance, and packaging](docs/development/verification.md)
- [Phase 0–7 status](docs/development/roadmap-status.md)
- [Contributing](CONTRIBUTING.md) and [security reporting](SECURITY.md)

The current version is `0.1.0`. RustStrike source code is available under the [MIT license](LICENSE).
