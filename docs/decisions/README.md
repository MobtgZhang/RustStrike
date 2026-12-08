# Architecture Decisions

| ADR | Decision | Rationale |
| --- | --- | --- |
| 0001 | Rust stable, `ash`, and Vulkan 1.1 | Use Vulkan directly. `winit` handles windows and input and Naga compiles shaders during Cargo builds. The client owns the GPU lifetime. |
| 0002 | Ordered entities and shared movement | The first version primarily models players. Ordered entities make replay, observation filtering, and headless benchmarks straightforward. Reassess a general-purpose ECS once entity complexity grows. |
| 0003 | Dedicated-server authority | The SDK submits inputs for its own player. The 60 Hz server decides the first hit and round result. Clients predict local movement and interpolate remote players. Lag compensation requires further measurement and a fairness review. |
| 0004 | Bounded TCP with framed JSON | Validate multiplayer and versioned interoperability with ordered delivery. TCP can incur head-of-line blocking. A custom UDP transport would require congestion, reliability, handshake, and confidentiality design. QUIC offers encrypted transport and datagrams with certificate and deployment considerations. |
| 0005 | Scoped player observations | A session controls its own player. Remote observations are visibility-filtered in public and private matches. Private matches require a player token. OS accounts control local operation and files. The offline API can access the full state. |
| 0006 | Versioned match recordings and checkpoints | JSONL records the map, rules, seed, inputs, events, and periodic checkpoints. Playback verifies the match with the same simulation before seeking or branching. Cross-platform floating-point equivalence requires separate verification. |
| 0007 | Declarative maps and startup-only WASM rules | Maps and server settings use strict TOML. An operator may install a sandboxed module to override the match's integer settings. |

## Public Reference Projects

ReGameDLL_CS provides a reference for match rules and server game-module boundaries. ReHLDS documents a dedicated-server boundary, Xash3D FWGS illustrates engine and game-module layering, and the Valve Half-Life SDK provides historical engine and game-library interfaces. The RustStrike formats, simulation, maps, sounds, and renderer are independent implementations. Any proposed import needs a review of the source revision, license, and provenance.

## WASM Runtime

Wasmi interprets the startup rule module with bounded memory, stack depth, and fuel. The host exposes no imports and commits the full ruleset after validation. A failed module leaves the configured TOML rules in effect. In-match callbacks would require a separate evaluation of tick cost, rollback, and isolation. Wasmtime's fuel, epoch interruption, and resource limits remain comparison points. The current ABI is described in the [rule extension guide](../api/rule-mod-v1.md).

## ADR Template

Include a title, status, context, considered options, decision, consequences, and verification. Link to the relevant change and evidence.
