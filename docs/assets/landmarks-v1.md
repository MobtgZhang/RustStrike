# Landmark Catalog v1

RustStrike's default catalog is [`assets/art/landmarks.toml`](../../assets/art/landmarks.toml). It contains original MIT-licensed landmarks and decorative animated models for Breakwater Terminal and Furnace Quay. The catalog decorates arenas in the client. The arena file still supplies movement collision, sight lines, objectives, spawns, and the multiplayer and replay fingerprint.

1. Author an arena using the [arena format](arena-v1.md). Run `cargo run --locked -p ruststrike-gameplay --example check_arena -- PATH` and record the reported fingerprint.
2. Copy the catalog or create another TOML with `version = 1`, a `[provenance]` table, and `materials`, `models`, and `arenas` tables. Record the creator, license, and origin for all work in the catalog. Keep license text with independently sourced resources.
3. Define a `[materials.<id>]` entry with an RGB byte `tint`. Optionally add `pixels` as equal-width ASCII digit rows up to 16 by 16. Digits 0 through 9 modulate the tint on the front face. IDs use lowercase ASCII, digits, and hyphens.
4. Define a `[models.<id>]` entry with `parts`. Each cuboid part uses a local `center`, positive `size`, and material ID. Optional `swing_degrees` adds rotation around the vertical axis through that part's center. All coordinates use the arena's Y-up units.
5. Add an `[[arenas."<fingerprint>"]]` placement with `model`, `label`, world `position`, and a camera `view_offset` relative to that position. `yaw_degrees` and `scale` are optional. Update the placement key after revising arena bytes. Keep decorations inside arena bounds and align any substantial visual cover with arena collision.

```sh
cargo run --locked -p ruststrike-client -- --map PATH --content CATALOG --preview
```

Use the arrow keys to cycle cameras and `Esc` to leave. The client rejects unknown format versions, invalid resources and cross-references, out-of-bounds placements, and catalogs over the 128 KiB input or 80,000 landmark vertices per arena limits. The renderer converts these materials and parts to vertices in its existing Vulkan scene buffers. The v1 format supports stylized props and part animation. General mesh and skeletal formats are outside this version.
