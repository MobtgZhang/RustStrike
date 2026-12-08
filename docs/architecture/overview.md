# Architecture

```mermaid
flowchart LR
    Client[First-person client] --> View[Vulkan rendering and audio]
    Client --> Game[Shared Rust simulation]
    Client --> SDK[Player SDK]
    SDK --> Server[Dedicated server]
    Server --> Game
    Server --> File[Local replay]
    File --> Client
    Game --> Model[IDs, inputs, events and state]
    SDK --> Model
```

`ruststrike-core` defines player data, clocks, actions, observations, and events. `ruststrike-gameplay` handles maps, movement, hits, and match rules. `ruststrike-api` provides online sessions, native interfaces, offline snapshots, and replay. The dedicated server has no windowing, graphics, or audio dependencies.

## Simulation and Client

The simulation runs at 60 Hz. Y points up, distance is in meters, and angles are in radians. An ordered player collection and recorded join order, rules, seed, and inputs support deterministic replay on the verified configuration. When both teams are present, rounds progress through warmup, live play, and results. The first team to the configured score limit wins. Relay control changes the round win conditions and alternates uplink duties at each round reset. The server starts a new match after the result, advancing to the next map when rotation is configured. Training uses a stationary Amber target.

Movement collides with floors, steps, ceilings, ramps, and players. Hits consider map occlusion, the closest intersection, and hit regions. The server handles ammo, reloads, spread, recoil, damage, and eliminations. Clients predict their own movement with shared map collision, then replay pending inputs after server acknowledgment. Clients interpolate remote snapshots in arrival order and reconcile local state when authoritative movement or round changes arrive.

## Vulkan Renderer

`winit` creates the window, `ash-window` creates its surface, and `ash` manages the instance, device, queues, swapchain, command buffers, and synchronization. Naga compiles WGSL into SPIR-V at build time. The scene pipeline depth-tests geometry and applies a procedural texture filtered by screen-space footprint. The HUD uses a separate alpha-blended pipeline. The client renders validated map geometry and additional landmarks keyed by arena fingerprint. Landmark parts and pixel patterns become scene vertices and have no collision. Character stride animation uses movement between visible snapshots, and character meshes, first-person equipment, and audio cues are generated in code.

Window resize, zero-size surfaces, and Vulkan out-of-date or suboptimal results drive swapchain handling. The client submits one graphics frame at a time. Every swapchain image has its own presentation synchronization object. The renderer uses the presentation-fence extension on drivers that advertise it. `--validation` enables the validation layer when installed.
