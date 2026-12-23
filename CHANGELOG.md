# Changelog

## 0.1.0 Development Candidate

- Updated the SDK, network protocol and simulation rules to v2. Use a matching build for older recordings.
- Preserved quick taps, aligned shot timing with visible poses and added bounded history for online hits. Added spread and impact feedback, directional sound cues and visible damage zone inspection.
- Added bot yielding, tactical repositioning, multi-point visibility and friendly fire checks.
- Added directional lighting, contact shadows, material highlights, weapon and gait animation, and optional Vulkan multisampling.

- Added a first-person Vulkan client built with Rust and `ash`, with depth rendering, windowed presentation, and a HUD.
- Added the original Relay 9 and Switchyard arenas, training targets, Pulse and Arc, team elimination, and a dedicated server.
- Added Vulkan procedural surface textures and stride animation driven by visible player movement.
- Expanded Furnace Quay with a two-door control room, covered pump hall, ramp-linked catwalk, signs, and overhead pipes. Added sky, distance haze, procedural material patterns, and ground shading under cover.
- Added five editable Aqua and Amber operator variants, movement-driven character poses, and distinct 3D Pulse and Arc viewmodels.
- Added offline skirmishes with multilayer navigation, pursuit of last-known positions, and seeded randomized respawns that prefer clear, concealed locations. Stationary practice is available with `--training`.
- Introduced protocol v1, scoped player observations, a Rust SDK and isolated test server, offline snapshots, replay branching, and Vulkan replay playback.
- Added startup-only WASM match rules with a configured fallback and a server preflight command.
- Added frame and network metrics, an eight-player load check, and reproducible release packaging with third-party notices.
