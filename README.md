# RustStrike

RustStrike is an independent tactical first-person shooter written in Rust. Fight bots across four original arenas, practice your aim on a stationary target, or host a multiplayer match. The Vulkan client uses `ash` directly. Offline play, the authoritative 60 Hz server, and seekable replays share one simulation.

## Screenshots

Select a screenshot to open the full 1280 × 800 capture. All four views come from the Vulkan client with 4× MSAA enabled.

<table>
  <tr>
    <td width="50%">
      <a href="assets/screenshots/breakwater-terminal.png"><img src="assets/screenshots/breakwater-terminal.png" alt="Brick entrance and roof sign at the bonded warehouse in Breakwater Terminal" width="640"></a><br>
      <strong>Breakwater Terminal</strong> · Bonded warehouse preview
    </td>
    <td width="50%">
      <a href="assets/screenshots/furnace-quay.png"><img src="assets/screenshots/furnace-quay.png" alt="First-person approach to Furnace 03 with the sample retrieval objective on the HUD" width="640"></a><br>
      <strong>Furnace Quay</strong> · Sample retrieval
    </td>
  </tr>
  <tr>
    <td width="50%">
      <a href="assets/screenshots/relay-9-scope.png"><img src="assets/screenshots/relay-9-scope.png" alt="Critical hit on a Relay 9 training target through the 4× scope" width="640"></a><br>
      <strong>Relay 9</strong> · Critical hit through the 4× scope
    </td>
    <td width="50%">
      <a href="assets/screenshots/switchyard.png"><img src="assets/screenshots/switchyard.png" alt="An opponent beside the left edge of a metal barrier in Switchyard" width="640"></a><br>
      <strong>Switchyard</strong> · Skirmish against bots
    </td>
  </tr>
</table>

## Build and Run

The client needs a Vulkan 1.1 loader and a compatible driver. On Ubuntu, install `libvulkan1` and your GPU's Vulkan driver. On Windows, use the GPU vendor's Vulkan driver. On macOS, install a Vulkan loader and ensure it can discover MoltenVK. The dedicated server runs headless without graphics or audio libraries.

Linux x86-64 has local runtime and archive evidence. See the verification record for Windows, macOS, and emulated Linux results. [Platform verification](docs/development/verification.md#p1-qualification)

### From a Release Archive

Run the following commands from the extracted directory. In Windows PowerShell, use `./ruststrike-client.exe` or `./ruststrike-server.exe` with the same arguments.

```sh
./ruststrike-client
```

The client opens the title screen. Use `Up`, `Down`, or `Tab` to move between rows, `Left` and `Right` to change a selection, and `Enter` to confirm. Choose **Play Offline → Operation → Breakwater Terminal → Start** for the original mission with four offline opponents. The west warehouse has a service alley and a covered passage to customs. The east gantry has a central ramp and bridge from customs, two end ramps, and a separate ground-level underpass.

You have five minutes to activate the warehouse and gantry relays in either order, then extract at north customs. Stand inside a relay ring and hold `E` for three seconds. Once both relays are online, hold `E` inside the extraction ring for five seconds. The HUD shows the status of each site and gives the bearing, distance, and relative height of the nearest unfinished objective. Taking damage, leaving the ring, or releasing the key resets the current hold. Completed relays stay online through respawns, and the clock keeps running. Press `F5` to restart with the same seed.

Choose **Furnace Quay** for Sample Retrieval. Recover one sample from either site and carry it to extraction. Opponents can contest the site and a lost carrier must retrieve a fresh sample. Choose **Cadet**, **Standard**, or **Veteran** to adjust bot reaction time and aim. Guards can leave patrols to cover active objectives during either mission.

Click the window or press `Enter` to start. Press `Esc` to open the session menu. You have 2.5 seconds of protection when you first spawn and after each respawn. Firing ends protection immediately. Bots deploy from the far team yard, take different patrols, and search where they last saw you. Eliminated bots wait at least three seconds and return from cover at least 18 units away when a suitable spawn is available.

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

## Combat and Rendering

The crosshair widens as weapon spread increases. Stop moving before firing for a tighter shot. Zoom narrows your field of view and reduces mouse sensitivity without changing weapon accuracy. Impact marks show where rounds landed, and the HUD distinguishes critical hits, body hits, friendly contact, and blocked shots.

Bots yield to one another in narrow passages, check for teammates in the line of fire, and look for cover when reloading. Listen for the direction of nearby gunfire even when the shooter is out of sight. Walls reduce how far gunshots carry.

To compare the visible character with the regions that register damage, start a training session with the overlay enabled. Hold the right mouse button to aim and press `V` to change magnification.

```sh
cargo run --locked -p ruststrike-client -- --training --hitboxes
```

The renderer uses directional lighting, material highlights, and contact shadows. Character motion and the 15 damage regions share a body pose. Online shots include the last displayed simulation tick so the server can check up to eight ticks of history for exposed opponents.

Set `RUSTSTRIKE_MSAA=4` or `2` to request multisampling. The default and unsupported sample-count fallback are 1. Use `--metrics frames.csv` with a new file to measure frame times, visible players and upload size. For offline shots, `local_press_to_present_ms` measures the time from receiving the press to returning from presentation submission. Display scanout is outside this interval. Use `RUST_LOG=info,ruststrike_client=debug` for shot details and offline bot statistics.

The client, server and Rust SDK now use API and protocol **v2**. Upgrade them together. Use the previous build for rules-v1 recordings. See the [protocol guide](docs/api/v1.md) and [combat verification guide](docs/development/verification.md#combat-regression-suite).

## Controls

Click the window to capture the mouse. Use `WASD` to move, `Space` to jump, `Ctrl` to crouch, `Shift` to walk, left click to fire, `R` to reload, and `1` or `2` to switch weapons. Hold `E` to interact with a relay or extraction site. Hold the right mouse button to aim and press `V` to switch between **2×** and **4×**. Scoped mouse sensitivity scales with magnification for finer adjustments. The selected scope level starts at 2× and can be changed in Controls.

Open **Settings → Controls** from the title or pause menu. Click an action or select it with the keyboard and press `Enter`, then press a supported key or mouse button. The menu shows any conflict. Press `Esc` to cancel capture, or choose **Reset controls** to restore the default bindings and magnification. Return to Settings and select **Save settings** to apply changes and persist them between launches. Leaving Settings without saving discards the pending edits.

`Esc` opens the session menu. Online matches continue on the server while the menu is open. `F3` toggles diagnostics, `F5` restarts the offline operation, and `F11` toggles fullscreen. These shortcuts are reserved.

**Settings** also saves sensitivity, field of view, interface scale, high contrast, material quality, and audio preferences. Choose **Restore defaults** to reset all settings. An explicit `--config configs/client.toml` overrides saved preferences at startup. `--mute` disables sound for the current run.

The menus and HUD use [Inter 4.1](https://github.com/rsms/inter/releases/tag/v4.1). The original font and its SIL Open Font License are in `assets/fonts/`.

## Matches, Server Configuration, and Replays

The dedicated server, online client, replay viewer, and stationary practice default to Relay 9. Select any other arena with `--map`, including `assets/maps/breakwater-terminal.toml`, `assets/maps/furnace-quay.toml`, or `assets/maps/switchyard.toml`. Use byte-identical map files on the server, every client, and replay viewers.

To join from the title screen, choose **Join Server**, enter the host's IP address and port, and select **Check server**. This queries that endpoint and selects a matching bundled arena. For a custom arena, enter the path to the matching file. Private matches also require the local token file. Choose **Connect** to join and use the session menu to recover from a dropped link or open a recording. After a map rotation, use **Check server** again.

```sh
cargo run --locked -p ruststrike-server -- --config configs/server.toml --check-config
cargo run --locked -p ruststrike-server -- --config configs/server.toml --record match.jsonl --metrics server-metrics.jsonl
cargo run --locked -p ruststrike-client -- --connect 127.0.0.1:4000
cargo run --locked -p ruststrike-client -- --replay match.jsonl
```

`--check-config` validates the startup settings, map, and optional WASM rules without listening or creating output files. The default bind address is loopback. For trusted LAN play, use `--listen 0.0.0.0:4000` and have players connect to the host's LAN address. See the [operator guide](docs/development/server.md) for local management, private matches, and transport requirements.

Use `Ctrl+C` or `--ticks` to finish a recording cleanly. Supply new paths for replay and metrics outputs. **Open Replay** from the session or results menu defaults to the current arena. Select another arena or enter a custom map path when opening a recording from a different arena. In playback, press `Space` to pause and use the left and right arrows to seek five seconds.

Breakwater Terminal supports a server-authoritative relay control variant. The uplink team holds `E` at both relay sites before time expires. Opponents contest by entering a relay ring. Roles alternate between rounds. Elimination is the default mode.

```sh
cargo run --locked -p ruststrike-server -- --map assets/maps/breakwater-terminal.toml --relay-control --record relay.jsonl
cargo run --locked -p ruststrike-client -- --preview --map assets/maps/breakwater-terminal.toml
```

Add `--requisition` to a competitive server for per-round equipment purchases. During preparation, press `1` for a 2-credit Barrier kit or `2` for a 3-credit Arc kit. Unspent credits carry to the next round. `--cooperative` starts a separate Breakwater mode where at least two players must hold `E` at both relays simultaneously. [Server rules and replays](docs/development/server.md)

## Arena Editor

Run the editor from the workspace or extracted archive with Python 3.11 or newer and Tk. Pass the path to the corresponding client executable.

```sh
python3 scripts/arena_editor.py --client target/release/ruststrike-client
```

Draw cover and ramps in the floor plan, place team starts, and edit the TOML for objectives or decorative assets. Use **Validate**, **Vulkan preview**, and **Playtest** on the current draft. `--preview` uses authored cameras where available and shows an overview and team starts on other maps. Use `Left` and `Right` to cycle views. [Arena authoring guide](docs/assets/arena-v1.md#editor-workflow)

## Documentation

- [Architecture and Vulkan renderer](docs/architecture/overview.md)
- [Architecture decisions](docs/decisions/README.md)
- [Rust SDK, test environment, and wire protocol](docs/api/v1.md)
- [Map authoring and asset provenance](docs/assets/arena-v1.md)
- [Dedicated-server operation](docs/development/server.md)
- [WASM rule extensions](docs/api/rule-mod-v1.md)
- [Verification, performance, and packaging](docs/development/verification.md)
- [Playtest and release qualification](docs/development/playtest.md)
- [Phase 0–7 status](docs/development/roadmap-status.md)
- [Contributing](CONTRIBUTING.md) and [security reporting](SECURITY.md)

The current version is `0.1.0`. RustStrike source code is available under the [MIT license](LICENSE).
