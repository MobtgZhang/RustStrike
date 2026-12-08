# Contributing

Use the [README](README.md) to build and start the client and server. Keep changes verifiable through a complete feature path and preserve the boundaries between simulation, network permissions, and rendering. Update the relevant documentation, version, and migration instructions when changing a protocol or file format.

Run the workspace checks before submitting a change.

```sh
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo check --locked --workspace
```

For Vulkan resource lifetime changes, use `--validation` to exercise window resize, shutdown, and recreation. Provide a fixed input sequence when changing movement, collision, or rules. Run `check_arena` and play through modified routes when editing a map. Record the author, source, license, and modifications for third-party content. Confirm you can license original contributions.
