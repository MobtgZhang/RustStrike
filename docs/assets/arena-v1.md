# Maps and Assets

Breakwater Terminal spans 100 × 114 units. The sheltered team yards sit at opposite ends. Its three main patrol routes cross a covered warehouse, a staggered customs lane, and a ramp-linked gantry above a ground-level underpass. Two warehouse side doors connect to the west alley. A covered inspection passage links the warehouse and customs. The central ramp and bridge connect customs to the gantry deck, and the ground passage runs underneath that bridge. The north customs courtyard can be approached from both the front and rear. Furnace Quay has a covered pump hall, a two-door control room, and a separate catwalk and underpass. Relay 9 is a relay station with two flanks. Switchyard has a short flank and two ramps. All four original arenas live in `assets/maps/`.

The AutoCAD-CS review covered `Scene.cs`, `DraftGeometry.cs`, `Navigation.cs`, `RoundPlay.cs`, and `Combat.cs`. The reference loads prebuilt Dust 2 geometry and navigation areas from `scene.json`, then derives its drawings from imported faces. Its bots use area-based pathfinding, sight tests, reaction delays, and bursts. Breakwater Terminal applies those design ideas to hand-authored RustStrike geometry, collision-derived navigation, and authored patrol checkpoints. All shipped map data and implementation are original to RustStrike. [AutoCAD-CS reference revision](https://github.com/mihonder/AutoCAD-CS/tree/a630f6e0d08bf8da782de50893a8274e70d7b9f7)

RustStrike generates its original character meshes, gait poses, first-person equipment, surface textures, and event sounds in code. Its five bundled operator variants use team colors and different headgear, including a sealed visor, twin goggles with a respirator, and an exposed face with a headset. Armor, radio, pouches, gloves, and boots are modeled separately. The client uses the most recent shared pose. Movement, ground probes, aim and weapon state drive the feet, upper body and hands. The Pulse and Arc have distinct camera-space 3D models with movement bob, shot recoil, and reload motion. The HUD and map signs use public-domain `font8x8` bitmap glyphs.

The architecture review used FWGS CS16Client at revision `78601ea8d93a2a5feac06d7c39620456d212b393`. It covered engine-supplied player models and gait in `cl_dll/GameStudioModelRenderer.cpp`, first-person view and entity integration in `cl_dll/view.cpp` and `cl_dll/entity.cpp`, and the separately integrated YaPB and ReGameDLL_CS modules in `CMakeLists.txt`. CS16Client's installation instructions require Xash3D FWGS and separately supplied Steam game data; its source checkout does not provide the stock game maps, models, and textures. RustStrike uses original geometry, character designs, and bot behavior. It does not import Valve game data, use upstream C++ code, or claim CS 1.6 compatibility. [Reference revision](https://github.com/FWGS/cs16-client/tree/78601ea8d93a2a5feac06d7c39620456d212b393)

## TOML Format

- Set `version` to `1` and give the arena a short `name` for the HUD.
- `bounds.min` and `bounds.max` use `[x, y, z]`. The minimum `y` is zero. Bounds constrain the simulation and define the floor.
- Add one to eight `[[spawns]]` per team. Spawn order follows the list. Fields are `position`, `yaw`, and `team`. Use `Aqua` or `Amber` for teams. `yaw = 0.0` faces negative Z.
- Each `[[solids]]` entry defines an axis-aligned box with `bounds` and `material`. Available materials are `concrete`, `slate`, `copper`, `aqua`, `amber`, `ceramic`, `grate`, `lamp`, `brick`, `timber`, `steel`, and `asphalt`. Grates are solid cover with procedural slats. Lamp panels are emissive-looking surfaces. Set `floor_material` to override the default concrete; the client shades the floor based on overhead cover.
- Each `[[ramps]]` entry defines a solid wedge with `bounds`, `material`, and `rises`. Set `rises` to `pos_x`, `neg_x`, `pos_z`, or `neg_z`. The maximum slope is 45 degrees.
- Set `training_target` to configure the stationary target's spawn position.
- Set `skirmish_spawns` to supply up to 32 distinct, supported `[x, y, z]` reinforcement positions. Bots start in reachable Amber slots. After elimination, they use authored reinforcement positions or Amber slots, preferring a different point from their last spawn. A position must be clear, out of sight, and at least 18 units from the player. A spawn stays pending until an eligible position is available.
- Set `patrol_routes` to provide up to eight routes of 2–16 supported checkpoints each. Offline skirmish validates navigation reachability at startup and distributes bots across the routes. The navigation graph uses walkable ramps and short steps without jumping. Platforms and ground-level overpasses form separate levels. Maps without authored routes use roaming destinations from the same graph.
- Add up to 48 `[[signs]]` with `center`, `facing` (`pos_x`, `neg_x`, `pos_z`, `neg_z`, or `up`), `text` (up to 24 characters: `A–Z`, `0–9`, spaces, and `-/>+`), `scale` (0.012–0.24 units per glyph pixel), and `material` (text color).
- Add up to 64 `[[pipes]]` with `start`, `end`, `radius` (0.045–0.65), and `material`. Pipes are decorative; place them out of reach or add matching `solids` if they should block players and shots. Signs are decorative as well.

The checker validates file size, finite values, geometry bounds, ramp grades, spawn capacity, spacing, and clearance. Limits are 256 KiB per map, 2,048 solids, and 256 ramps. Any byte change produces a different SHA-256 fingerprint for connections and replays. Copy an arena to start editing, validate it, then play through its routes.

```sh
cargo run --locked -p ruststrike-gameplay --example check_arena -- assets/maps/breakwater-terminal.toml
cargo run --locked -p ruststrike-client -- --map assets/maps/breakwater-terminal.toml --bots 4 --seed 4
```

## Editor Workflow

Install Python 3.11 or later with Tk support (`python3-tk` on Ubuntu). Build the client, then open the version 1 Lock Garden example. From an extracted archive, pass `./ruststrike-client` or `ruststrike-client.exe` as the executable path.

```sh
cargo build --locked -p ruststrike-client
python3 scripts/arena_editor.py --client target/debug/ruststrike-client
```

1. Select **New from example** or open an existing arena. Use **Save as** to keep an independent copy. The editor preserves the TOML source and reads it back into the floor plan after edits.
2. Select **Solid** or **Ramp**, choose the material and height, and drag in the floor plan. Select a team start and click to place it. The tools snap to quarter-unit X/Z coordinates and use the specified base Y. Edit or remove an existing entry in the source pane. Use the source pane's undo and redo for both drawing and typing.
3. Use **Validate** to check geometry, team starts, navigation, and matching landmark placements. Check the game diagnostics for supported positions, nearby geometry, and the specified site or spawn when a check fails. The versioned example includes both team starts, cover, a ramp, and an operation to customize.
4. Open **Vulkan preview** and cycle through viewpoints with the arrow keys. Use **Playtest** to walk the map. All three actions use the current draft. Save the TOML and distribute the exact bytes used during testing.

Use the source pane to set patrols, signs, pipes, or an `[operation]` table. Built-in Furnace Quay's mission is attached to the original map bytes. If you derive a new map from Furnace Quay, add your own `[operation]` table with sites suited to the revised layout. Supply `--content YOUR_CATALOG.toml` to the editor or client for a visual catalog. The catalog matches exact map fingerprints, so update its reference after saving an arena change. [Landmark format](landmarks-v1.md)

Keep the arena, landmark catalog, and operator resource versions explicit. Use a new version for incompatible schema changes. Assign each original or licensed asset a credit, license and source, and include those records when sharing the map. The Lock Garden example is original RustStrike content distributed under the project MIT license.

## Offline Operation

An optional `[operation]` table adds a timed mission to the offline client. Set `time_limit_seconds` to 30–1800 and provide exactly two `relays` entries and one `extraction` site. Each site has an uppercase `label` of up to 16 characters, a supported feet `position`, a `radius` of 1–4 units, and a `hold_seconds` value of 1–15. The total hold time must fit inside the time limit. Leave the full ring on a flat surface with clear approaches. Use `mode = "relays"` (default) to activate both sites and keep them active through respawns. Use `mode = "retrieval"` for a choice of one sample site and extraction with a surviving carrier. The map checker verifies each site is reachable on foot from the Aqua yard.

The player must stand on the correct level with a clear line to the center of the ring and hold the interaction key until the bar fills. Damage cancels the current hold. The timer continues through respawns, and `F5` resets the operation. Use `--skirmish` to play frags on maps with an operation. Maps without the table open in skirmish mode.

## Operator Resource

The client embeds `assets/operators.toml` so it can start from any working directory. Pass `--operators <path>` to load a client-only override. Set `version = 1` and declare one to eight `[[aqua]]` and `[[amber]]` variants each. A variant supplies `headgear` (`visor`, `respirator`, or `comms`) and `cloth`, `plate`, `helmet`, `signal`, and `skin` RGB triples with channels in `0..=1`. Variant selection is stable for a player ID. This does not change hitboxes, simulation, network snapshots, or replay data.
